---
paths:
  - "src/gui/**"
  - "src/desktop/**"
  - "src/keeper/**"
  - "src/loader/pm_*.rs"
---

# PM and the desktop server

- **PM:**
  API threads rasterise into per-frame surfaces (`src/gui/surface.rs`); the GUI thread composites them (`sdl_renderer.rs`), alike on every compositor path (shadows ADR-0195; motion:
  `gui/effects.rs` how, `gui/window_effects.rs` which, ADR-0216; tests pin `WARPINE_ANIMATIONS=off`).
  Controls fill backgrounds through `Loader::fill_background` (ADR-0208).
  Input waits in one system queue (`pm_input.rs`, ADR-0051 / 0058); fingers become the mouse before it (`gui/touch.rs`, `loader/pm_touch.rs`, ADR-0240).
  One desktop server process per session (`src/desktop/`, `gui/desktop_server.rs`; a protocol change bumps its version; `WARPINE_DESKTOP=local` keeps it in-process); its clients are not trusted, and session state it alone holds joins its record (`desktop/state.rs`, ADR-0224) or `SdlRenderer::send_again`.
  The process manager is part of it (`desktop_server/processes*`, `src/keeper/`, ADR-0231): no program may reach it.
