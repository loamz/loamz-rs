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
        "/api/v1/workspaces/w/sessions",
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
    let error = client.sessions_list().ws("w").send().await.unwrap_err();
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
        "/api/v1/workspaces/w/sessions/t/messages",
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
    assert!(client.chat("w", "t", "hi").await.is_err());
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

/// A server-sent event of the conversation's stream.
fn frame(id: i64, data: &serde_json::Value) -> String {
    format!("id: {id}\ndata: {data}\n\n")
}

fn event_stream(body: String) -> Response {
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

/// A conversation as `sessions_get` gives it, in this state, with one message.
fn session(state: &str, live: i64, unread: bool) -> Response {
    Json(json!({
        "id": "t", "kind": "chat", "agent_id": "", "title": "", "created_ms": 1, "updated_ms": 1, "asks": [],
        "state": state, "live": live,
        "messages": [{"id": "m1", "role": "user", "text": "hi", "calls": [], "created_ms": 1, "failed": false,
                      "files": [], "unread": unread}],
    }))
    .into_response()
}

fn accepted() -> Response {
    (StatusCode::ACCEPTED, Json(json!({"id": "m1", "live": 10}))).into_response()
}

type After = axum::extract::Query<std::collections::HashMap<String, String>>;

fn after(query: &After) -> i64 {
    query.get("after").map_or(0, |a| a.parse().unwrap())
}

#[tokio::test]
async fn live_events_arrive_typed_after_the_last_id_and_unknown_kinds_are_skipped() {
    let mock = Mock::start(Router::new().route(
        "/api/v1/workspaces/w/sessions/t/live",
        get(|query: After| async move {
            let all = [
                (1, json!({"type": "message.delta", "text": "Hel"})),
                (2, json!({"type": "something.new"})),
                (3, json!({"type": "message.delta", "text": "lo"})),
            ];
            let from = after(&query);
            let shown = all.iter().filter(|(id, _)| *id > from);
            event_stream(shown.map(|(id, data)| frame(*id, data)).collect())
        }),
    ))
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let mut events = client.live("w", "t", Some(1)).await.unwrap();
    let only = events.next().await.unwrap().unwrap();
    assert_eq!(only.id, 3);
    assert!(matches!(only.event, types::StreamEvent::MessageDelta { ref text } if text == "lo"));
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn a_chat_follows_its_own_answer_across_a_broken_stream() {
    let mock = Mock::start(
        Router::new()
            .route("/api/v1/workspaces/w/sessions/t/messages", post(|| async { accepted() }))
            .route("/api/v1/workspaces/w/sessions/t", get(|| async { session("working", 13, false) }))
            .route(
                "/api/v1/workspaces/w/sessions/t/live",
                get(|query: After| async move {
                    let body = match after(&query) {
                        // What an earlier message led to, then this one, then the connection drops.
                        10 => [
                            frame(11, &json!({"type": "run.completed", "text": "earlier", "input_tokens": 1, "output_tokens": 1, "cached_tokens": 0})),
                            frame(12, &json!({"type": "message.taken", "id": "m1", "text": "hi", "cause": "message", "created_ms": 1, "files": []})),
                            frame(13, &json!({"type": "message.delta", "text": "Hel"})),
                        ]
                        .concat(),
                        13 => [
                            frame(14, &json!({"type": "message.delta", "text": "lo"})),
                            frame(15, &json!({"type": "run.completed", "text": "Hello", "input_tokens": 1, "output_tokens": 1, "cached_tokens": 0})),
                        ]
                        .concat(),
                        other => panic!("after {other}"),
                    };
                    event_stream(body)
                }),
            ),
    )
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let events: Vec<_> = client.chat("w", "t", "hi").await.unwrap().collect().await;
    let ids: Vec<_> = events.iter().map(|e| e.as_ref().unwrap().id).collect();
    assert_eq!(ids, [12, 13, 14, 15]);
}

#[tokio::test]
async fn a_chat_whose_answer_ended_while_away_says_the_conversation_changed() {
    let mock = Mock::start(
        Router::new()
            .route(
                "/api/v1/workspaces/w/sessions/t/messages",
                post(|| async { accepted() }),
            )
            .route(
                "/api/v1/workspaces/w/sessions/t",
                get(|| async { session("idle", 20, false) }),
            )
            .route(
                "/api/v1/workspaces/w/sessions/t/live",
                get(|| async { event_stream(frame(11, &json!({"type": "session.changed"}))) }),
            ),
    )
    .await;
    let client = Client::connect(&mock.url, StaticCredential::new("t")).unwrap();
    let events: Vec<_> = client.chat("w", "t", "hi").await.unwrap().collect().await;
    let [Ok(last)] = events.as_slice() else {
        panic!("{events:?}")
    };
    assert_eq!(last.id, 20);
    assert!(matches!(last.event, types::StreamEvent::SessionChanged));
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
