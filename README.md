# tpt-vpp

A universal, deterministic energy-arbitrage platform. tpt-vpp connects to home
battery and EV hardware and schedules charging and discharging to minimise cost
against wholesale spot prices.

**Status:** pre-alpha. The core domain, storage, and decision engine are in
place. Price ingest, device adapters, the orchestrator and the UI are not built
yet. See [todo.md](todo.md) for the phased plan and [spec.txt](spec.txt) for the
design (where the two differ, `todo.md` wins).

## Principles

- **Fail-safe.** No command is emitted unless every precondition is proven.
  Missing, stale or forecast prices mean no action.
- **Deterministic and auditable.** The decision engine is pure. Given the same
  stored inputs it reproduces the same decision bit-for-bit.
- **Own the logic, not the hardware.** Adapters normalise vendor APIs into one
  `DeviceState` schema. Hardware-specific code stays at the edge.
- **Local first.** Self-hosted, SQLite by default, Postgres optional.

## Layout

```
crates/vpp-core/     domain types, units, time (NZ trading periods), config, logging
crates/vpp-store/    Store trait and SQLite backend
crates/vpp-engine/   decision engine (pure, property-tested)
schemas/             JSON Schemas for the wire contracts (schema version 1.0.0)
docs/adr/            architecture decision records
scripts/             repository checks (SPDX headers)
ui/                  web UI (Phase 7, not started)
```

## Build and test

Requires Rust 1.89 or newer (see `rust-version` in `Cargo.toml`).

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo deny check
scripts/check-spdx.sh
```

## Licence

Licensed under either of

- MIT licence ([LICENSE-MIT](LICENSE-MIT)), or
- Apache licence, version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)),

at your option. Every source file carries the SPDX identifier
`MIT OR Apache-2.0`. Dependencies must be permissive; see
[docs/adr/ADR-004-licensing-and-dependency-policy.md](docs/adr/ADR-004-licensing-and-dependency-policy.md).

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this work by you, as defined in the Apache-2.0 licence, shall be
dual licensed as above, without any additional terms or conditions. See
[CONTRIBUTING.md](CONTRIBUTING.md).

Copyright (c) 2026 TPT Solutions.
