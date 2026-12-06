# Loamz Rust SDK

Async Rust client for the Loamz Agents API.

- `loamz-agents`: every call and model, generated from the spec; plus the run event stream and paging.
- `loamz-core`: where the token comes from, which calls are retried.
- `loamz`: one entry point for both.

```rust
let client = loamz::agents::Client::from_env()?; // LOAMZ_URL, LOAMZ_TOKEN or LOAMZ_TOKEN_FILE
let thread = client.threads_create().ws("w").body_map(|b| b.agent_id("a")).send().await?;
let mut events = client.stream_message("w", &thread.id, "Hello").await?;
```

Errors from the server arrive as `Error::ErrorResponse` with a typed problem document.
The token is read again before every request, so a rotated file works. Only calls that
are safe to repeat are retried; a message is sent once. Use HTTPS for remote servers.

## Regenerate

```bash
contracts/vendor.sh          # copy the spec from ../loamz-agents (main)
cargo run -p loamz-generate  # rewrite crates/loamz-agents/src/generated.rs
```

## Test

`cargo test` runs the checks against a local mock. With the server binary built from
`loamz-agents/rs`, the SDK is also tested against the real server:

```bash
LOAMZ_AGENTS_BIN=/path/to/loamz-agents cargo test -p loamz-agents --test server -- --ignored
```
