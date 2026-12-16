# ADR-001: All-Rust stack

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

The original spec (spec.txt §2) split the system across Go (orchestrator,
price ingest, adapters), Rust (decision engine) and TypeScript/PHP (UI). That
means several runtimes, several dependency ecosystems, and several places for
the same domain types to drift apart. The decision engine must be deterministic
and its decisions reproducible, which argues for one language end to end.

## Decision

Build everything in Rust in one Cargo workspace: core types, storage, engine,
price ingest, adapters, orchestrator and UI. Use a single set of domain types
across all components.

## Consequences

- One set of types for units, device state and rates. No cross-language schema drift
  inside the process. Wire contracts still use JSON Schema (ADR-002).
- Adapters for vendors that only have Go or Python SDKs are reimplemented in
  Rust, or run as isolated external processes that speak the JSON protocol.
- The UI uses a Rust web framework (Leptos or Dioxus; spike pending, ADR-005)
  compiled to WASM. Its toolchain must pass the licence policy (ADR-004).
- Reuse of tpt-swarm and tpt-lang is by reimplementation, not by import, because
  the todo says they are inspiration only.
