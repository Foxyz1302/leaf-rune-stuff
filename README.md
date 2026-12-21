# leaf-rune-stuff

Shared Rune crates for Foxyz's media apps (runebooru, starsync, future
ports): mpv-session (libmpv facade with exported DMA-BUF backend),
mpv-engine (vendored embedding core), leaf-ui (toasts and reusable UI
pieces), leaf-pasteboard (clipboard with honest sizes).

Consumers pin per-crate git tags and keep their Rune rev in lockstep
with this workspace. See `AGENTS.md`.
