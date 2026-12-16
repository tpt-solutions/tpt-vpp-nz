# Security review (pre-release)

Scope: the current tree on master, as of this review. It covers the decision engine, the
command path, the local API, the audit log, configuration and secrets, and the supply chain.
It is a self-review by the maintainer, not an independent audit. An external review is still
open (see todo.md, Phase 11).

## What was checked

| Area | Result |
|---|---|
| Command safety | Engine clamps every command to the device limits; preconditions and postconditions are checked; the audit record is appended before dispatch. Covered by 22 engine tests, including a 2000-case property test. |
| Audit integrity | SHA-256 hash chain; append-only enforced by SQLite triggers and a Postgres trigger. `GET /v1/audit/verify` detects edits to stored rows. |
| API authentication | Bearer token required on every route except `/v1/health`. Comparison is constant-time. The server refuses to start without a token (no anonymous mode). |
| Request handling | 64 KiB body limit; audit `limit` capped at 500; malformed bodies tested to return errors, not panics. |
| Secrets in logs | `Secret` values print as redacted in `Debug`; `ApiState` redacts its token. |
| Supply chain | `cargo deny` checks advisories, licences, bans and sources; RUSTSEC-2026-0459 (SQLite) fixed by upgrading rusqlite. |
| Container | Non-root (uid 10001), read-only root filesystem in the compose example, loopback port publish. |

## Findings still open

1. **Audit chain does not stop a full rewrite.** Someone with write access to the database file
   can recompute the whole chain. The chain detects partial tampering only. Mitigation to
   consider: periodically export the head hash somewhere the operator controls.
2. **Config file permissions on Windows.** `0600` is applied on Unix only. On Windows the file
   inherits the directory ACL. Restricting the ACL needs a Windows-specific step that is not
   written yet.
3. **The API token lives in plain text** in the config file or the `.env` file. Anyone who can
   read that file can control the devices. Environment variables are visible to other processes
   running as the same user.
4. **No TLS on the API.** The API is plain HTTP with a bearer token (ADR-006). The default bind is
   `127.0.0.1`. If an operator sets `TPT_VPP_LISTEN` to a public address, the token crosses the
   network in clear text. The docs say so; nothing enforces it.
5. **No rate limiting on failed authentication.** A caller on the same host can try tokens
   without delay. The token is 256 bits, so brute force is not practical, but there is no
   lockout or log of failures.
6. **Single-threaded HTTP server** (`tiny_http`). A slow client holds up the accept loop. Read
   timeouts for request bodies have not been checked.
7. **Postgres connections are plain text only.** The build has no TLS (see ADR-003 and the note in
   `crates/vpp-store/src/postgres.rs`). The connection refuses any URL without
   `sslmode=disable`, so credentials are never sent unencrypted by accident. A remote server
   that requires TLS (for example, a hosted Postgres) cannot be used until a TLS decision is made.
8. **Licence policy blocks the usual TLS stacks.** `native-tls` pulls in OpenSSL, which is banned
   and Apache-2.0 licensed. `rustls` pulls in `ring`, whose licence (Apache-2.0 AND ISC) is not
   on the allow-list. Adding TLS needs a decision to allow Apache-2.0 for dependencies.
9. **Credentials for devices are not stored yet.** Adapters that need vendor credentials (for
   example, the Powerwall) are not written. When they are, they must not go in the audit log.

## Things to do before a public release

- Decide on TLS for the Postgres backend and the API (finding 4, 7, 8).
- Add a failed-authentication counter and log line.
- Add read timeouts for request bodies.
- Add Windows ACL restriction for the config file.
- Get an external review of the command path and the audit chain.
