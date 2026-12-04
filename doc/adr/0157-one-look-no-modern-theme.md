# ADR-0157: One look; the modern theme is dropped

- **Status:** Accepted
- **Date:** 2026-12-04
- **Supersedes:** ADR-0121

## Context

ADR-0118 added an experimental `modern` theme (rounded, shadowed frames, menus and controls). ADR-0121 took it off `main` to the branch `feature/modern-theme`, to come back once the PM widgets were done. Since then Warpine's one look has grown into a mix of OS/2 Warp 3 and Warp 4: Warp 4 frame controls (ADR-0140) and system colours sampled from Warp 3 (ADR-0154). The user decided that this look is enough and that the modern theme will not come back.

## Decision

1. Warpine has one look, the Warp 3 / Warp 4 one on `main`; no theme mechanism and no second set of drawing paths.
2. The branch `feature/modern-theme` is deleted, locally and on the remote. Its last commit, `703782d`, is part of `main`'s history, so the code stays in the history.
3. The TODOs no longer plan to bring the theme back.

## Consequences

- New widgets are drawn once, in the one look, and golden pictures have one set.
- `WARPINE_THEME` stays unread; desktop protocol versions are unaffected (11 remains retired).
- Rendering work that does not change the look (GPU composition, damage, latency) stays open in the TODOs.
