use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use futures_util::{StreamExt, TryStreamExt, stream};
use loamz::{
    Error, FileCredential, StaticCredential,
    agents::{Client, EventKind, models::NewThread},
    data,
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

struct Mock {
    url: String,
    task: JoinHandle<()>,
}

impl Mock {
    async fn start(routes: Router) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/door/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, Router::new().nest("/door", routes))
                .await
                .unwrap();
        });
        Self { url, task }
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn problem(status: StatusCode, kind: &str, detail: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/problem+json")],
        Json(json!({"type": kind, "status": status.as_u16(), "detail": detail})),
    )
        .into_response()
}

fn assert_token(headers: &HeaderMap, expected: &str) {
    assert_eq!(headers[header::AUTHORIZATION], format!("Bearer {expected}"));
}

#[tokio::test]
async fn generated_data_retries_and_reads_the_rotated_token_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    tokio::fs::write(&path, "first\n").await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(Router::new().route(
        "/api/v1/orgs/org/workspaces",
        get({
            let path = path.clone();
            let calls = calls.clone();
            move |headers: HeaderMap| async move {
                match calls.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        assert_token(&headers, "first");
                        tokio::fs::write(path, "second\n").await.unwrap();
                        let mut response =
                            problem(StatusCode::TOO_MANY_REQUESTS, "about:blank", "slow down");
                        response
                            .headers_mut()
                            .insert(header::RETRY_AFTER, "1".parse().unwrap());
                        response
                    }
                    1 => {
                        assert_token(&headers, "second");
                        problem(StatusCode::BAD_GATEWAY, "about:blank", "transient failure")
                    }
                    _ => {
                        assert_token(&headers, "second");
                        Json(json!({"items":[]})).into_response()
                    }
                }
            }
        }),
    ))
    .await;
    let client = data::Client::new(&mock.url, "ws", FileCredential::new(path)).unwrap();
    let start = Instant::now();
    data::apis::workspaces_api::workspaces_list(client.transport(), "org")
        .await
        .unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn quota_and_post_failures_are_not_retried() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start(
        Router::new()
            .route(
                "/api/v1/workspaces/ws/files/v/full",
                put({
                    let calls = calls.clone();
                    async move || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        problem(
                            StatusCode::TOO_MANY_REQUESTS,
                            "about:blank",
                            "the workspace's file storage is full",
                        )
                    }
                }),
            )
            .route(
                "/api/v1/workspaces/ws/threads/t/messages",
                post({
                    let calls = calls.clone();
                    async move || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        problem(StatusCode::SERVICE_UNAVAILABLE, "about:blank", "try later")
                    }
                }),
            ),
    )
    .await;
    let client = Client::new(&mock.url, "ws", StaticCredential::new("token")).unwrap();
    let Err(Error::Http {
        status: StatusCode::TOO_MANY_REQUESTS,
        problem: Some(quota),
        ..
    }) = client.upload_file("v", "full", "file").await
    else {
        panic!("expected the quota problem");
    };
    assert_eq!(
        quota.detail.as_deref(),
        Some("the workspace's file storage is full")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        client.threads_send_message("t", "try again").await,
        Err(Error::Http {
            status: StatusCode::SERVICE_UNAVAILABLE,
            ..
        })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn retry_after_beyond_the_wait_budget_is_returned_to_the_caller() {
    let mock = Mock::start(Router::new().route(
        "/healthz",
        get(async || {
            let mut response = problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "about:blank",
                "maintenance",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, "60".parse().unwrap());
            response
        }),
    ))
    .await;
    let client = data::Client::new(&mock.url, "ws", StaticCredential::new("token")).unwrap();
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        data::apis::system_api::system_healthz(client.transport()),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(
        matches!(error, Error::Http { retry_after: Some(wait), .. } if wait == Duration::from_secs(60))
    );
}

fn sse(chunks: Vec<Bytes>) -> Response {
    (
        [(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")],
        Body::from_stream(stream::iter(
            chunks.into_iter().map(Ok::<_, std::io::Error>),
        )),
    )
        .into_response()
}

#[tokio::test]
async fn chat_stream_resumes_with_original_run_and_last_event_id() {
    let mock = Mock::start(Router::new()
        .route("/api/v1/workspaces/ws/threads", post(async |headers: HeaderMap, Json(body): Json<Value>| {
            assert_token(&headers, "token");
            assert_eq!(body, json!({"agent_id":"published"}));
            (StatusCode::CREATED, Json(json!({
                "id":"t", "agent_id":"published", "title":"", "created_ms":1, "updated_ms":1
            })))
        }))
        .route("/api/v1/workspaces/ws/threads/t/messages", post(async |headers: HeaderMap, Json(body): Json<Value>| {
            assert_token(&headers, "token");
            assert_eq!(body, json!({"text":"hello"}));
            sse(vec![
                Bytes::from_static(b": keepalive\r\nid: 1\r\nevent: run.started\r\ndata: {\"type\":\"run.started\",\"run_id\":\"r\",\"model\":\"canned\"}\r\n\r\n"),
                Bytes::from_static(b"id: 2\nevent: message.delta\ndata: {\"type\":\"message.delta\",\"text\":\"caf\xc3"),
                Bytes::from_static(b"\xa9\"}\n\n"),
            ])
        }))
        .route("/api/v1/workspaces/ws/threads/t/runs/r/events", get(async |headers: HeaderMap, Query(query): Query<std::collections::HashMap<String, String>>| {
            assert_token(&headers, "token");
            assert_eq!(query.get("after").map(String::as_str), Some("2"));
            sse(vec![Bytes::from_static(concat!(
                "id: 3\nevent: tool.started\ndata: {\"type\":\"tool.started\",\"id\":\"call\",\"name\":\"read\",\"arguments\":{}}\n\n",
                "id: 4\nevent: tool.finished\ndata: {\"type\":\"tool.finished\",\"id\":\"call\",\"name\":\"read\",\"ok\":true,\"output\":\"done\"}\n\n",
                "id: 5\nevent: run.completed\ndata: {\"type\":\"run.completed\",\"text\":\"café\",\"input_tokens\":2,\"output_tokens\":1}\n\n"
            ).as_bytes())])
        }))).await;
    let client = Client::new(&mock.url, "ws", StaticCredential::new("token")).unwrap();
    let thread = client
        .threads_create(NewThread {
            agent_id: Some(Some("published".into())),
            ..NewThread::default()
        })
        .await
        .unwrap();
    let mut stream = client
        .threads_send_message(&thread.id, "hello")
        .await
        .unwrap();
    let start = stream.next().await.unwrap().unwrap();
    let EventKind::RunStarted { run_id, .. } = start.kind else {
        panic!("expected run.started");
    };
    assert_eq!(start.id, 1);
    let delta = stream.next().await.unwrap().unwrap();
    assert!(matches!(delta.kind, EventKind::MessageDelta { text } if text == "café"));
    assert!(matches!(stream.next().await, Some(Err(Error::Protocol(_)))));
    let events: Vec<_> = client
        .threads_run_events(&thread.id, &run_id, Some(delta.id))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert_eq!(
        events.iter().map(|event| event.id).collect::<Vec<_>>(),
        [3, 4, 5]
    );
    assert!(matches!(events[0].kind, EventKind::ToolStarted { .. }));
    assert!(matches!(
        events[1].kind,
        EventKind::ToolFinished { ok: true, .. }
    ));
    assert!(matches!(
        events[2].kind,
        EventKind::RunCompleted {
            output_tokens: 1,
            ..
        }
    ));
}

#[tokio::test]
async fn files_use_binary_bodies_and_segment_encoded_paths() {
    let file = Bytes::from_static(b"\0\xff loamz\n");
    let mock = Mock::start(
        Router::new().route(
            "/api/v1/workspaces/ws/files/{volume}/{*path}",
            put(
                async move |Path((volume, path)): Path<(String, String)>,
                            headers: HeaderMap,
                            body: Bytes| {
                    assert_eq!((volume.as_str(), path.as_str()), ("v", "folder a/é.bin"));
                    assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
                    assert_eq!(body, file);
                    StatusCode::NO_CONTENT
                },
            )
            .get(async move |Path((_, path)): Path<(String, String)>| {
                assert_eq!(path, "folder a/é.bin");
                (
                    [(header::CONTENT_TYPE, "application/octet-stream")],
                    Bytes::from_static(b"\0\xff loamz\n"),
                )
            }),
        ),
    )
    .await;
    let client = Client::new(&mock.url, "ws", StaticCredential::new("token")).unwrap();
    client
        .upload_file("v", "folder a/é.bin", b"\0\xff loamz\n".as_slice())
        .await
        .unwrap();
    let received: Vec<_> = client
        .download_file("v", "folder a/é.bin")
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    assert_eq!(received.concat(), b"\0\xff loamz\n");
    assert!(matches!(
        client.download_file("v", "../other/file").await,
        Err(Error::Config(_))
    ));
}

#[tokio::test]
async fn credentials_stay_on_the_configured_service_origin() {
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    let target = Mock::start(Router::new().route(
        "/sink",
        get(async move || {
            count.fetch_add(1, Ordering::SeqCst);
            StatusCode::NO_CONTENT
        }),
    ))
    .await;
    let redirect = format!("{}sink", target.url);
    let source = Mock::start(Router::new().route(
        "/healthz",
        get(async move |headers: HeaderMap| {
            assert!(!headers.contains_key(header::AUTHORIZATION));
            (
                StatusCode::TEMPORARY_REDIRECT,
                [(header::LOCATION, redirect)],
            )
        }),
    ))
    .await;
    let client = data::Client::new(&source.url, "ws", StaticCredential::new("token")).unwrap();
    assert!(matches!(
        data::apis::system_api::system_healthz(client.transport()).await,
        Err(Error::Protocol(_))
    ));
    let request = client
        .transport()
        .request(axum::http::Method::GET, format!("{}sink", target.url))
        .build()
        .unwrap();
    assert!(matches!(
        client.transport().execute(request).await,
        Err(Error::Config(_))
    ));
    assert_eq!(requests.load(Ordering::SeqCst), 0);
}
