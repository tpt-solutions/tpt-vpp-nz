# ADR-004: Licensing and dependency policy

- **Status:** Accepted
- **Date:** 2026-12-17

## Context

tpt-vpp will be published as open source. Its licence must allow commercial and
community use, must not force copyleft obligations on users, and must keep
the dependency tree easy to audit. The original spec (§7) proposed a mix of
proprietary and open-source components. `todo.md` supersedes that: everything
is dual licensed.

## Decision

1. **Project licence:** `MIT OR Apache-2.0`, dual, for all crates, UI and
   tooling. Copyright TPT Solutions. Contributions are accepted as issues only
   (CONTRIBUTING.md), so no code is received from outside.
2. **Dependency allow-list:** MIT, BSD-2/3-Clause, ISC, Unlicense, CC0-1.0,
   Unicode-3.0, Zlib, and dual `MIT OR Apache-2.0`. Apache-2.0 alone is
   rejected. So are GPL, AGPL, LGPL and MPL (`deny.toml`).
3. **Enforcement:** `cargo deny check` runs in CI. It covers licences, advisories,
   bans (wildcard versions are banned) and sources (crates.io only).
4. **Transitive dependencies** are checked by `cargo deny`, not only the direct ones.
5. **Third-party notices:** generated with `cargo-about` from the same allow-list.
6. **UI and JS/WASM toolchain:** the UI does not exist yet. When it does, its
   npm or wasm-bindgen dependencies go through the same policy. Currently no
   JavaScript or npm dependencies are present.
7. **Toolchain:** `rust-toolchain.toml` tracks stable. The MSRV is 1.89, set in
   `Cargo.toml` and checked in CI. The MSRV is raised deliberately, with an ADR
   note, and only when a security fix requires it. Example: the bundled SQLite
   fix in rusqlite 0.41 (RUSTSEC-2026-0459) required Rust 1.89.

## Accepted advisories

- **RUSTSEC-2026-0543 (chrono) and RUSTSEC-2026-0555 (chrono-tz).** Both are
  flagged unmaintained, with no safe upgrade. They are accepted for now because
  they are the only time and timezone crates in use. The migration (jiff is the
  candidate) is tracked in `todo.md` under Cross-Cutting. Each ignore in
  `deny.toml` names the advisory and must be removed when the migration lands.

## Consequences

- Adding a dependency means checking its licence and running `cargo deny`.
- Apache-only crates, which are common in parts of the ecosystem, need an
  explicit decision before they are added.
- Clean-room rules apply where community code is reused (Phase 4): any reused
  code must be permissively licensed, or it is re-implemented.
