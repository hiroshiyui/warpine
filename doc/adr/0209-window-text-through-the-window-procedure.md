# ADR-0209: A window's text goes through its window procedure

- **Status:** Accepted
- **Date:** 2026-12-18
- **Relates to:** ADR-0054 (messages sent to other programs' windows; its `WinSetWindowText` bullet is amended here), ADR-0142 (frame controls as windows), ADR-0188 (PM for WE), round nine P3 (messages to subclassed controls)

## Context

The *PM Reference* says that `WinSetWindowText` "sends a WM_SETWINDOWPARAMS message to the window identified by hwnd", and `WinQueryWindowText` / `WinQueryWindowTextLength` ask with `WM_QUERYWINDOWPARAMS` (`WPM_TEXT`, `WPM_CCHTEXT`).
A window's procedure gets a `WNDPARAMS` (`fsStatus`, `cchText`, `pszText`, `cbPresParams`, `pPresParams`, `cbCtlData`, `pCtlData`).

Until now Warpine set and read `OS2Window.text` directly, for every window, and sent neither message. ADR-0054 recorded that choice for windows within one program. Its effects:

- A subclass of a control or a frame never saw its text change, and could not answer for it.
- A control of a program's own class that keeps its text itself could not be set or read through these calls.
- A window of a program's class kept a text that OS/2 would not keep for it.
- Neither message existed in the SDK (`os2/pm.h` had no `WM_SETWINDOWPARAMS`, `WPM_*` or `WNDPARAMS`).

So the TODO "direct messages to subclassed controls" stayed blocked for an entry field's text.

The *PM Reference* also gives each message's default processing:

- The default window procedure "takes no action on" `WM_SETWINDOWPARAMS`, "other than to set rc to FALSE".
- For `WM_QUERYWINDOWPARAMS` it "sets the cchText, cbPresParams, and cbCtlData parameters … to 0, and sets rc to FALSE".
- The built-in classes have pages of their own for both ("in Button Controls", "in Entry Fields", "in Frame Controls", "in List Boxes", …).
- For the query, "the flags in fsStatus are cleared as each item is processed. If the call is successful, fsStatus is 0".

## Decision

1. **Through the procedure.**
   `WinSetWindowText`, `WinQueryWindowText`, `WinQueryWindowTextLength` and their dialog-item forms send the message when the window has a procedure of the program's and is a window of the calling thread (`Loader::params_proc`).
   Such a procedure is a program's class procedure, or the one a built-in control or frame was subclassed with (`WindowManager::own_proc`).
   - The message goes as a call chain (`ChainThen::WindowParams`).
   - Its `WNDPARAMS` is a block of Warpine's (`alloc_kept`), freed at the chain's end or with a thread that leaves it.
   - `WinSetWindowText`'s text is copied behind the block in the window's code page. Its result is the procedure's BOOL.
   - `WinQueryWindowText` passes the program's own buffer as `pszText`, after writing a NUL to it first. Its result is the length of the string found there, ended within `cchBufferMax`.
   - `WinQueryWindowTextLength`'s result is the `cchText` the procedure gives back.
2. **The built-in classes' answer** (`Loader::window_params_default`).
   This covers the frame control, `WinDefDlgProc` (a dialog is a frame) and every built-in control, reached when a subclass passes the message on or when a program sends it itself.
   - `WPM_TEXT` set: the text, at most `cchText` bytes. It goes where `WinSetWindowText` put it before: a frame's in its title bar, a combination box's or spin button's in its field. TRUE.
   - Set with `WPM_CTLDATA`: FALSE. Control data is not taken.
   - The query: `WPM_TEXT` copies the text cut to `cchText` and sets `cchText` to the bytes copied. `WPM_CCHTEXT` gives its length.
     `WPM_CBPRESPARAMS` / `WPM_CBCTLDATA` give 0, as no presentation parameters or control data are given this way.
     Each flag is cleared as it is answered, and the result is TRUE when none is left.
3. **`WinDefWindowProc` for a window of a program's class** (`Loader::window_params_plain_default`): the *PM Reference*'s default.
   The set is FALSE and keeps nothing. The query sets the three sizes to 0 and is FALSE. Such a window has no text unless its procedure keeps one.
   A frame reaching `WinDefWindowProc` (it is a standard frame's procedure too) answers as the frame class.
4. **Left as before, set and read directly:**
   - a built-in window that is not subclassed (the same result, without a call);
   - another thread's window (its procedure runs on its own thread; a send across threads is not made for these calls);
   - another program's window (ADR-0054's `SetText`);
   - a WE program's windows, whose procedures would read a `WNDPARAMS` with 8-byte pointers (ADR-0188 left `WNDPARAMS` NULL-only). In a WE program, both messages' default processing answers FALSE.
5. **The SDK** gains `WM_SETWINDOWPARAMS` (0x000A), `WM_QUERYWINDOWPARAMS` (0x000B), `WPM_*` and `WNDPARAMS` in `os2/pm.h`, its layout checked against Open Watcom's (`tests/sdk_layout`), and in `warpine-os2-sys`.

TODO(unverified), Warpine's own choices:
- the result of `WinQueryWindowText` through a procedure: the string's length in the buffer;
- the procedures that are not called (point 4);
- control data refused when set;
- a WE program's FALSE.

## Consequences

- A subclass sees and can refuse or answer a window's text, as on OS/2. A program's own control can keep its text and give it to `WinQueryWindowText`.
- **A behaviour change:**
  `WinSetWindowText` on a window of a program's class whose procedure passes the message to `WinDefWindowProc` is FALSE and keeps nothing, and `WinQueryWindowText` on it gives an empty string.
  This is OS/2's documented behaviour. Before, Warpine kept the text.
- Warpine's own changes of a control's text (a spin button's value, a combination box's selection shown in its field) still set it directly.
  They are left in `doc/TODOs.md`: sending them through a subclass means a chain from inside the control's own handling.
- Tests:
  - `pm_window.rs`'s unit tests: `a_windows_text_goes_through_its_procedure`, `window_parameters_default_to_the_windows_text`, `a_program_windows_default_keeps_no_text`.
  - `pm_subclass_test`: an entry field's subclass seeing all three calls; a label's subclass answering and refusing; a built-in label answering the message itself; a program-class window keeping no text. 68 checks.

Sources:
the *PM Reference*'s [`WinSetWindowText` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/3197_L2H_WinSetWindowTextRema.html),
[`WM_SETWINDOWPARAMS`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4870_L3H_WM_SETWINDOWPARAMSPa.html) and [its default processing](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4873_L3H_WM_SETWINDOWPARAMSDe.html),
[`WM_QUERYWINDOWPARAMS`' `pwndparams`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4757_L3H_WM_QUERYWINDOWPARAMS.html) and [its default processing](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4763_L3H_WM_QUERYWINDOWPARAMS.html);
the values and `WNDPARAMS`' layout from Open Watcom's `<pmwin.h>`.

## Addendum (2026-12-19): fields and other threads (round thirteen P2)

- **Warpine's own field changes through the subclass.**
  A spin button's value and a combination box's selection shown in its field are sent to the field as `WM_SETWINDOWPARAMS` when the program subclassed the field.
  While a built-in control handles a message (`dispatch_builtin_control`, wrapped by `with_field_texts`), the change is recorded (`show_field_text`, one a message:
  an earlier one is set directly); when the outermost handling returns a value, the change goes as a call chain through the subclass (`set_field_through_proc`, `ParamsAsk::Field`), whose end, when the subclass took the change, places the caret, repaints the field and posts the owner `SPBN_CHANGE` / `CBN_EFCHANGE`, and returns the handling's value (a refusal changes nothing more).
  A change made outside an API call of the program (a modal dialog's loop, a timer's spin), in a chain's built-in step, or by Warpine's own code that drops the result (`dispatch_builtin_at_once`, the standard dialogs) is still set directly.
- **Another thread's window.**
  The window-parameter messages reach a window of another thread of the program as a send across threads (`inter_thread_send`, `WinInSendMsg` TRUE in its procedure), which Warpine runs on the calling thread as every in-process send; they were set and read directly.
  Another program's window is still set and read directly. These sends run no `HK_SENDMSG` hooks, as the same thread's did not.
- Tests:
  `pm_spin.rs`'s `a_subclassed_field_gets_the_value_through_its_subclass`, `pm_combo.rs`'s `a_subclassed_field_gets_the_selection_through_its_subclass` (a refusal too), `pm_window.rs`'s `a_windows_text_goes_through_its_procedure` (across threads); `pm_subclass_test`'s spin button, combination box (a refusing subclass) and second thread, 81 checks.

