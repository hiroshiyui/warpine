# ADR-0215: An input method framework

- **Status:** Proposed
- **Date:** 2026-12-21
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0197 (inline preedit; the input type follows the focused control), ADR-0171 (the host's session bus through Warpine's own client)
- **Sources:** SDL3's text input; Apple's [InputMethodKit](https://developer.apple.com/documentation/inputmethodkit), Microsoft's [Text Services Framework](https://learn.microsoft.com/en-us/windows/win32/tsf/text-services-framework) and Android's [`InputMethodService`](https://developer.android.com/reference/android/inputmethodservice/InputMethodService) / [`InputConnection`](https://developer.android.com/reference/android/view/inputmethod/InputConnection) as designs to learn from (their structure only, no code or interface copied); own design otherwise.

## Context

The host's input method (fcitx5, IBus) already reaches PM and VIO programs through SDL3. The committed text becomes `WM_CHAR` in the program's codepage. The composition is drawn at the caret (ADR-0197), and a password field tells the input method so. What is missing (`doc/TODOs.md`, *Input methods*):

- **A program cannot ask or choose.** It cannot ask whether the input method is on or what mode it is in (for example kana or alphanumeric), and it cannot switch it. OS/2's DBCS editions offered programs such calls, but no public documentation of them is in `doc/sources.md`.
- **Per-control switching:** the input method should be on in text controls and off where a program reads raw keys.
- **Engines as OS/2 programs:** an optional later step.

Three platforms solve the same problem, and they share one shape:

| | macOS InputMethodKit | Windows TSF | Android |
|---|---|---|---|
| The engine | a separate process (`IMKServer`, an `IMKInputController` per client) | a text service (TIP) loaded into the program | a separate app's `InputMethodService` |
| What the editor gives it | the `IMKTextInput` client: insert text, set marked text, ranges | a text store (`ITextStoreACP`): the document's text, selection and layout | an `InputConnection`: composing text, commit, text around the cursor |
| What the field says it takes | the client's attributes | the context's input scope | `EditorInfo`'s `inputType` and `imeOptions` |
| Who routes focus | the system's text input manager | the thread manager (`ITfThreadMgr`) and document manager | `InputMethodManager` |

- **What they share:** the engine is kept apart from the program. The editor offers a narrow text context instead of raw keys, and each field states what it takes.
- **What sets TSF apart:** it lets a program that knows nothing of it work through a default context, and lets one that does take part fully.

## Decision

Warpine takes the shared shape. **Warpine itself is the manager**, between the program's windows and an engine. In stages:

1. **The engine stays the host's.** fcitx5 or IBus, through SDL3, as now; nothing changes for programs that know nothing of the framework (TSF's default context). SDL3 does not expose an input method's mode. Reading and switching it goes through the host's session bus with Warpine's own client (ADR-0171), where the input method offers it; without that, the calls answer `ERROR_NOT_SUPPORTED`.

2. **Each window states what it takes** (Android's `inputType`, TSF's input scope). This generalises ADR-0197's `TextKind`:
   - a built-in control's type follows from its style (an entry field's text, `ES_UNREADABLE`'s password, a numeric spin button's digits);
   - a program's own window says so with a Warpine call;
   - the input method is on for text, off (raw keys) for a window that says none or is no text control. This closes *Per-control switching*.

3. **A program's calls, in `WARPINE.DLL`** (Warpine's own, ordinals assigned when built):
   - query whether the input method is open, and its mode;
   - open, close or switch it for one of the program's windows;
   - set a window's input type;
   - a message posted to the focus window when the open state or the mode changes.

   If public documentation of the DBCS editions' calls is found first, those calls are implemented from it instead, and the Warpine ones are left out or kept as a thin layer over them.

4. **Built-in controls offer a text context** (Android's `InputConnection`, TSF's text store, at their smallest): the text around the caret and the selection, so that an engine can convert what was already typed. A program's own window offers one by answering a message; one that does not answer gets the commit-only behaviour of today.

5. **Engines as OS/2 programs** (optional, last; InputMethodKit's and Android's separate engine process):
   - a guest program registers on the message bus (ADR-0166) as an engine;
   - Warpine forwards it the focused window's keys and text context, and draws the composition and commits it as for the host's engine.

   This needs its own addendum before it is built: which keys it may see, which programs, and how it is confined.

## Consequences

- **What stays the same:** programs that know nothing of the framework keep working unchanged. Ones written for a DBCS edition can be served once their calls are known.
- **The host-bus dependency:** the mode calls work only where the host's input method exposes its mode on the session bus. SDL3 alone cannot switch it.
- **Privacy:** an engine sees what is typed, so stage 5 must not reach password fields or other programs' windows. A guest engine never sees keys from a window whose type is password.
- **Warpine's own (unverified):** the calls, the message and the input types; the text context's message; the rule that the input method is off for windows that state no type (`doc/unverified.md`).
- **Tests, per stage:**
  - unit tests of the type each control states;
  - a GUI script's dump records the type and open state, as ADR-0197's `.input` file does;
  - a sample that queries and switches the mode, which skips where the host offers no input method on the bus;
  - for stage 5, a test engine that converts a fixed string.
