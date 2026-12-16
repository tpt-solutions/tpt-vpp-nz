# ADR-002: IPC as JSON over local HTTP or Unix socket, with versioned JSON Schema

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

Components run as separate processes: the orchestrator, price ingest, and one
process per device adapter (spec §3.2, Phase 4). They need a protocol that is
simple to debug, easy to implement in any language, and firm enough to catch
drift between versions. gRPC was considered and rejected: it adds build-time
code generation and a heavier dependency tree for little gain on a local host.

## Decision

- Transport: JSON over HTTP on loopback, or a Unix domain socket where that
  is supported.
- Contracts: JSON Schema files in `schemas/`, versioned with SemVer. The
  current version is 1.0.0. `vpp_core::SCHEMA_VERSION` must match.
- Compatibility: a reader accepts any document with the same major version.
  Minor versions only add optional fields. Unknown fields are ignored. A major
  bump is needed for any removal, rename or change in meaning.
- Tests: `vpp-core` checks that each Rust type's serialised fields match its
  schema, so a new field without a schema entry fails the build.

## Consequences

- Adapter authors can implement the protocol from the schema alone.
- Schema changes need a version bump and a matching test update. This is
  deliberate friction.
- Adapter contract tests (Phase 4) run the same JSON fixtures against every adapter.
