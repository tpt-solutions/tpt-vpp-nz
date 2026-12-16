# ADR-007: Policy DSL deferred until after the beta

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

Spec §3.3 and the todo (Phase 8) describe a policy DSL with `requires`,
`ensures` and `action` blocks, a parser, a type checker, an evaluator and a
fuzzed parser. The v1 product needs one policy, `ChargeWhenCheap`, plus
policies that can be saved, versioned and rolled back. Building a language
before the beta has run would fix its shape before any user has tried the
policies.

## Decision

- `ChargeWhenCheap` stays hard-coded in `vpp-engine`, with its preconditions
  and postconditions as Rust code. The engine's audit records already name each
  precondition, which keeps behaviour explainable.
- The DSL (grammar, parser, type checker, evaluator, fuzzing and docs) is
  deferred until after the 30-day beta, and is then driven by the beta's
  real policy requests.
- Policy parameters remain typed, validated and versioned (Phase 8 items done).

## Consequences

- Adding a new built-in policy means a Rust change and a release, not a config
  change. This is acceptable for v1.
- The `PolicyKind` enum is the extension point. The DSL, when it arrives, adds a
  kind that wraps a compiled policy.
