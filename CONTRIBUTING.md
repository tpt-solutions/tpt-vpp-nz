# Contributing to tpt-vpp

Thanks for your interest. This project handles real money and real hardware, so
the bar for changes to the decision engine and safety clamps is high.

## Licensing of contributions

tpt-vpp is dual licensed under MIT or Apache-2.0, at your option (see
[README.md](README.md)). By contributing you agree that your contribution is
licensed the same way, with no additional terms (inbound = outbound).

## Developer Certificate of Origin (DCO)

Every commit must carry a `Signed-off-by` line certifying the
[Developer Certificate of Origin 1.1](https://developercertificate.org/):

```
Signed-off-by: Your Name <you@example.com>
```

Add it automatically with `git commit -s`. Commits without it fail CI.

## Before you open a pull request

1. Run the checks in the README (`test`, `clippy -D warnings`, `fmt`, `deny`, `check-spdx`).
2. Add a test for every behaviour change. Engine changes need a property test
   or an explicit reason why one does not apply.
3. Every new `.rs` file starts with the SPDX header:
   `// SPDX-License-Identifier: MIT OR Apache-2.0`
4. New dependencies must be permissive (MIT, BSD, ISC, Unlicense, CC0, or dual
   MIT/Apache). Explain the choice in the PR. `cargo deny` enforces this.
5. Schema changes bump the version as described in `crates/vpp-core/src/lib.rs`
   and update the matching file in `schemas/`.
6. Architectural decisions get an ADR in `docs/adr/`.

## Safety-sensitive changes

Changes to `vpp-engine`, safety clamps, preconditions or postconditions need a
second reviewer. Keep the fail-safe default: when in doubt, the engine does
nothing.

## Code of conduct

Participation is governed by [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
