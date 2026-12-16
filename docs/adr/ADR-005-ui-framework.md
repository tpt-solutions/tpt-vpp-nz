# ADR-005: UI framework — Leptos

- **Status:** Accepted (decided by recommendation; measurements pending)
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

## Consequences

- Before Phase 7 work starts, measure the WASM bundle size and the build time for
  one dashboard page. If the bundle is above 1 MB gzipped, reopen this ADR.
- `trunk` and the wasm toolchain must pass the licence policy (ADR-004). Check
  them with `cargo deny` and the npm audit in the UI build.
- Until Phase 7, `ui/` holds only a README.
