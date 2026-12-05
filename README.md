# Loamz Rust SDK

Async Rust clients for the Loamz Agents and Data REST APIs.

- `loamz-core` supplies credentials, HTTP retries and RFC 9457 errors.
- `loamz-agents` exposes the generated API and helpers for conversations,
  resumable run events and binary files.
- `loamz-data` exposes the generated Data API.
- `loamz` provides both clients through one entry point.

Set `LOAMZ_URL` to the service base URL, `LOAMZ_WORKSPACE` to the workspace ID,
and `LOAMZ_TOKEN_FILE` to the path of a bearer token file. `LOAMZ_TOKEN` takes
precedence when set. The client reads the credential anew before every attempt.
Use HTTPS for remote services.

```rust
let loamz = loamz::Client::from_env()?;
let workspaces = loamz::data::apis::workspaces_api::workspaces_list(loamz.data.transport(), "org-id").await?;
```

Use the individual clients when Agents and Data have different service URLs or
token audiences. `loamz::Client::from_clients` accepts both.

## Chat example

```bash
LOAMZ_URL=http://127.0.0.1:8011 \
LOAMZ_TOKEN_FILE=/path/to/agents-token \
LOAMZ_WORKSPACE=workspace-id \
LOAMZ_AGENT_ID=published-agent-id \
cargo run --example chat
```

The token needs the `loamz-agents` audience. You can pass the agent ID and prompt
as positional arguments. For applications that resume a disconnected run,
save the `run_id` from `run.started` and the most recent event's `id`. Call
`threads_run_events` with that ID to receive only later events.

## Regenerate clients

`scripts/generate.sh` generates Rust, Python, TypeScript (Fetch), and Go from
the vendored Agents and Data OpenAPI contracts. It requires Java 21, Python
with `scripts/requirements.txt` installed, and the pinned Rust toolchain.
The first run downloads a checksum-verified OpenAPI Generator JAR. You can
provide it with `OPENAPI_GENERATOR_JAR` for offline regeneration.

Commit Rust output under `crates/loamz-{agents,data}/src/generated`. The
standalone Python, TypeScript and Go outputs go under `generated/<language>/<area>`.
To generate one language, run `scripts/generate.sh rust`, `python`,
`typescript-fetch`, or `go` as the argument. Use `contracts/vendor.sh agents` or
`contracts/vendor.sh data` to update the source commit and checksum before
regenerating. The [handoff](notes/cx-rust-sdk.md) records the generator choices.
