# Rust SDK handoff

The SDK is on `task/cx-sdk` in `loamz-rs-cx`. The original `loamz-rs` folder
had no Git metadata. This worktree was based on a snapshot of its placeholder
files, as agreed with the lead.

## Contracts and generation

- Agents `next` is from `6854ea3460ab7b7f20aa36b8cae1ff62a66cd3ba`.
- Data `v1` is from `0fa13ffa6008aa4be74f9d3b747ee4b062e035a7`.

Both sources are vendored with a SHA-256 checksum. OpenAPI Generator 7.21.0
generates directly from OpenAPI 3.1. The generation input excludes
`x-internal` operations. The upstream Data spec's internal Airflow poll
response has two stray fields that fail OpenAPI validation. The vendored
file keeps them, and generation validates the public input. The input also
declares the bearer auth already described by Agents and represents
octet-stream bodies as binary.

The Rust templates use the shared transport and return streaming or binary
responses as raw HTTP responses. Generated Rust source is checked in. Python,
TypeScript and Go clients are generated on demand, with their fingerprints
checked in. The Go generator renames input models where a name would collide
with a generated constructor, and prefixes enum constants.

I considered Progenitor with Apiture's OpenAPI down-converter, and oas3-gen.
Progenitor would add a 3.1-to-3.0 conversion and a separate toolchain for the
other languages. OpenAPI Generator could build all four from the same 3.1
input. [OpenAPI Generator Rust reference](https://openapi-generator.tech/docs/generators/rust/)
[Apiture down-converter](https://github.com/apiture/openapi-down-convert)
[oas3-gen](https://github.com/eklipse2k8/oas3-gen)

## Rust behavior

The transport reloads bearer credentials on each authenticated attempt and
keeps them on the configured service origin. It retries replayable,
idempotent requests on transient 429 and 5xx responses. It honors Retry-After
within a 30-second per-retry ceiling and returns longer delays to the caller.
Budget and quota refusals return immediately. A chat POST is sent once.
Resume a disconnected run with the run ID and the last event ID.

## Verification

- `cargo fmt --all --check` and Clippy with `-D warnings` passed.
- `cargo test --locked --offline` passed six HTTP integration tests against a
  local mock. They cover Data retries, token-file rotation, quota refusal,
  redirect handling, Agents event replay, and binary file transfer.
- `cargo deny check` and `cargo audit` passed. Deny warns about two transitive
  versions of `syn`.
- All four languages regenerated from both contracts. The second run
  reproduced the Rust files and the checked-in fingerprints.
- Both Python packages compiled and imported. The generated Data
  `setup.py` emitted an invalid escape sequence warning.
- Both TypeScript clients passed strict type checking. Both Go clients
  compiled with `go test -mod=mod ./...`.

The `chat` example used a token file, workspace, and published-agent ID
against a loopback mock. It printed the following line.

```text
Hello from the SDK mock.
```

The real Agents server run is pending lead review. Set `LOAMZ_URL`,
`LOAMZ_TOKEN_FILE`, `LOAMZ_WORKSPACE`, and `LOAMZ_AGENT_ID`, then run
`cargo run --example chat`. The generated Python, TypeScript and Go clients
were checked locally for compilation or import. The handwritten streaming
and retry helpers and HTTP integration coverage in this work are for Rust.
