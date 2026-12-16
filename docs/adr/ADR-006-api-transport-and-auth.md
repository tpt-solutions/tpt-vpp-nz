# ADR-006: Local API transport and authentication

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

The UI, scripts and later the device adapter processes need to call the
orchestrator. The API must be safe on a home network, simple to run on a
Raspberry Pi, and easy to test without a socket.

## Decision

- **Transport:** HTTP/1.1 with JSON bodies, served by `tiny_http` (synchronous,
  permissive licence). It fits the synchronous store and orchestrator, and it
  avoids an async runtime. The routing layer is a pure function, so tests
  need no socket.
- **Bind address:** loopback by default (`127.0.0.1:8740`). Binding to another
  address is an explicit configuration change.
- **Authentication:** a single bearer token from `api.token` or
  `TPT_VPP_API_TOKEN`, required on every route except `GET /v1/health`. The
  server refuses to start without a token; there is no anonymous mode. The
  comparison is constant-time.
- **TLS:** not in v1. Loopback traffic does not need it. Remote access will
  need a reverse proxy or a TLS decision (see the Phase 5 TLS item).
- **Limits:** request bodies capped at 64 KiB; audit pages capped at 500 entries.
- **WebSocket and user accounts:** deferred. The UI can poll in v1. Per-user
  accounts replace the single token when more than one person uses an install.

## Consequences

- The token is a shared secret held in config. Anyone with it has full control,
  including the emergency stop and the policy history. This is acceptable for a
  single-household, loopback install. It is not acceptable for a hosted service.
- Every route is covered by tests that call the handler directly, plus one
  socket test that exercises the server.
