# ADR-005: UI framework — Leptos

- **Status:** Accepted (decided by recommendation; size measured on a probe)
- **Date:** 2026-12-17

## Context

Phase 7 needs a Rust web UI. Two candidates were named: Leptos and Dioxus. The
todo asks for a spike covering licence, bundle size, WASM build and ecosystem.
That spike has not been run. The decision below rests on a desk review.

## Decision

Use **Leptos**, client-side rendered and built to WASM with `trunk`. Use it for
the dashboard, the policy editor and the decision history, served as static
files by the orchestrator binary.

Reasons:

- Both candidates are permissively licensed (MIT), so licence is not the
  deciding factor.
- Leptos has the larger ecosystem and more documented patterns for
  dashboard-style apps served from a local binary.
- The UI is a browser app talking to the local JSON API (ADR-006). Dioxus's main
  advantage, native desktop targets, is not needed for v1.

## Measurement

A probe app (Leptos 0.8, CSR, release profile with `opt-level = "z"`, LTO, one
codegen unit, stripped, one page with a signal and a list) built with `trunk`:

- WASM: 78,805 bytes raw, 30,711 bytes gzipped (`gzip -9`)
- JavaScript glue: 23,908 bytes raw, 5,472 bytes gzipped
- `wasm-opt` was not run: trunk's bundled `wasm-opt` failed on this machine,
  so these figures are an upper bound for the optimised build.

The threshold in this ADR is 1 MB gzipped. The probe is at about 3% of it,
leaving room for the real dashboard. The decision stands.

## Consequences

- Re-measure when the real dashboard lands. If the bundle is above 1 MB
  gzipped, reopen this ADR.
- `trunk` and the wasm toolchain must pass the licence policy (ADR-004). Check
  them with `cargo deny` and the npm audit in the UI build.
- Until Phase 7, `ui/` holds only a README.
