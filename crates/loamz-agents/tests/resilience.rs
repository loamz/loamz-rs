//! The hand-written connection (credentials, retries, origin) against a local mock.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt;
use loamz_agents::{Client, Error, types};
use loamz_core::{FileCredential, StaticCredential};
use serde_json::json;
use tokio::{net::TcpListener, task::JoinHandle};

struct Mock {
    url: String,
    task: JoinHandle<()>,
}

impl Mock {
    async fn start(routes: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        Self { url, task }
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn me() -> Response {
    Json(json!({"may_create_workspaces": false, "name": "Ada", "standalone": true, "subject": "ada"}))
        .into_response()
}

fn problem(status: StatusCode, detail: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Json(json!({"type": "about:blank", "title": "Error", "status": status.as_u16(), "detail": detail})),
    )
        .into_response()
}

#[tokio::test]
async fn reads_the_token_file_again_for_every_attempt_and_retries_a_503() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    tokio::fs::write(&path, "first\n").await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(Router::new().route(
        "/api/v1/me",
        get({
            let (path, calls) = (path.clone(), calls.clone());
            move |headers: HeaderMap| async move {
                let token = headers[header::AUTHORIZATION].to_str().unwrap().to_owned();
                match calls.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        assert_eq!(token, "Bearer first");
                        tokio::fs::write(path, "second\n").await.unwrap();
                        problem(StatusCode::SERVICE_UNAVAILABLE, "starting")
                    }
                    _ => {
                        assert_eq!(token, "Bearer second");
                        me()
                    }
                }
            }
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, FileCredential::new(&path)).unwrap();
    let who = client.me_get().send().await.unwrap().into_inner();
    assert_eq!(who.subject, "ada");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_problem_document_arrives_typed_and_is_not_retried() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/threads",
        get({
            let calls = calls.clone();
            move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                problem(StatusCode::NOT_FOUND, "not found")
            }
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let error = client.threads_list().ws("w").send().await.unwrap_err();
    let Error::ErrorResponse(response) = error else {
        panic!("expected a problem response, got {error:?}");
    };
    assert_eq!(response.status(), 404);
    assert_eq!(response.detail, "not found");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_429_is_retried_only_when_the_server_says_when() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(
        Router::new()
            .route(
                "/api/v1/me",
                get({
                    let calls = calls.clone();
                    move || async move {
                        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                            let mut response = problem(StatusCode::TOO_MANY_REQUESTS, "slow down");
                            response
                                .headers_mut()
                                .insert(header::RETRY_AFTER, "1".parse().unwrap());
                            response
                        } else {
                            me()
                        }
                    }
                }),
            )
            .route(
                "/api/v1/workspaces",
                get(|| async { problem(StatusCode::TOO_MANY_REQUESTS, "the budget is used up") }),
            ),
    )
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let started = Instant::now();
    client.me_get().send().await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "Retry-After was not honoured"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let started = Instant::now();
    assert!(client.workspaces_list().send().await.is_err());
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "a spent budget must not be retried"
    );
}

#[tokio::test]
async fn a_message_is_sent_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/threads/t/messages",
        post({
            let calls = calls.clone();
            move || async move {
                calls.fetch_add(1, Ordering::SeqCst);
                problem(StatusCode::SERVICE_UNAVAILABLE, "down")
            }
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    assert!(client.stream_message("w", "t", "hi").await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_carries_no_token() {
    let elsewhere = Mock::start(Router::new().route(
        "/api/v1/me",
        get(|headers: HeaderMap| async move {
            assert!(!headers.contains_key(header::AUTHORIZATION));
            me()
        }),
    ))
    .await;
    let target = format!("{}/api/v1/me", elsewhere.url);
    let mock = Mock::start(Router::new().route(
        "/api/v1/me",
        get(move || {
            let target = target.clone();
            async move { (StatusCode::FOUND, [(header::LOCATION, target)]).into_response() }
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("secret")).unwrap();
    let error = client.me_get().send().await.unwrap_err();
    assert!(matches!(error, Error::UnexpectedResponse(r) if r.status() == 302));
}

#[tokio::test]
async fn run_events_stream_typed_and_resume_after_the_last_id() {
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/threads/t/runs/r/events",
        get(|axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
            let all = [
                (1, r#"{"type":"message.delta","text":"Hel"}"#),
                (2, r#"{"type":"message.delta","text":"lo"}"#),
                (3, r#"{"type":"run.completed","text":"Hello","input_tokens":1,"output_tokens":2}"#),
            ];
            let after: i64 = q.get("after").map_or(0, |a| a.parse().unwrap());
            let body: String = all
                .iter()
                .filter(|(id, _)| *id > after)
                .map(|(id, data)| format!("id: {id}\ndata: {data}\n\n"))
                .collect();
            ([(header::CONTENT_TYPE, "text/event-stream")], body)
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let mut events = client.resume_run("w", "t", "r", Some(1)).await.unwrap();
    let first = events.next().await.unwrap().unwrap();
    assert_eq!(first.id, 2);
    assert!(matches!(first.event, types::StreamEvent::MessageDelta { ref text } if text == "lo"));
    let last = events.next().await.unwrap().unwrap();
    assert!(matches!(
        last.event,
        types::StreamEvent::RunCompleted { .. }
    ));
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn a_stream_that_stops_early_is_an_error() {
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/threads/t/runs/r/events",
        get(|| async {
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                "id: 1\ndata: {\"type\":\"message.delta\",\"text\":\"x\"}\n\n",
            )
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let mut events = client.resume_run("w", "t", "r", None).await.unwrap();
    assert!(events.next().await.unwrap().is_ok());
    assert!(events.next().await.unwrap().is_err());
}

#[tokio::test]
async fn audit_entries_follow_the_next_cursor() {
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/audit",
        get(|axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
            let entry = |n: i64| json!({"seq": n, "at_ms": 0, "actor": "ada", "action": "x", "target": "s", "detail": ""});
            match q.get("after").map(String::as_str) {
                Some("0") => Json(json!({"items": [entry(1), entry(2)], "next": 2})),
                _ => Json(json!({"items": [entry(3)]})),
            }
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let ids: Vec<_> = client
        .audit_entries("w")
        .map(|entry| entry.unwrap().seq)
        .collect()
        .await;
    assert_eq!(ids, [1, 2, 3]);
}

#[test]
fn a_service_url_with_credentials_is_refused() {
    assert!(Client::connect("https://user:pw@example.com", StaticCredential::new("t")).is_err());
    assert!(Client::connect("ftp://example.com", StaticCredential::new("t")).is_err());
}
