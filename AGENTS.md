# leaf-rune-stuff — shared Rune crates for Foxyz's media apps

Public home for the crates shared between the owner's Rune apps
(runebooru, starsync, future Pixiv/unified ports). Name is deliberately
unserious; the code isn't.

## Consumers and pin lockstep

- Consumers (path deps while developing locally, git rev/tag in
  committed app manifests): starsync (`Foxyz1302/starsync-rs`, first
  consumer — these crates were migrated from its `shared/` + `vendor/`),
  runebooru (`Foxyz1302/runebooru`, migration pending reconciliation
  with its diverged `rune/leaf-*` and `vendor/mpv-engine` copies).
- **Lockstep rule:** the `rune` rev in this workspace's `Cargo.toml`
  must match every consuming app's rune rev — crates pass Rune types
  across boundaries, mismatched revs build two copies and break.
  Bump here and in the apps in coordinated changes.
- Release per crate with tags (`mpv-session-v0.1.0`, `leaf-ui-v0.1.0`);
  apps pin their own tag per crate.

## Crates

- `crates/mpv-session` — generic libmpv facade for Rune shells:
  exported DMA-BUF/D3D11 backend (primary, zero CPU copies) and
  software `Pixels` backend (fallback). Read its crate docs first.
- `crates/mpv-engine` — vendored toolkit-agnostic libmpv embedding
  core (upstream `ophymx/mpv-engine` 0.2.1 + local export work).
  `publish = false`; treat as vendored, patch minimally.
- `crates/leaf-ui` — toast state + pill, image fade-ins, Material-style
  interaction state layers (`controls`: `ButtonStyle`, `icon_button`,
  `text_button`, hover/press curves and colour). App-specific overlay
  constants stay in the consuming app.
- `crates/leaf-pasteboard` — clipboard copies with honest payload
  sizes on Rune Tx primitives.

## Commands

- Test: `cargo test` (needs system libmpv for mpv-session tests)
- Check one crate: `cargo check -p mpv-session`

## Rules

- App-agnostic: no app types, names, or strings in these crates.
  Consumers own presentation and policy.
- Upstream Rune first: issues get fast maintainer response; check
  `dev` before working around a Rune limitation. Known open issue
  affecting consumers: anomalyco/rune#8604 (Android blank render).
- Known work item: video export-size resize policy — currently the
  app-side 120 ms coalesce (starsync issue #60 tracks fixed-export
  vs threshold options; the sizing policy belongs in `mpv-session`).
- Keep crates small and single-purpose; new shared machinery lands
  here only after a second consumer needs it.
