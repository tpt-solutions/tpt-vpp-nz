# ADR-003: Storage trait, SQLite default, optional Postgres, no TimescaleDB

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

tpt-vpp is self-hosted and local-first. Beta users run it on a Raspberry Pi or
a home PC. A hosted multi-tenant option may come later (Phase 11). Telemetry
volume is modest: a few devices, one sample per device per five minutes, plus
an audit record per decision. TimescaleDB would add a server dependency and
licence questions for little benefit at this volume.

## Decision

- `vpp-store` defines a `Store` trait. The orchestrator depends on the trait,
  not on a backend.
- SQLite is the default backend, using the bundled build (public domain SQLite
  via the MIT-licensed `rusqlite`).
- Postgres is an optional backend for hosted use (Phase 9). It must implement
  the same trait and pass the same contract tests.
- Records are stored as schema-versioned JSON with indexed key columns. This
  keeps the two backends in step.
- The audit table is append-only, enforced by database triggers.
- No TimescaleDB, and no other time-series extension, in v1.

## Consequences

- Backend-specific SQL stays inside `vpp-store`.
- Migrations are ordered and never edited once shipped. New schema changes are new migrations.
- Hash chaining of the audit log (Phase 8) is layered on top of the table. It does
  not depend on the backend.
