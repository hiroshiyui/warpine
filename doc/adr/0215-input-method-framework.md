# ADR-0215: An input method framework and service of Warpine's own

- **Status:** Accepted (2026-12-22; rewritten the same day at the maintainer's direction; the draft of 2026-12-21 kept the host's input method as the engine and guest engines as an optional last step)
- **Date:** 2026-12-22
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0197 (inline preedit, the input type of the focused control), ADR-0186 (session services), ADR-0165 / 0211 (packages and their permissions), ADR-0139 (keyboard layouts)
- **Sources:**
  Apple's [InputMethodKit](https://developer.apple.com/documentation/inputmethodkit),
  Microsoft's [Text Services Framework](https://learn.microsoft.com/en-us/windows/win32/tsf/text-services-framework) and Android's [`InputMethodService`](https://developer.android.com/reference/android/inputmethodservice/InputMethodService) / [`InputConnection`](https://developer.android.com/reference/android/view/inputmethod/InputConnection) as designs to learn from (their structure only,
  no code or interface copied);
  own design otherwise.

## Context

Warpine is to become a practical platform of its own, one day on mobile devices too. There may be no fcitx5 or IBus there, and no desktop around Warpine at all:
a login session (ADR-0206) already runs without one. Text input is part of such a platform, not a service borrowed from whatever it runs on.

Today it is borrowed. The host's input method reaches programs through SDL3: committed text becomes `WM_CHAR` in the program's codepage, and Warpine draws the composition at the caret (ADR-0197). So:
- which languages can be typed depends on the host;
- the candidate window is the host's, with its own look and place;
- no program can ask for the input method's state or switch it;
- a device without a keyboard has no way to type.

What exists and stays useful:
the composition drawn at the caret for PM and VIO windows, the caret's area, each focused control's type (text or password), the session services, the packages with their grants, and the guest itself as a sandbox.

The other platforms share one shape, which this record takes:
the engine is a separate program; a manager owned by the system stands between it and the applications; an editor offers a narrow text context instead of raw keys; each field states what it takes.

## Decision

**Warpine has a complete input method framework: a session service, an engine interface, engines, the windows they need, and calls for programs. Nothing in it needs an input method on the host.**

### 1. The input service

A session process of Warpine's own (`warpine --input-service`), started with the session, with its own seccomp role and Landlock policy. It holds:
- which engines are installed, which are enabled, and the one in use for each program;
- the composition in progress, the candidates, and the engine's mode;
- the user's choices (in the host settings, ADR-0204, changed from System Setup).

The desktop server, which knows the focus, gives it the key events of a focused window that takes text, and gets back what to do:
pass the key on, show a composition, commit a text. An in-process desktop (`WARPINE_DESKTOP=local`) talks to it the same way.

- **Keys keep their order.** Keys typed while the service is asked wait behind the one asked about.
- **It cannot take the keyboard away.** An engine that does not answer in time is passed over and restarted, and the keys go to the program as typed. The same holds when the service itself ends.

### 2. Engines are guest programs

An engine is a WE program in a process of its own, installed as a `.WAP` package whose manifest declares it (the languages, the modes, its icon).
It talks to the service over a channel of its own, not over the message bus, where other programs could take part.

| It is given | It answers |
|---|---|
| a key with its modifiers, or a touch panel's action | taken, or not |
| the field's type, and the text around the caret when the field offers it | a composition: text, segments, cursor |
| focus gained and lost, a candidate chosen | candidates, a commit, a mode |

An engine is what sees everything typed, so its sandbox is the strictest a package has:
- no network, no files but its own dictionaries and its user's dictionary, no windows of its own;
- never a key from a password field, nor one typed while no text field has the focus;
- only an engine the user has enabled is started, and never by another program;
- the engine cannot learn which program the text is for, unless a later addendum finds a need.

An engine written for this interface runs wherever Warpine does. The SDK gets it for C and Rust (`warpine-os2`), Rust first.

### 3. Warpine draws what the user sees

The composition (as now), the candidate list, the mode indicator in the Task Bar and the on-screen keyboard are drawn by the desktop, from what the engine describes.
So they look alike for every engine, follow the display's scale and the contrast rules (ADR-0208), are placed on the right monitor, and can be used by keyboard, pointer and touch.
An engine cannot draw over other programs.

### 4. An on-screen keyboard is part of it

For a device without a keyboard, a panel at the desktop's edge:
- its layouts come from the engine, or from Warpine's keyboard tables (ADR-0139) where no engine is in use;
- it opens when a text field gets the focus by touch, and its shape follows the field's type (digits, an address);
- the field with the focus stays visible (first decided as a smaller usable area of the desktop; now the desktop moves up, addendum 2026-12-27).

Touch input itself (fingers as pointers, gestures, larger targets) is a separate decision (ADR-0240).

### 5. Each window states what it takes

`TextKind` (ADR-0197) grows into an input type: text, multi-line text, digits, an address, a password, or none.
- A built-in control's follows from its class and style; a program's own window says so with a call.
- The input method is on for text and off for a window that states none, which reads raw keys.
  An older program that draws its own text states nothing, but it shows a text cursor (`WinCreateCursor`): such a window counts as text while it has one.
  The user can always switch the input method on or off by hand.

### 6. What a program sees

- **A program that knows nothing of it** gets `WM_CHAR` for the committed text in its codepage, as today, in PM and VIO windows alike.
  A character its codepage does not have is not committed as another: the candidate is shown as unavailable.
- **A program that takes part** can query and switch the open state and the mode, set a window's input type, hear of changes by a message, offer the text around its caret, and draw the composition itself.
  These are the calls OS/2's DBCS editions had, whose documentation was found (addendum of stage 4), at both widths; what they lack is `WARPINE.DLL`'s.

### 7. The host's input method becomes a bridge

It is one more choice in the list of input methods, *the host's*, offered only where Warpine runs on a desktop that has one. No call, window or rule above depends on it.
- With an engine of Warpine's in use, SDL's text input is off, so the host's input method does not take the same keys.
- It stays the default until Warpine has an engine for the user's language; afterwards the user's choice decides.

### 8. The engines

Warpine ships engines as packages, each a decision on its own source: written for Warpine, or a library ported to WE whose licence passes ADR-0175, with a dictionary whose licence does too, all pinned.

- **A test engine** first, converting fixed strings, for the tests.
- **A code lookup engine** next (internal codes direct input, as the Chinese systems of the 1990s had):
  the user types a character's code in hexadecimal and gets the character.
  It has two modes, the Unicode code point (`4E2D`) and the UTF-8 bytes (`E4B8AD`), both giving 中.
  - The digits typed are the composition, the character they name is the candidate, and a key commits it. Digits that name no character (a surrogate, a code past `10FFFF`, a broken UTF-8 sequence) give no candidate and commit nothing.
  - It needs no dictionary and serves every script, so it proves the whole path and stays useful beside any later engine: it types what the others do not have.
- **Those with a dictionary** then, one by one: Chinese by Bopomofo and by Pinyin, Japanese by kana-to-kanji conversion. The order is the maintainer's.
- **Compose and dead keys** for Latin scripts come from the keyboard tables and need no engine.

## Stages

Each is usable and tested on its own; each gets its addendum.

1. **The service and its protocol**, the test engine, keys and commits through it, PM windows; what happens when an engine or the service hangs or dies.
2. **The candidate list and the mode indicator**; VIO windows; the input types.
3. **The engine interface in the SDK** (Rust, then C), the manifest's declaration, the engine sandbox; the code lookup engine as the first package.
4. **The calls for programs** and the text context.
5. **System Setup's page:** engines, their order, the key that switches them; the host's input method as a choice.
6. **The first dictionary engine**, with the user's own dictionary.
7. **The on-screen keyboard.**

## Alternatives not taken

- **The host's input method as the engine** (this record's first draft): least work, but the platform's text input would end where the host's does.
- **Porting fcitx5 or IBus whole:** each brings its own process model, bus and toolkit for its windows, made for a Linux desktop. Their engines' libraries may still be ported (decision 8).
- **Engines inside the program** (TSF's way): faster, but an engine's fault would end the program, and it would see the program's memory.
- **Engines as host processes in Rust:** simpler to write, but each would add host code that reads everything typed, and only Warpine could ship one.

## Consequences

- **Any language whose engine exists can be typed on any device Warpine runs on**, with one look, and by a program of 1992 as well as a new one.
- **It is a large work**, the largest part being the dictionary engines, not the framework.
- **Latency matters:** a key passes the desktop server, the service, an engine in its own VM and back. Stage 1 measures it and sets a budget that a test holds; keys outside text fields do not take the way at all.
- **Privacy:** one process and one chosen engine see what is typed, both without network. What a user's dictionary learns stays in the engine's own data, can be cleared from System Setup, and learns nothing from password fields.
- **New to maintain:** a service with its seccomp role, a protocol (fuzzed, as an engine is not trusted), a permission kind in the manifest, dictionaries.
- **Warpine's own (unverified):** the service, the protocol, the calls and their message, the input types, the panel (`doc/unverified.md`).
- **Tests:**
  the test engine drives every stage from GUI scripts with golden pictures; an engine that hangs, one that dies, one that answers nonsense; a password field's keys never reaching an engine; an engine refused the network and other programs' files.

## Addendum (2026-12-23): a code lookup engine instead of Hangul

The maintainer chose a code lookup engine as the first real engine, in the place this record had given to Hangul; decision 8 and stage 3 above say so now. No Hangul engine is planned.

The reason: the maintainer does not read Hangul and so could not judge such an engine's output, while a code has one right character that anyone can look up.
The same holds for later engines:
one is taken on when someone who reads its language can check it, which speaks for a Chinese one as the first with a dictionary.

What it proves less of: its candidate list never holds more than one character, and it converts no running text. The test engine covers a long candidate list and a composition of several segments until the first dictionary engine (stage 6).

## Addendum 2026-12-24: stage 1, the service and an engine's channel (round fifty-four)

**Built:** the input service, its launcher, the messages, and a test engine that proves them, `src/input/`. Nothing of it is used by the desktop yet: keys in windows go through it with the next round, which ends stage 1.

**What building it settled:**

- **Two processes, not one.** The service may start nothing, and an engine must not inherit its confinement:
  it needs `/dev/kvm`, and later a package's own namespaces. So the service has a launcher (`warpine --input-launcher`), as the bus has one (ADR-0167).
  The launcher starts both, starts either again when it ends (at once, then after a wait that grows from 1 s to 60 s), and reads nothing that is typed.
- **The service holds only the links it is given,** over socket pairs without a name that another program could find or take.
  Landlock grants it no path at all, and its system call filter refuses it sockets and programs besides what every server is refused.
- **An engine is asked over its standard streams:** requests on handle 0, answers on handle 1, each message behind its length.
  That needs no new call at either width, and an engine in any language can speak it; the SDK's interface (stage 3) wraps it.
- **One question, one answer.** An engine says nothing unasked, and an answer tells the whole state after it:
  whether the key was taken, the text to commit, the composition with its segments and cursor, the candidates, the mode.
  So the order of keys is plain, and an engine cannot fall out of step. A candidate that comes later than its key's answer would need an addendum.
- **A change of the focus ends the composition:** nothing is committed into the next field.
- **An engine never learns that a password field has the focus,** only that no text field has.
- **No key waits longer than a second,** counted from when it was typed, so an engine that is slow every time is as late as one that hangs; it has twenty to start.
  One that is late, ends, or sends something else is given up: the keys that wait go to the program as typed, and another is started.
- **An engine starts no program** (it runs at the last level of process nesting, ADR-0028) and is killed when its launcher ends, however that comes, so nothing of it is left behind.
- **Its error output goes nowhere,** as it may be what was typed; `--try-engine` shows it.
- **The budget:** half of the keys are answered within 10 ms, which a test holds; here it is 0.2 ms from the desktop's side of the link and back.
- **`warpine --try-engine ENGINE.EXE`** plays the desktop from a script, for the tests and for whoever writes an engine.
- **Twelve factors:**
  the service is a process of its own that shares nothing and keeps nothing on disk ([processes](https://12factor.net/processes)), it can be killed at any moment and is there again ([disposability](https://12factor.net/disposability)), and an engine is a program that reads and writes its streams.

**Still open:**

- An engine is any program named on the command line, with a program's sandbox. The strict one, and the check that it is a WE program, come with its package (stage 3); until then no setting names an engine.
- An engine that crashes leaves a crash report in the user's state directory as every program does, and its stack may hold what was typed; to be settled with the engines' own sandbox.
- A new service waits up to two seconds for the engine of the one before, which may still be writing its dictionary; keys go on as typed meanwhile.
- The user's dictionary: an engine has two seconds to end by itself when the desktop goes.

**Warpine's own (unverified):** the messages and their bounds, the times above.

Tests: `input::` (unit:
the messages, the rules, the service with a fake engine, the launcher with a fake program), the fuzz target `input_engine`, `an_input_method_engine_is_asked_through_the_service`, `a_killed_input_service_starts_again_and_all_end_with_the_desktop`, `the_input_service_reaches_no_file`, `the_syscall_filter_is_installed_per_role`; the sample `we_test_engine`.

## Addendum 2026-12-24: stage 1 ends, keys in PM windows (round fifty-five)

**Built:**
a desktop started with `WARPINE_INPUT_ENGINE` naming an engine's host file sends the keys typed into a PM text field through the input service, shows the composition at the caret (ADR-0197) and gives the program what the engine commits.

**What building it settled:**

- **The program is asked before the engine.** What a program reports by itself about its focus comes when it comes:
  after Tab or a click into a password field, the first key could reach the engine.
  So the desktop asks for each key (`FieldAsk`, protocol 38), and the program's process answers with its focused window and what it takes once the program has come back for more input, having handled all that was before the key.
- **Order is kept by waiting.** One key is asked about at a time, and everything typed or clicked after it waits behind it.
  What an answer gives (the text, the key, the composition) goes to the head of the queue, and a text meant for a program that is no longer typed into goes nowhere.
- **Three limits, so that nothing holds the keyboard:**
  a second for an engine (the service's), a second for a busy program, one and a half for the service itself.
  A program or a service that let one pass is not asked again until it answers.
  Input that has waited one and a half seconds without a pause goes on as typed, all that is queued with it, so an engine or a program slow with each key adds up to no more.
- **What counts as text now:**
  an entry field or an MLE that can be written in, and a window that shows a text cursor (`WinCreateCursor`, not a `CURSOR_FRAME` one, which marks a selection), whose composition is shown at that cursor.
  A password's window, a menu, a list box and a VIO window get their keys as they are, and the engine is told of none of them.
  Neither a modifier alone nor the desktop's own Ctrl+Esc and Ctrl+Alt+Esc is asked about.
- **A composition is no menu.** It is drawn as the desktop's overlay, which took all input until now:
  a click on another program while composing was lost (the review of this round).
  It takes none now, and is given up when its program is no longer the active one or a menu opens.
- **SDL's text input stays on, against decision 7:**
  the characters of the keyboard's layout and its dead keys come with it, and the way around it gives only ASCII.
  Instead the host is told of a password field while an engine is there, for which an input method composes nothing.
- **The launcher starts before the desktop server confines itself,** as what is confined starts no program.
  It is still inside what confines the program that started the server, so the named engine's directory is added to that, to be read; a package's process never gets it.
- **No setting yet, on purpose.** An engine sees all that is typed, and one named by the variable has a program's sandbox only. A setting comes with engines as packages (stage 3).
- **The time:** half of the keys take about 1 ms from the desktop to the program, the engine and back, and a test holds that to 10 ms.
  Most of it is the program's window thread looking twice, so that a menu the program has just opened counts.
- **Twelve factors:**
  the engine is named by the environment ([config](https://12factor.net/config)), and a desktop with none behaves as before; the service is attached and may go at any moment ([disposability](https://12factor.net/disposability)).

**Still open:**

- An in-process desktop (`WARPINE_DESKTOP=local`) has no input methods, though decision 1 names it: it serves tests and one program, and a package with a display of its own starts no process.
- When the launcher itself ends, there are none until the next desktop starts.
- A program that moves its focus by itself while a key is being asked about gets the text in the new window.
  So does one that sets the focus from another thread because of a message its window thread posted there:
  only a thread's own queue counts as input under way, so a password's first key could reach the engine then.
- A character the program's codepage does not have is dropped, as from the host's input method; the candidate list is to show it as unavailable (stage 2).

**Warpine's own (unverified):** the question to the program, the limits, a text cursor as the sign of a text window.

Tests:
`gui::desktop_server::typing::` (order, limits, failures), `a_program_is_done_with_its_input_when_it_comes_back_for_more`, `a_window_with_a_cursor_takes_text_at_it`, `gui_pm_ime_test_types_through_the_input_service` (golden pictures, the engine's own count of its keys, the time), `gui_pm_ime_test_keys_arrive_whatever_fails`, `gui_pm_ime_test_a_click_on_another_program_ends_the_composition`;
the sample `pm_ime_test`.

## Addendum 2026-12-24: stage 2, candidates, mode, text windows, input types (round fifty-six)

**Built:** the desktop lists an engine's candidates beside the text cursor and shows its mode; text windows are typed into through the engine; a window's input type decides whether it is on; Ctrl+Space switches it.

**What building it settled:**

- **Four input types so far:** text, a password, digits (the field of an `SPBS_NUMERICONLY` spin button), and single keys.
  The engine is on for text and hears of none of the others. More than one line and addresses come with the calls for programs (stage 4), which can say them.
- **Ctrl+Space switches** (the maintainer's choice):
  for text it turns the engine off and on for the whole session, for single keys it turns it on for that window alone.
  The program is asked first, as for every key: in a list box Ctrl+Space selects, so there, and in a password, it stays the program's.
  What is being composed is typed, not lost.
- **While the engine is off, the host's input method stays out as well.** Its own switch is Ctrl+Space too (fcitx5), and it would take the key away.
  Without `WARPINE_INPUT_ENGINE` the host's is used as before; to choose between the two while running moves to stage 5.
- **A text window's type is how its program reads:**
  a line (`KbdStringIn`, `DosRead` of the console, CMD.EXE's prompt) is text, a line with echo off a password, `KbdCharIn` and `KbdPeek` single keys.
  A program that reads its own password by `KbdCharIn` is one of single keys, so the engine is off unless the user switched it on there; then the password is composed in sight.
- **A child that reads its parent's window** (a program of CMD.EXE) is another process.
  It says how it reads, and how many keys it took, in one atomic word both share in a sealed memfd (`loader/kbd_reading.rs`), so a key costs no message.
  The child of a child writes into the same one.
- **The desktop draws the candidates,** not the engine and not the program:
  nine to a page, numbered (or as many as the engine names selection keys, ADR-0228), below the cursor or above it, always whole on the desktop.
  Warpine's desktop is one window, so there is no monitor to choose.
  The list shows only while the program says that it shows the composition, and a candidate the program's code page lacks is greyed.
- **A click on a candidate is a question to the engine** (`Choose`, engine protocol 2), and what it does is the engine's to say, as with a digit typed. The program is asked first whether it still composes. No window gets the click.
- **The mode indicator** shows the engine's own word for its mode, a dash while it is off.
  The Workplace Shell's Task Bar keeps a place for it and names it with `WrpSetTaskbarButtonRect` for its own frame, so no call was added; elsewhere it is in the desktop's lower right corner.
  A click switches like Ctrl+Space, and always, as it is no window's key.
  A program that becomes active is asked what it takes, beside all input, so the indicator is right before the first key.
- **A menu or a capture has the pointer before the list and the indicator,** and a click made before the list changed chooses nothing (the review of this round).
- **Twelve factors:** the desktop server may die at any moment ([disposability](https://12factor.net/disposability)), so what the user switched is in the record it leaves for the next one (ADR-0224), not in the process alone.

**Still open:**

- When the focus moves within a program, or a text program goes from lines to single keys, the indicator follows with the next key, but for a password at once. For a field that takes no text it shows the session's mode.
- A package's child (`warpine --package-starter`) does not get the report: its keys are taken as single ones.

**Warpine's own (unverified):** the types and how they are told, the way a program reads as a sign of what it takes, the list's look and paging, the indicator and its places.

Tests:
`gui::desktop_server::typing::`, `gui::desktop_server::overlays::`, `loader::kbd_reading::`, `a_numeric_field_takes_digits_for_the_input_method`, `gui_pm_ime_test_ctrl_space_switches_the_engine`, `gui_pm_ime_test_lists_the_candidates`,
`gui_pm_ime_test_the_engine_stays_off_on_a_new_desktop_server`, `gui_vio_ime_test_types_through_the_input_service` (the program that opened the window, and a child), `gui_the_task_bar_shows_the_input_methods_mode`;
the sample `vio_ime_test`.

## Addendum 2026-12-24: stage 3, engines in the SDK and as packages (round fifty-seven)

**Built:** an engine interface in Rust (`warpine_os2::ime`) and in C (`<wrpime.h>`), the code lookup engine (`apps/codeinput`), engines as packages in a sandbox of their own, and the setting `input.engine` that names one.

**What building it settled:**

- **The interface is three questions and one answer.**
  An engine says what follows from the focus, a key and a chosen candidate; each answer is the whole state after it, so nothing is left over from the one before.
  Both interfaces refuse an answer Warpine would give the engine up for, and name the rule it breaks.
  Both take any stream, so an engine is tested without Warpine.
- **The manifest declares an engine** in format 5: a table `[input-engine]` with `languages` (BCP 47 tags; none stands for every one, as for the code lookup engine) and `modes`. The icon is the package's.
- **Beside that table nothing may be asked for:** a manifest with `[permissions]`, `[bus]`, `[file-types]` or a service next to it is no manifest.
  What the user granted a package of that ID, or allows it in the settings, does not reach an engine either. It brings its dictionaries in the package.
- **Files and the network were not the only way out.**
  Every program of a login shares named pipes, queues and shared memory, and any of them could carry what is typed to a program with a network.
  An engine's package has a session of its own, where those names are nobody else's. It gets no message bus, no file portal and no desktop, and starts no program.
- **What it writes is seen by nobody and goes with it.**
  A package's data folder is on drive C, open to every program outside packages and to another package of the same ID, which could send what an engine wrote there (the review of this round).
  An engine has an empty folder in its place, in memory, for as long as it runs. (Since ADR-0227 a folder of its own that is kept, outside every drive.)
- **It never runs without namespaces,** nor with `WARPINE_NAMESPACES=off` or `WARPINE_SANDBOX=off`, which run any other package without them.
  Another package started by a confined program runs without them when there is no package starter; an engine is refused.
- **It is started in the desktop's session and leaves it.**
  The desktop, and so the launcher, runs inside what confines the program that started it, where no namespaces can be made; the package starter (ADR-0200) makes them, and is found through the desktop's session.
  The engine takes its own session after that.
- **Only the launcher starts an engine.** It marks the process through the host's environment, which no guest writes. A package with the table is refused without the mark, and any other package with it.
- **An engine has no windows,** so a program that imports PMWIN or PMGPI is refused, when the package is built and when it starts; so is a 32-bit one. The Workplace Shell and the host's menu show no object for it.
- **The setting takes an ID only,** never a path: a plain program has a program's sandbox.
  `WARPINE_INPUT_ENGINE` and `--try-engine` still take a path, for whoever writes an engine.
  It must hold a `/` in the variable, so that a file in the folder the desktop is started from is never taken for an ID.
- **A crash report of an engine's package** names what happened and nothing else, no address either: registers, stack, calls and whatever the program chose may hold what was typed. A plain program's is whole, for whoever writes it.
- **The code lookup engine** changes between code points and UTF-8 bytes by Shift+Space. Digits that name a control character or a noncharacter give no candidate, as a surrogate does.
- **Twelve factors:**
  the engine is named by the configuration, not built in ([config](https://12factor.net/config)), and is a process that shares nothing with the others ([processes](https://12factor.net/processes)).
  One of them does not fit: an engine's output is not a log stream ([logs](https://12factor.net/logs)).
  It may be what was typed, so it is dropped but for `--try-engine`.

**Still open:**

- One engine at a time, chosen before the desktop starts; several, their order and a page of System Setup are stage 5. `languages` and `modes` are shown by `wap verify` and used by nothing else until then.
- An engine could still tell another program something slowly, by when it answers or how much processor time it takes. The sandbox does not close such channels.
- An engine keeps nothing from one start to the next, so its user's dictionary (decision 2) needs a place that no program on any drive can read. It comes with the first engine that has one (stage 6).
- The desktop has no more than the program that started it. When that one has a permissions file which leaves out `C:\WARPINE\APPS`, the desktop cannot read the engine's package and has no engine.
- Signing (ADR-0226) will say who made an engine; until then `wap verify` shows its Ed25519 signer, and an ID keeps its key.

**Warpine's own (unverified):** the interface's shape in both languages, the manifest's table, the sandbox's rules, Shift+Space.

Tests:
`input::sdk_tests::`, `input::engine::`, `format_5_declares_an_input_method_engine_that_is_granted_nothing`, `a_report_without_memory_shows_only_what_happened`, `an_input_method_engines_package_can_tell_nobody` (each way out tried,
with the same engine as a plain program for the control), `the_code_lookup_engine_types_a_character_by_its_code`, `gui_the_task_bar_shows_the_input_methods_mode` (an installed package on the desktop, started by the package starter,
with the same ways out tried);
the sample `we_test_engine`, whose `/CHECK` tries the C interface.

## Addendum 2026-12-24: stage 4, the calls for programs (round fifty-eight)

**Built:** OS2IM's 47 calls for programs at both widths, `WrpSetWindowInputType`, and desktop protocol 41, which carries what they need. The text around the caret is not.

**The DBCS editions' calls are documented.**
IBM's [*OS/2 32 bit Input Method*](https://github.com/komh/komh.github.io/tree/d71472fc3990c54d8edd93b5015aa7894cf559c6/os2books/dbcs/im32) specification gives the calls, the messages and the structures; the Toolkit's [`os2im.h`](https://github.com/bitwiseworks/os2tk45/blob/c0ec7250eded133e9152416a7ae8906c319f7dd6/h/os2im.h) the values, Open Watcom's `bseord.h` the ordinals.
So decision 6's calls are these, not ones of Warpine's own. The two that register an input method with the system are left out:
an engine is a package here, and no code of its own runs in a program.

**What building it settled:**

- **A process takes part from its first call.** The specification has every window take part.
  A program that knows nothing of it would then be sent messages it never asked for, so for such a one nothing changes, down to the order of its input.
- **A composition waits in the system input queue like a key.**
  It is given to the focus window when its thread reads it there, so a program that reads slowly sees keys, compositions and results in the order they were typed.
  They are taken one at a time: while messages of one wait to be run, no other is taken, and what the calls answer is what the messages tell of.
- **Default processing does what a program leaves,** and only once the program leaves it:
  the composition is drawn, the candidates listed and the result typed when `WM_IMEREQUEST` reaches `WinDefWindowProc`.
  So the desktop lists a joined program's candidates when the program says so, and not by itself.
- **The program's switch is its instance's, the user's the session's.** A program that has set its own is told when Ctrl+Space changes it.
- **The desktop decides, a program asks.** Choosing a candidate or ending a composition goes to the desktop server, which does it for the program that shows the composition and no other, and in its turn among the keys.
- **One input method is listed,** whichever engine is behind it. Which engine that is, is the user's business (stage 5).
- **What no engine offers is refused** (`ERROR_NOT_SUPPORTED`) rather than answered with success: registered words, dialogs, private calls, conversion of a program's own strings.
- **A place a program gives is held to a window's bounds.** The desktop server ends the link of a program that sends coordinates past them (the review of this round, as the next three).
- **A place or a switch speaks for the program's own windows,** not for the buttons and entry fields that share its frame's instance: letters there select or are typed at the field's own cursor.
- **What a program asks to have typed stays its window's,** though the focus moves before the desktop answers, and a candidate it chooses is one of the list it saw.
- **The mode's name goes to the active program alone,** as an engine may change it with what is typed.
- **`WrpSetWindowInputType` stands beside these calls,** as decision 5 has it: it needs no instance and does not make a program take part. A field shown as a password stays one, whatever is said of it.
- **Twelve factors:**
  the calls are bound to the input service through the desktop alone, whichever engine the setting names, so a program needs no change when that changes ([backing services](https://12factor.net/backing-services)).
  A desktop server may end at any moment ([disposability](https://12factor.net/disposability)): a program that takes part says so again to the next one.
  The factors on processes without state do not fit a window's instance, which lives as long as the program.

**Still open** (`doc/TODOs.md`):

- The text around the caret: the specification has no call for it, and no engine asks. It comes with the first engine that uses it (stage 6).
- Types for several lines and for addresses: nothing tells them from text yet.
- With the host's input method the composition reaches the program too, but not its candidates, and it cannot be told to end one.

**Warpine's own (unverified):** where the specification is silent, listed in `doc/unverified.md`; `WrpSetWindowInputType` and its types.

Tests:
`loader::im32::`, `gui::desktop_server::typing::a_program_that_joined_says_whether_the_candidates_are_listed` and the two after it, `gui_im_test_takes_part_in_what_is_typed` (both widths, and with the stack and heap past 4 GB), `gui_im_test_without_an_input_method`, `gui_im_test_windows_say_what_they_take`, `we_calls_answer_alike_at_three_places`; the sample `im_test`.

## Addendum 2026-12-24: an engine is a DLL (before round sixty)

**Decision (the user's):** an input method engine is a `.DLL`, not a `.EXE`: a WE DLL that exports `WrpImeEngine`, `APIRET WrpImeEngine(VOID)`.

**What stays:** a program never loads an engine. Warpine loads it into a process of its own, which runs nothing else and has the engine's sandbox.
The reasons under *Alternatives not taken* hold for a DLL as for any code:
inside a program it would see that program's memory, reach what the program may reach, and take the program with it when it crashes.

**How it runs:**

- The process loads the DLL as it would for a program that imports it: its modules, its pages, `_DLL_InitTerm`. Then it calls `WrpImeEngine` on thread 1, with a stack of 1 MB, as a DLL's file asks for none. The process ends with its result.
- `WrpImeEngine` serves the requests on the standard streams until they end, as before. The messages, the budget and the rules for an answer are unchanged.
- The process's own file, as the engine asks for it, is the DLL: a table or a dictionary lies beside it.

**One way only.** A program is refused as an engine, in a package (`wap build`) and by path. No release has had engines as programs, so nothing is left behind.

**In the SDK:** in Rust `warpine_os2::ime_engine!` exports the engine, and `apps/common/rust_engine.mk` links it; in C it is a function of that name around `WrpImeServe`, linked with `--dll --export WrpImeEngine`.

**What it changes for a writer of engines:** the file says what it is, and starting it by hand does nothing, where a program would have waited on its input. The interface can grow by further exports, which an older engine simply lacks.

**Twelve factors:** the engine's process stays one that shares nothing ([processes](https://12factor.net/processes)).

**Warpine's own (unverified):** the export and its name.

Tests: `an_input_method_engines_package_can_tell_nobody` (a program, a DLL without the export and a 32-bit program are refused), `contents_are_checked`, `input::engine::`, and every test that types through an engine.

## Addendum 2026-12-25: stage 5, the user's input methods (round sixty-one)

**What the user has now:** System Setup's *Input* page lists the input methods used, in their order, and the others installed. The host's is one of them. Ctrl+Shift goes to the next.

**Where the choice is kept.** In the user profile, `C:\OS2\OS2.INI`, application `Warpine_Input`:
`Engines` (package IDs, `;` between two, `host` for the host's input method) and `NextKey`.
It is a setting of the guest's, as System Setup's others (ADR-0204), and no file of the host's.

- `input.engine`, a host setting (ADR-0225), stands above it: then that engine is the only one, and the page says so. `WrpQueryHostLocale` has a flag for it, `WRP_HOST_ENGINE`.
- A package cannot reach the user profile or make the calls below. A program outside a package could write the profile. That is accepted: it can replace a package on drive C as well. An engine still has no network and is told no password.
- An ID that is no installed engine is left out. A profile that cannot be read is as one without a choice: the host's input method alone.

**Who does it.** The launcher reads the profile and tells the desktop server the list. The server asks it for the next one, for one by its ID, or to read the choice again; it never names a file.

- **It runs outside every program's sandbox.**
  The desktop server is started by the session's first program and has its sandbox, which reaches no engine's words (ADR-0227) and, for a program with a permissions file, not even the profile.
  So the server has the package starter (ADR-0200) start the launcher, with its link and an engine's ID or none: no path, no variable.
  A package's process is refused.
- Without a package starter (`WARPINE_PACKAGE_STARTER=off`), and for an engine named by its path, the launcher has the server's sandbox. What an engine learned can then be deleted by `warpine --clear-engine-data` only.

- **One engine runs at a time.** Going to another ends the first and starts the second, which takes as long as a program's start.
  In return one engine alone sees what is typed, and those not used cost nothing. An engine has two seconds to write its dictionary before it is ended.
- While the host's method is in use no engine runs; without any engine chosen no input service either. The launcher itself is in every session.
- A new desktop server after one that died goes on with the method that was in use (its record, ADR-0224).

**Going to the next:**

- **Ctrl+Shift, pressed together and let go,** or Ctrl+Shift+Space, or no key: the user's choice on the page.
  For Ctrl+Shift the keys reach the program, which has no use for them alone; any other key, Alt, a button or a turn of the wheel before they are let go makes them another shortcut's, and so does the desktop's window losing the keyboard.
  Ctrl+Shift+Space is taken from the program.
- The right mouse button on the mode indicator. While the host's method is in use the indicator says `Host`, and either button goes on.
- What is being composed is typed first, as by Ctrl+Space, which still switches an engine off and on. Keys typed until the next engine is ready go to the program as typed.

**What an engine learned** is deleted from the page, after a question. An engine that runs is ended first, since it holds the words in memory, and starts again with none.

**For programs** (WARPINE.54 to 56): `WrpApplyInputMethods`, `WrpClearEngineData` and `WrpQueryEngineLanguages`. The first two are answered when the launcher is done.

**Not taken:**

- *All chosen engines running at once*, for a quicker change: each would be a process with a virtual machine and its dictionary in memory, idle.
- *The choice in the host's settings file:* a guest never writes that file, so System Setup could not.

**Twelve factors:**
the engines are processes that share nothing and may be ended at any moment ([disposability](https://12factor.net/disposability)); what differs from one user to another is in the profile, not in the engine ([config](https://12factor.net/config)).

**Warpine's own (unverified):** all of it.

**Left:** `modes` of a manifest are still only shown by `wap verify`.

Tests:
`gui_system_setup_chooses_the_input_methods` (a running program, the change, the desktop server killed, a session begun by a program with a permissions file), `gui_system_setup_clears_what_an_engine_learned`, `wap_packages_built_by_gcc_and_clang_verify` (a package is refused), `input::choice::`, `typing::`; fuzz target `input_engine`.

## Addendum 2026-12-25: the input bar (round sixty-one b)

The mode indicator is now a small bar of the desktop's: a grip, the input method's name, its mode, and a button that puts it into the Task Bar and out again.
The user asked for it to float by default and to appear first close to where text is edited, so that who types, or sees only a part of the screen enlarged, need not look away.

**Where it is** is the user's choice, in System Setup's *Input* page or by the bar's own button: beside the text (the usual), in the Task Bar, or hidden.
The profile keeps it (`Bar`), written by the launcher, which reads the rest of the choice too.

**Beside the text:**

- Outside the active window if its edge is within 160 pels of the text cursor, below it first: no text of the program's is there.
  Else a line above the text cursor, else a line below, else beyond the candidate list or beside it.
  It covers neither the text cursor's line, the list nor the Task Bar, but where the desktop has no room for them all.
- **It does not follow the cursor.** It moves when the cursor or the list touches it, when the cursor is more than 320 pels away, or in another window. One that went along with every character would be hard to read and to point at.
- **Dragged by its grip** it stays where it is put, for every window, and a new desktop server after one that died puts it there again. Putting it into the Task Bar and taking it out forgets that place: it is beside the text again.
- It is there only while the active window takes text, which its program is asked after each click and key.
  In a password field its mode is `–`, as the engine gets no keys. A text window waiting for a single key has none, unless the user switched the engine on there.
- With no input method of the user's there is none, wherever it is to be.

**In the Task Bar** it is the mode and the button alone, in the place the Task Bar gives, or in the desktop's lower right corner without one.

**It never takes the focus.** A click on it reaches no window:
the name or the right button goes to the next input method and the mode switches the engine off and on, either of which types first what is being composed; the grip and the button leave that alone.
Without the pointer the same is done by Ctrl+Shift, by Ctrl+Space, and on the page in System Setup.

**Not taken:**

- *A window of a program's:* it would take the focus from the text or need an exception from it, and a program could draw one like it.
- *The engine's own settings in the bar:* no engine has any yet.
- *Following the cursor always*, as the candidate list does: see above.

**Twelve factors:**
what differs from one user to another is in the profile ([config](https://12factor.net/config)); where the bar was dragged is session state, and survives a crash of the server that holds it ([disposability](https://12factor.net/disposability)).

**Warpine's own (unverified):** all of it.

Tests:
`gui_the_input_bar_floats_is_dragged_and_docked` (golden pictures), `gui_the_task_bar_shows_the_input_methods_mode`, the pictures of `pm_ime_test`, `im_test` and `vio_ime_test`, `gui_system_setup_chooses_the_input_methods`, `overlays::`, `typing::`, `input::choice::`.

## Addendum 2026-12-25: where the candidate list is (round sixty-one c)

The list is below the place where the composition begins, and stays there while the composition grows.
It was at the left end of the text line, which in an entry field is the field's edge and in the Text Editor the window's: far from the text in a long line.
The desktop server remembers where the text cursor was before the composition began, so programs say nothing new.
A composition broken into another line has its list at that line's left. A program that named a place itself (`ImSetCandidateWindowPos`) keeps it.

Test: `overlays::tests::the_list_is_where_the_composition_begins`, and the golden pictures of the tests above.

## Addendum 2026-12-27: stage 7, the on-screen keyboard (round seventy-seven)

A panel along the lower edge of the screen, drawn and worked by the desktop server (`gui/desktop_server/screen_keyboard.rs`).
What it types is queued like a keyboard's input, so programs, the input method and shortcuts cannot tell it apart, and a program can neither see it nor draw one like it over its place.

**When it is there** (setting `input.screen-keyboard`):

- `touch`, the usual: a finger's tap in a window that takes text opens it. A mouse's click does not: who has a mouse has a keyboard. The program says whether text is taken (`ClientMsg::Field`), as it does for the input method.
- `on`: wherever text is taken; `off`: never.
- It closes with its own key, when the focus goes to a window that takes no text or to another program (it opens again where the finger tapped a field), and, with `touch`, when a real key is pressed.
  With `on`, its own key closes it for that field until the focus has been elsewhere.

**The desktop moves up; it does not get smaller.** Decision 4 wanted a smaller usable area.
Every maximized window would then be sized anew each time a field is tapped, programs would lay out their contents again, and windows on the lower half would have to be moved by somebody and moved back.
In its place the picture of the desktop is moved up, as far as the line with the text cursor (or the field) and a little below it needs, and no further.
No program is told and no window has another position.
All that a program says or hears is in the desktop's coordinates; the server alone adds or takes away the distance, for what it draws and for the pointer.
Android's `adjustPan` and iOS's scrolling to the first responder do the like.
The candidate list and a floating input bar are placed in the part that is seen; a docked bar stays in the Task Bar.

**It waits for a second tap.** Opening, closing, changing its keys and moving the desktop come 400 ms after a tap, the time of a double tap (ADR-0240):
else the second tap of two would hit what came under the finger meanwhile. With `on`, a mouse's double click is waited for likewise.
A tap on its own keys is waited after as well, before it closes or changes its keys (Enter may have closed the dialog that was typed into).
Its own Hide key and a real keyboard close it at once. Nothing opens, closes by itself or moves while a finger is down or a window has the pointer.

**Its keys** are the session's layout (`DEVINFO=KBD`, ADR-0139) in their places, with what Shift gives in a corner.
Shift, Ctrl, Alt and AltGr hold for one key, Shift tapped twice stays; `Fn` changes the digits into F1 to F12; a key held repeats. Several fingers type at once:
a key is pressed as it is touched, before gestures are made of it. The keycaps' names (`Tab`, `Enter`) are not translated, as on real keyboards.

- A field that takes digits alone has a pad of digits.
- `InputType::Address` is new, `WRP_INPUT_ADDRESS` for programs: an e-mail or web address.
  `@`, `.` and `/` are beside the space bar, and the input method is off until the user switches it on, as for single keys. No control of PM's says so by itself.

**An engine labels the keys.** The messages of engines are at version 4: `Hello` brings `labels`, words of a key's character and its label (`1ㄅ`).
Bopomofo has the DaChen keyboard's, a table its `%keyname`s (Cangjie's `日`, Array's `1-`).
They are shown while the engine is on in the window typed into, never for a password. An engine of version 3, which has none, is still understood.

**The host's own on-screen keyboard** is asked not to come (`SDL_ENABLE_SCREEN_KEYBOARD`) unless this one is `off`. A Wayland compositor that shows its own whenever text is typed may still do so; that has not been tried.

**Not taken:**

- *A window of a program's:* it would take the focus from the text, and what types for all programs should not be a program.
- *Layouts of its own, as phones have* (fewer keys, signs on another page): the engines and the programs' shortcuts are made for the keys of a keyboard.

**Left:**
letters with accents by holding a key; a shape for text of several lines; a place in System Setup; it is closed after a crash of the desktop server, until the next tap; without a desktop server (`WARPINE_DESKTOP=local`) there is none.
It has not been tried on a real touch screen.

**Twelve factors:** when it opens is in the settings ([config](https://12factor.net/config)); the protocol tells a version from the next, and old engines keep working ([build, release, run](https://12factor.net/build-release-run)).

**Warpine's own (unverified):** all of it.

Tests:
`gui_the_on_screen_keyboard_types_where_a_finger_taps`, `gui_the_on_screen_keyboard_follows_its_setting`, `gui_the_on_screen_keyboard_types_through_the_engine` (golden pictures), `screen_keyboard::`; `samples/we_test_engine` (the labels in C); fuzz targets `desktop_proto`, `input_engine`.
