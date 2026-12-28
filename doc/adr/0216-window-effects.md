# ADR-0216: Window effects

- **Status:** Accepted (2026-12-23); built in four stages, the last 2026-12-24 (addenda)
- **Date:** 2026-12-21
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0157 (one look, no themes): the one look gains motion; still one look, with an off switch
- **Extends:** ADR-0195 (shadows drawn alike by every compositor path), ADR-0052 / ADR-0161 (the desktop server's protocol and its texture path), ADR-0171 (the host's session bus)
- **Sources:** own design (unverified): no public OS/2 source describes such effects, and the look follows today's desktops. The maintainer's choices of 2026-12-19 (`doc/TODOs.md`, *Window effects*).

## Context

On 2026-12-19 the maintainer asked for windows that open, close, minimize and maximize with motion, and chose:

- **Opening and closing:** frames, dialogs and message boxes zoom and fade in, in about 180 ms, eased out. They zoom and fade out in about 150 ms.
- **Minimizing:** the window shrinks and fades into its Task Bar button (its minimized icon without a Task Bar), and grows back out from there.
- **Maximizing and restoring:** the window's rectangle morphs between the two sizes.
- **Menus:** pull-down and pop-up menus only fade in, quickly. The desktop and the Task Bar never animate.
- **Off:** through the host settings and `WARPINE_ANIMATIONS=off`, and by itself under a host reduced-motion preference. Tests and golden pictures run with effects off, and a few tests drive them step by step.

As with the shadows, four compositor paths must agree: the in-process software and layered compositors, and the desktop server's CPU and GPU paths. Two things are new:
- A closing window has to be drawn after the program has destroyed it.
- The server has to know which operation an item is in.

## Decision

1. **One module decides every effect** (`src/gui/effects.rs`, under `#![forbid(unsafe_code)]` as all of `src/gui`).
   An effect is a kind (open, close, minimize, restore, maximize, unmaximize, menu fade), a start time and a duration. At a time *t* it gives:
   - the rectangle the picture is drawn into;
   - its opacity, 0 to 255.

   - **Easing:** ease-out cubic. Open and close scale from 90 % about the window's centre while fading.
   - **Durations:** open 180 ms, close 150 ms, minimize and restore 200 ms, the maximize morph 180 ms, a menu's fade 90 ms.

   It is a pure function of the clock it is given, so tests step it.

2. **Only the compositor moves.** The program sees nothing:
   - `WinQueryWindowPos`, hit tests and messages give the final state at once;
   - an opening window takes input at its final rectangle from the start;
   - a closing one takes none.

   No OS/2 call changes. The shadow (ADR-0195) follows the drawn rectangle and opacity.

3. **A closing window's last picture is kept.**
   - **In process:** the compositor keeps the destroyed frame's surface until its effect ends.
   - **In the desktop server:** a "fade out" message keeps the item, which no longer routes input, until the effect ends.

   Destroying a window never waits for its effect.

4. **Every path draws the same frame of an effect.**
   - **The CPU paths** scale the picture with one filter (bilinear, at each host pixel's centre) and blend its opacity, so the two agree pel for pel.
   - **The texture paths** use the GPU's linear filter. GPUs do not promise identical results, so a test checks them against a CPU frame of the same effect, within one level per channel.

   The first and the last frame of every effect are exact on all paths (the last is the window as drawn without effects).

5. **Where a minimized window goes.** The Task Bar is a guest program (the Shell's), so Warpine cannot know its buttons:
   - a new call, `WrpSetTaskbarButtonRect(hwndFrame, PRECTL)` (Warpine's own, in `WARPINE.DLL`), lets the program set with `WrpSetTaskbarWindow` say where each frame's button is;
   - without one, the effect goes to the middle of the Task Bar's window;
   - without a Task Bar, to the frame's minimized icon.

6. **The desktop protocol** gains a version:
   - an item's effect: its kind, start, and the rectangle it comes from or goes to;
   - the fade-out message of 3.

   The server runs the effect on its own clock from the message's arrival. The client sends no frames for it.

7. **Off switches,** in this order:
   1. `WARPINE_ANIMATIONS=off|on`;
   2. the host setting `animations` in `settings.toml`, written only by `warpine --settings` as every host setting is;
   3. the host's reduced-motion preference, read through Warpine's own session-bus client (ADR-0171):
      the Settings portal's appearance keys, or GNOME's `enable-animations` where the portal has none.
      The exact keys are checked against their published documentation before this step is built.

   Effects are on when none of these says otherwise. Tests and golden pictures set them off. A GUI script command steps the effect clock, so a test can dump a chosen frame.

8. **Built in stages, each its own round with a stop:**
   1. `effects.rs`, the switches, open and close in the in-process software compositor;
   2. the layered compositor and both server paths, the protocol;
   3. minimize, restore and the maximize morph, with `WrpSetTaskbarButtonRect` and the Shell's Task Bar calling it;
   4. menu fades and the reduced-motion preference.

## Consequences

- **What programs see:** opening, closing, minimizing and maximizing look like a current desktop, and no program sees a difference in what its calls return.
- **Cost:** the compositor draws extra frames during an effect, and the server keeps a closed window's picture for up to 150 ms.
- **Tests:**
  - `effects.rs`'s unit tests (the rectangle and opacity at chosen times, the ends exact);
  - each path's frame at a stepped time against the CPU frame;
  - a GUI script that dumps an opening window's middle frame (a golden picture, looked at);
  - the off switches' order;
  - the protocol round trips;
  - a closed window's picture released when its effect ends.

  The existing golden pictures stay unchanged, since tests run with effects off.
- **Warpine's own (unverified):**
  every duration, the easing and the 90 % scale; the bilinear filter and the one-level tolerance; the fade-out keeping of a destroyed window; `WrpSetTaskbarButtonRect`; the switches' order (`doc/unverified.md`).

## Addendum 2026-12-23: stage 1, opening and closing in the in-process software compositor (round fifty-three b)

**Built:**
`src/gui/effects.rs` (a window's pose at a time, the clock, the filter), `src/gui/sdl_renderer/window_effects.rs` (which windows of a composite are in an effect), the drawing in the software compositor at every scale, and the off switch.

**No other path has effects yet.** On a real display PM programs share the desktop server's desktop, so users see none before stage 2; the layered compositor draws windows as before.

**What building it changed or settled:**

- **Decision 1:** the module has the kinds that are drawn, open and close; the others come with their stages. The drawn rectangle is in whole pels, the same number off opposite edges, so the centre stands still and the shadow fits it.
- **Decision 3:** the picture of a closed window is made at the first composite without it, and its surface is let go then, not kept until the effect ends. A hidden window fades out as a destroyed one does, and in again when it is shown.
- A closed window's picture lies right above the nearest frame that was beneath it, wherever that frame goes. At most 16 are kept; any more just go.
  The windows opening have at most six desktops' area together, and so have those closing: their pictures are held at once.
- An effect cut short goes on from where it is: a window closed while it opens, or shown again while it closes, does not jump.
- **Shown at once, without an effect:** the desktop, the Task Bar, a minimized frame, a frame with an open menu, one whose client area is not all painted, one wider or higher than two desktops, and one that lies off the desktop.
- **Decision 7:** the setting is a row of ADR-0225's table: `desktop.animations`, `--animations`, `WARPINE_ANIMATIONS`.
  As the third of [the twelve factors](https://12factor.net/config) asks, the code reads the variable alone, which the option and the file fill.
  It is one of the session's settings, since the desktop server will hold it from stage 2 on.
- **The script's clock:** in a GUI script with an `effects MS` line the effects' clock stands still from the start but for those lines. The desktop server takes the line and does nothing with it yet.

**What the review found:**
an effect off the desktop kept the GUI loop busy until it ended; a dialog closed just before its owner was covered by the owner's picture; at a fractional scale a closing window's first picture was not exact, as it was painted on a grid of its own.

**Still open:** stages 2 to 4. A window restored from minimized is not animated, nor is one that changes its size.

**Warpine's own (unverified):** the bounds above (16 pictures, two desktops' sides, six desktops' area), and where a closed window's picture lies.

Tests:
`gui::effects`, `window_effects`, `a_whole_window_from_its_picture_is_the_window`, `settings::start::the_effects_are_switched_by_the_variable_then_the_file` (unit); `gui_an_opening_window_zooms_and_fades_in`, `gui_a_closed_dialog_fades_out` (a middle frame of each as a golden picture; the ends pel for pel a run without effects, the closing at scale 2 too).

## Addendum 2026-12-23: stage 2, the layered compositor and the desktop server (round fifty-three c)

**Built:** opening and closing on every compositor path, so users see them on a real display. Desktop protocol 36.

- **One set of rules.** `src/gui/window_effects.rs` decides which windows open, close and are shown at once, for the in-process renderer (`sdl_renderer/frame_effects.rs`) and the desktop server (`desktop_server/effects.rs`) alike.
- **The server's clock is its own.** A program sends no frames for an effect, and does not know when one runs.
- **`WARPINE_ANIMATIONS` is read by the process that draws the desktop:** the server for a shared one. What a program started later is given changes nothing, as with the session's other settings.

**What building it changed:**

- **Decisions 3 and 6, no fade-out message.** An item says only that its frame may be animated (`Item::effect`, `EFFECT_ZOOM`).
  The server sees for itself that a frame is new, or that no update has it any more, from one composite to the next.
  So the windows of a program that ends or is killed, which can send nothing, fade out too.
  The rectangle an item comes from or goes to joins the protocol with stage 3, which needs it.
- **A closed frame's picture in the server** is the pixmap it showed last.
  The server's mapping of it stays until the effect ends, although the program dropped it.
  A program drops a pixmap, a closed frame's or a replaced one, after the update without it, not before.
- **A window back on a new server** (ADR-0224) does not open a second time.
- **Decision 4's tolerance.** One level per channel does not hold everywhere on SDL's software renderer, which the tests run on:
  its linear filter has coarse weights. About one value in a thousand is two or three levels off.
  The tests allow three levels, and more than one for at most one value in two hundred. The place and size are the same.
  The desktop server's CPU path is pel for pel the in-process one, at whole scales, which the tests compare.
- **The last frame** is the window without effects on all paths. The first frame of a closing on the texture paths is so at a whole scale; at a fractional one it may be a rounding of the grid off.

**What the review found:**

- A program's pop-up menu that named one of its own frames was drawn in that frame's effect.
  Its size was not checked, so a hostile program could have the server ask for more memory than there is, and end.
  A pop-up menu is no frame's now, and a picture is never larger than its pixmap.
- A resized window's old pixmap was dropped before the update with the new one. The server, drawing every frame period during an effect, could show the desktop without the window for a frame.
- The server held the pixmaps of frames off the desktop, which no effect needs, after their program's end.
- Not taken: a program that starts in the slot of one just ended, with the same window handle, takes over that window's closing effect. Only the look of 150 ms is wrong.

**Still open:** stages 3 and 4. No test has compared an actual graphics card's frames with the CPU's.

**Warpine's own (unverified):** the tolerance above; a killed program's windows fading out as closed ones do.

Tests:
`desktop_server::effects` and `an_item_in_an_effect_covers_nothing` (unit); `gui_layered_compositor_draws_the_effects`, `gui_the_desktop_server_draws_the_effects`, `gui_server_textures_draw_the_effects` (each at scales 1 and 2 against the in-process software compositor), `gui_a_killed_program_s_window_fades_out`, `gui_a_window_back_on_a_new_desktop_server_does_not_open_again`.

## Addendum 2026-12-23: stage 3, minimize, restore and maximize (round fifty-three d)

**Built:** a window minimized shrinks and fades into its Task Bar button and grows out of it again; a window maximized or restored goes from its old rectangle to its new one; on every compositor path. Desktop protocol 37.

**What building it changed or settled:**

- **One mechanism.** A pose is a place relative to the window's own rectangle, with an opacity. Opening, closing, minimizing, restoring and the morph are each two poses and a duration, so any of them cut short goes on from where it is.
- **States, not messages** (decision 6). An item says what its frame is: an icon (`EFFECT_ICON`), maximized (`EFFECT_MAXIMIZED`) or neither (`EFFECT_ZOOM`).
  The server sees a change from one composite to the next, as it sees a frame come and go. No rectangle to come from or go to is sent with an item.
- **Only a change of state is animated.** A program that moves or sizes its window does so at once.
  In the middle of an effect, a moved window takes its picture along, and one of another size goes on from where its picture is, in the time that was left.
- **The minimized window's picture** is its last one, kept apart:
  in-process the surface is resized in place for the icon, so a copy is taken before the first change since the last composite. The icon itself is shown at once.
  The picture keeps the window's place in the stack, so the icon normally lies above it.
- **Where it goes** (decision 5): its button, as far as the Task Bar shows it; without one the middle of the bar, a square of the bar's thickness, not the whole bar; without a Task Bar its icon.
- **`WrpSetTaskbarButtonRect(hwndFrame, prcl)`** (WARPINE.52) takes the rectangle in the coordinates of the Task Bar's frame; NULL forgets it.
  Only the installed Shell with a Task Bar may call it, for at most 128 frames. The frames are other programs', so a handle is compared and never followed.
  The rectangles travel in each update, so a new desktop server (ADR-0224) has them without a word more.
  They count only from the client whose Task Bar is the session's.
- **A program not on the switch list** has no button: its windows go to the middle of the bar.
- **Decision 4's tolerance** is five levels on the texture paths, not three, for a few values at the sharp edges of a stretched picture. Not compared at scale 2:
  the maximized window, which a debug build's CPU path draws too slowly for a script's fixed times.

**Still open:** stage 4 (menu fades, the reduced-motion preference). No test has compared an actual graphics card's frames with the CPU's.

**Warpine's own (unverified):** the square in the middle of the bar; the bounds of `WrpSetTaskbarButtonRect`; that only a change of state is animated.

**What the review found:**

- A place was kept as a fraction of the window without a bound.
  A hostile program's frame, a pel wide and then large in one effect, gave a rectangle past every coordinate, and the shared desktop server ended on the overflow.
  Edges are bounded now, and an effect is carried over to a new size.
- A window minimized, restored and minimized again before a composite, or maximized just before it was minimized, left a blank picture.
- The fuzz target `desktop_model` did not build any more.

Tests:
`gui::effects`, `window_effects`, `frame_effects`, `desktop_server::effects`, `the_picture_kept_of_a_minimized_window_is_the_last_one_shown`, `only_the_shell_places_task_bar_buttons`, `the_work_area_leaves_the_taskbar_strip_free` (unit);
`gui_a_window_grows_shrinks_and_comes_back` (golden pictures), the three comparisons of the paths, `gui_a_minimized_window_goes_to_its_task_bar_button` (with the Shell).

## Addendum 2026-12-24: stage 4, menus and the host's preference (round fifty-three e)

**Built:** pull-downs, cascades and pop-up menus fade in over 90 ms on every compositor path; the host's reduced-motion preference is the third switch of decision 7. All four stages are done.

**What building it settled:**

- **Each level of a menu fades on its own,** as it opens.
  One that takes the place of an open one between two composites (the next pull-down of the menu bar, a neighbour's cascade) is there at once, and moving the highlight, which makes a new picture, starts nothing again.
- **The shadow is still one group's.** While a level fades, the shadow goes over from that of the levels at rest to that of them all, so nothing jumps as it opens or comes to rest.
- **No new message.** The server knows a frame's menus and the pop-up menu by the shadow their items cast (`SHADOW_MENU`, `SHADOW_PARTS`). Desktop protocol 37 stays.
- **The host is asked on a thread,** and nothing moves until it has answered: someone who asked for less motion sees none, and nothing waits for the host.
  What is on the desktop by then does not open again. Without a bus, a portal or an answer the effects are on.
- **The keys** (checked 2026-12-24):
  the [Settings portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html)'s `org.freedesktop.appearance` / `reduced-motion`, a `u`:
  1 is reduced motion, every other value no preference.
  A portal without it is asked for `org.gnome.desktop.interface` / `enable-animations`, a boolean, which the GTK backend serves.
  `ReadOne` came with the interface's version 2; `Read` serves an older portal.
- **Twelve factors:** [config](https://12factor.net/config) as before, the code reads one variable, and the host only answers where it is not set.
  The host's portal is a [backing service](https://12factor.net/backing-services) whose absence is no error.

**Still open:** a preference changed while a desktop runs counts from the next one (the portal's `SettingChanged` is not heard). No test has compared an actual graphics card's frames with the CPU's.

**Warpine's own (unverified):** which menus fade; the way the shadow goes over; no motion until the host has answered.

**What the review found:**

- What fades hides nothing behind it, so a hostile program's thousands of screen-sized "menus" would all have been drawn for one picture, and held up the shared desktop.
  A menu of more than four levels does not fade now, nor do menus past the area that bounds the windows' effects (six desktops).
- The first window shown after a late answer of the host was taken for one already there, and a menu open by then faded in a second time.

Tests:
`gui::menu_fade`, `gui::motion`, `a_menu_fading_in_covers_nothing`, `menus_fade_in_level_by_level`, `the_reduced_motion_preference_is_read_from_the_portal` (unit); `gui_menus_fade_in` (golden pictures), the three comparisons of the paths with two sessions of menus, `gui_the_hosts_reduced_motion_preference_is_followed` and `gui_a_late_answer_of_the_host_starts_the_effects` (a fake bus).
