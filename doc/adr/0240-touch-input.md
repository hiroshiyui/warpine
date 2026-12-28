# ADR-0240: Touch input

## Status

Accepted (2026-12-27).

## Context

Warpine is meant to be usable some day on devices without a mouse, and the on-screen keyboard (ADR-0215 stage 7) needs touch.
Until now SDL turned one finger into a left button:
a tap clicked, but no menu of the right button could be opened, nothing dragged OS/2's way (with button 2), nothing scrolled but by its 16-pel scroll bar, and a second finger did nothing.

PM knows one pointer with buttons. OS/2 Warp 4 documents no touch messages, and its programs expect none. Pen for OS/2 had an API of its own; it is not public enough to follow, and it is about pens.

## Decision

1. **A program sees the mouse it knows.** Fingers become pointer moves, presses of button 1 and 2, and scroll messages. No program needs a change. A touch API for programs (several fingers, pressure) is left for when one needs it.
2. **One recogniser, in the desktop** (`src/gui/touch.rs`), before input is handed to a program: in the desktop server, and in a program that draws its desktop itself. SDL's own translation is switched off.

   | Fingers do | The program gets |
   |---|---|
   | tap | a click of button 1 |
   | tap twice near the same place | a double click: the second is put where the first was |
   | one finger moves | a drag with button 1, or scrolling (3) |
   | hold still for half a second, then lift | a click of button 2: the context menu |
   | hold, then move | a drag with button 2, OS/2's drag and drop |
   | two fingers move | scrolling of what lies under them, in both directions |

   A pen is no finger: it stays the mouse SDL makes of it.
   When the host takes the fingers away for a gesture of its own, a drag ends as by Esc, without a drop, also one the program has yet to begin; a button that was pressed is released, and opens or chooses nothing in a menu.
   It has taken them, too, when Warpine's window loses the keyboard.

   Up to 10 pels of movement count as still. Nothing is sent before it is clear which of these it is, so a scroll never presses a button first.
3. **One finger scrolls what can scroll.** Only the program's side knows its windows, so it decides (`sdl_renderer/touch_press.rs`):
   a press by a finger is marked in the desktop protocol and held back there until the finger moves or lifts.
   When the window under it has a scroll bar for that direction with something to scroll (its frame's, its own as a text or container, or one along its edge:
   a scroll bar elsewhere in a window chooses a value), or is a list longer than its box, the movement becomes `WM_VSCROLL` / `WM_HSCROLL`, a line for each 16 pels, as the wheel sends them.
   Both name the scroll bar in mp1 now (it was 0), so that a program with several, and a container split in two, scrolls the right one.
   Everywhere else, and on scroll bars, title bars and sliders, it is a drag. So a finger moving up in a text scrolls it, and one moving along a line selects.
4. **Larger targets, without another look.**
   In a dialog a tap beside a control goes to the nearest one within 12 pels, unless it hit another, a disabled one too, or the dialog's title bar, menu or border.
   A sizing border can be pulled from 12 pels inside it, when the finger moves across that border. Pictures and layouts stay as they are:
   who needs larger ones has the display's scale (ADR-0159).
5. **The pointer is hidden while fingers are used**, and shown again when a mouse moves.
6. **Swapped buttons (`SV_SWAPBUTTON`) do not apply to fingers:** a tap is always a choice.
7. **Scripts have fingers too** (`tap`, `dbltap`, `hold`, `holdtaken`, `swipe`, `swipe2`, `holdswipe`), through the same recogniser, so that tests need no touch screen.

The times and distances are constants, not settings, until somebody needs others. Of the twelve factors this follows *dev/prod parity*: scripted and real fingers take one path.

## Consequences

- The desktop protocol's version goes up: `Input::Motion`, `Input::Button` and `Input::Wheel` say whether a finger made them, so that a mouse used at the same time is not taken for it.
- A press by a finger reaches the program when it lifts or moves, not when it lands. Buttons therefore look pressed only for a moment.
- Text in a window that scrolls can be selected along its lines, or with the keyboard, not straight up and down.
- List boxes answer `WM_VSCROLL`, which they ignored: the mouse wheel scrolls them now as well.
- Left out: scrolling that runs on after a flick, zooming with two fingers, frames resized from outside their border, and touch in text windows beyond a mouse's.
- Unverified: all of it is Warpine's own. It is tested by script; a real touch screen has yet to be tried.
