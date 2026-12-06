//! The SDK against the real Agents server (the Rust binary, SQLite), a fake sign-in
//! provider that signs the test's token, and a fake model.
//!
//! Ignored by default because it needs the server binary:
//! `LOAMZ_AGENTS_BIN=/path/to/loamz-agents cargo test -p loamz-agents --test server -- --ignored`

use std::{
    io::Write,
    net::TcpListener as StdListener,
    path::PathBuf,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    response::IntoResponse,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::StreamExt;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use loamz_agents::{Client, Error, types};
use loamz_core::StaticCredential;
use serde_json::json;
use tokio::{net::TcpListener, process::Child};

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Serves discovery, the signing key, and a model that answers "pong".
async fn fake_provider(jwks: serde_json::Value) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}");
    let sse = |data: serde_json::Value| format!("data: {data}\n\n");
    let chat = move || {
        let body = [
            sse(
                json!({"id": "c", "object": "chat.completion.chunk", "model": "m",
                "choices": [{"index": 0, "delta": {"content": "po"}, "finish_reason": null}]}),
            ),
            sse(
                json!({"id": "c", "object": "chat.completion.chunk", "model": "m",
                "choices": [{"index": 0, "delta": {"content": "ng"}, "finish_reason": null}]}),
            ),
            sse(
                json!({"id": "c", "object": "chat.completion.chunk", "model": "m",
                "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5}}),
            ),
            "data: [DONE]\n\n".to_owned(),
        ]
        .concat();
        async move { ([("content-type", "text/event-stream")], body) }
    };
    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let uri = format!("{base}/jwks");
                async move { Json(json!({"jwks_uri": uri})).into_response() }
            }),
        )
        .route("/jwks", get(move || async move { Json(jwks) }))
        .route("/v1/chat/completions", post(chat));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// A fresh RSA key from the system's `openssl`: its PEM and public modulus (the exponent is 65537).
fn rsa_key() -> (String, Vec<u8>) {
    let run = |args: &[&str], input: Option<&str>| {
        let mut child = std::process::Command::new("openssl")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let pem = run(
        &[
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
        ],
        None,
    );
    let modulus = run(&["rsa", "-noout", "-modulus"], Some(&pem));
    let hex = modulus.trim().strip_prefix("Modulus=").unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    (pem, bytes)
}

struct Server {
    child: Child,
    url: String,
    _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

async fn start(admin: &str) -> (Server, String) {
    let bin = PathBuf::from(std::env::var_os("LOAMZ_AGENTS_BIN").expect("set LOAMZ_AGENTS_BIN"));
    let (pem, modulus) = rsa_key();
    let jwks = json!({"keys": [{
        "kty": "RSA", "kid": "k1", "use": "sig", "alg": "RS256",
        "n": URL_SAFE_NO_PAD.encode(modulus),
        "e": "AQAB",
    }]});
    let provider = fake_provider(jwks).await;
    let issuer = format!("http://127.0.0.1:{provider}");

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".into());
    let token = encode(
        &header,
        &json!({"sub": admin, "iss": issuer, "aud": "loamz-agents", "exp": now + 3600, "name": "Ada"}),
        &EncodingKey::from_rsa_pem(pem.as_bytes()).unwrap(),
    )
    .unwrap();

    // A free port is picked before the server binds it, and the server can lose a race
    // to create a fresh SQLite file under load, so a start that fails is tried again
    // with a new port and an empty directory.
    for _ in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let mut child = tokio::process::Command::new(&bin)
            .arg("serve")
            .env_clear()
            .env("LOAMZ_AGENTS_LISTEN", format!("127.0.0.1:{port}"))
            .env(
                "LOAMZ_AGENTS_DATABASE_URL",
                format!("sqlite:{}?mode=rwc", dir.path().join("a.db").display()),
            )
            .env("LOAMZ_AGENTS_OIDC_ISSUER", &issuer)
            .env("LOAMZ_AGENTS_ADMINS", admin)
            .env("LOAMZ_AGENTS_OPENAI_API_KEY", "test-key")
            .env("LOAMZ_AGENTS_OPENAI_BASE_URL", &issuer)
            .env("LOAMZ_AGENTS_FILES_DIR", dir.path().join("files"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                let url = format!("http://127.0.0.1:{port}");
                return (
                    Server {
                        child,
                        url,
                        _dir: dir,
                    },
                    token,
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    panic!("the server did not start");
}

#[tokio::test]
#[ignore = "needs LOAMZ_AGENTS_BIN"]
async fn a_conversation_end_to_end() {
    let (server, token) = start("ada").await;
    let client = Client::connect(&server.url, StaticCredential::new(token)).unwrap();

    let me = client.me_get().send().await.unwrap().into_inner();
    assert_eq!(me.subject, "ada");
    assert!(me.may_create_workspaces);

    let space = client
        .workspaces_create()
        .body_map(|b| b.name("sdk"))
        .send()
        .await
        .unwrap()
        .into_inner();
    let ws = space.id.as_str();

    let agent = client
        .agents_create()
        .ws(ws)
        .body_map(|b| b.name("helper").instructions("Say pong."))
        .send()
        .await
        .unwrap()
        .into_inner();
    let saved = client
        .agents_publish()
        .ws(ws)
        .id(&agent.id)
        .body_map(|b| b.version(agent.latest_version))
        .send()
        .await;
    saved.unwrap();

    let thread = client
        .threads_create()
        .ws(ws)
        .body_map(|b| b.agent_id(agent.id.clone()))
        .send()
        .await
        .unwrap()
        .into_inner();

    let mut events = client.stream_message(ws, &thread.id, "ping").await.unwrap();
    let mut run = None;
    let mut last = 0;
    let mut text = String::new();
    while let Some(event) = events.next().await {
        let event = event.unwrap();
        last = event.id;
        match event.event {
            types::StreamEvent::RunStarted { run_id, .. } => run = Some(run_id),
            types::StreamEvent::MessageDelta { text: piece } => text.push_str(&piece),
            types::StreamEvent::RunCompleted { text: full, .. } => assert_eq!(full, "pong"),
            other @ types::StreamEvent::RunFailed { .. } => panic!("{other:?}"),
            _ => {}
        }
    }
    assert_eq!(text, "pong");

    // Resume from the first event: the rest arrives, in order.
    let run = run.unwrap();
    let mut rest = client
        .resume_run(ws, &thread.id, &run, Some(1))
        .await
        .unwrap();
    let mut seen = Vec::new();
    while let Some(event) = rest.next().await {
        seen.push(event.unwrap().id);
    }
    assert_eq!(seen.last(), Some(&last));
    assert!(seen.iter().all(|id| *id > 1));

    // The audit trail pages.
    let entries: Vec<_> = client.audit_entries(ws).collect().await;
    assert!(!entries.is_empty());
    assert!(entries.iter().all(Result::is_ok));
}

#[tokio::test]
#[ignore = "needs LOAMZ_AGENTS_BIN"]
async fn errors_are_problem_documents() {
    let (server, token) = start("ada").await;
    let client = Client::connect(&server.url, StaticCredential::new(token)).unwrap();
    let error = client
        .threads_list()
        .ws("nothing")
        .send()
        .await
        .unwrap_err();
    let Error::ErrorResponse(problem) = error else {
        panic!("{error:?}")
    };
    assert_eq!(problem.status(), 404);
    assert_eq!(problem.title, "Not Found");

    let anonymous = Client::connect(&server.url, StaticCredential::new("not-a-token")).unwrap();
    let error = anonymous.me_get().send().await.unwrap_err();
    let Error::ErrorResponse(problem) = error else {
        panic!("{error:?}")
    };
    assert_eq!(problem.status(), 401);
}
