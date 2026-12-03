# ADR-0149: OS/2 Warp 3's colours as the default system colours

- **Status:** Accepted (replaces the default colours of ADR-0140's controls and of the system colour table)
- **Date:** 2026-12-03
- **Sources:** [File:Os2-warp-3.png](https://en.wikipedia.org/wiki/File:Os2-warp-3.png) (Wikipedia; an 800 × 600 screenshot of OS/2 Warp 3, SHA-256 `6423d6847eff3006d6c68ebab88284e55d481e82f0623ce681e9d24fda307e39`)

## Context

Warpine drew with colours of its own: a green desktop (`#408040`), navy and dark-grey title bars, and a beige control face (`#D4D0C8`). The project's owner chose OS/2 Warp 3's colour scheme as the default instead, and named a public screenshot of Warp 3 as the reference. No public document lists the default `SYSCLR_*` values, so they are measured from that screenshot. The system menu's items already follow an IBM screenshot (GG24-3732) in the same way.

## Decision

The default colours are those measured from the screenshot, averaged over regions and rounded where the capture is noisy:

| Element | Measured | Default |
|---|---|---|
| Desktop (`SYSCLR_BACKGROUND`) | `#007E7E` | `#008080` |
| Active title bar (`SYSCLR_ACTIVETITLE`, `…TEXTBGND`) / its text | `#3E007E` / white | `#400080` / `#FFFFFF` |
| Inactive title bar (`SYSCLR_INACTIVETITLE`, `…TEXTBGND`) / its text | `#CCCCCC` / `#808080` | `#CCCCCC` / `#808080` |
| Dialog, button and menu faces (`SYSCLR_DIALOGBACKGROUND`, `SYSCLR_BUTTONMIDDLE`, `SYSCLR_MENU`) | `#CCCCCC` | `#CCCCCC` |
| Window background (`SYSCLR_WINDOW`) | `#FCFCFC` | `#FFFFFF` (unchanged) |

- **One place.** The values are named once, as `WARP3_*` in `constants.rs`. The system colour table's defaults, the desktop (`DESKTOP_BG`, which the desktop server uses too), the menu face, the control face and the title bars all take them.
- **What stays.** ADR-0140's Warp 4-style raised and sunken controls keep their shapes; only their colours change. The selection and menu highlight (navy, white text) stay, since the screenshot shows neither.
- **Applying changes.** `WinSetSysColors` still changes the title bars and the `SYSCLR_*` values programs draw with. The desktop and the control and menu faces do not read the table yet (`doc/TODOs.md`; the controls and menus do since the addendum below).

## Consequences

- Warpine looks like OS/2 Warp 3: a teal desktop, purple active title bars, grey faces.
- The golden pictures and the README screenshots are regenerated, and the tests that look for title-bar or desktop pels use the new colours.
- **Unverified:** every value is measured from a lossy screenshot and rounded, not taken from IBM's data; the menu highlight and selection colours are Warpine's.

## Addendum (2026-12-03): controls and menus follow the table

- **What reads it now.** The built-in controls and the menus take their colours from the system colour table when they paint, so `WinSetSysColors` changes them:
  - push buttons, arrows, sliders and the other faces: `SYSCLR_BUTTONMIDDLE`;
  - entry fields, MLEs, list boxes and check boxes: `SYSCLR_ENTRYFIELD`;
  - scroll-bar shafts: `SYSCLR_SCROLLBAR`;
  - selections without presentation parameters: `SYSCLR_HILITEBACKGROUND` / `SYSCLR_HILITEFOREGROUND`;
  - dialogs: `SYSCLR_DIALOGBACKGROUND`, and behind controls in a client, `SYSCLR_WINDOW`;
  - menu bars, pull-downs and pop-up menus: `SYSCLR_MENU`, `SYSCLR_MENUTEXT`, `SYSCLR_MENUHILITEBGND`, `SYSCLR_MENUHILITE`, `SYSCLR_MENUDISABLEDTEXT`.
- **Repainting.** A change also repaints every visible built-in control, as the PM Reference says "all windows in the system are invalidated".
- **What does not, yet: the desktop** (done since: ADR-0154 keeps one table for the session in the desktop server, and the desktop follows `SYSCLR_BACKGROUND`). Each OS/2 process keeps its own table, while the PM Reference describes the system colours as one set for the whole system. The desktop background is drawn by the session's desktop server, which has no table. Sharing the table across the session (in the desktop server, sent over its protocol) is a decision of its own, with its own ADR; until then the desktop keeps Warp 3's teal, and one program's `WinSetSysColors` changes only its own windows (`doc/TODOs.md`).
- **Test.** `samples/pm_syscolor_test` changes five colours and reads four controls back with `GpiQueryPel`; `gui_system_colours_match_golden` holds the picture with the menu bar.
- **Unverified:** which index each part of a control uses; the PM Reference names the indices but not which part of which control draws in them.

