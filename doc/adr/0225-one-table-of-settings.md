# ADR-0225: One table of settings, for the file, the command line and the environment

- **Status:** Accepted (by the maintainer, 2026-12-23); built in round fifty-three a
- **Date:** 2026-12-23
- **Deciders:** the maintainer (a settings file and command-line options beside the variables; protections switched off for one run only), with Claude (the rest).
- **Amends:** ADR-0204 (decision 2: the file's schema; decision 4: the order of the country's and code page's sources)
- **Sources:** none: Warpine's own host side, unverified.

## Context

How Warpine behaves is set in three places that grew apart:

- **Environment variables**, some forty of them for users. They suit scripts and tests. They do not suit a user who wants a scale of 1.5 for good, and a desktop's menu entries (ADR-0196) see none that a shell sets.
- **`settings.toml`** (ADR-0204): drives, the desktop size, sound, packages' overrides and high memory only.
- **The command line:** commands such as `--settings` and `--compat`, and `--gdb` for a run. No other option for a run.

Each variable is read where it is used, with its own parsing and its own message for a bad value. The manual's table is kept by hand.

## Decision

### 1. One table

A module `src/settings/table.rs` has one row for each user setting:
its key (`desktop.scale`), kind of value with its bounds, variable, option, scope and one line of help.
From it come the file's reader, the command line, `warpine --help`, `--settings` and the manual's table (written by a generator, with a test that fails when it is stale).
A setting that is in one place and forgotten in another is then not possible.

Three kinds of rows:

| Kind | File | Option | Variable | Examples |
|---|---|---|---|---|
| Kept | yes | yes | yes | scale, compositor, country, trace format |
| For one run | no | yes | yes | sandbox off, headless, clock, `--gdb` |
| Not a setting | no | no | yes | what Warpine passes its child processes (`WARPINE_PID`, `WARPINE_ARENA_FD`), and what only tests use (`WARPINE_GUI_SCRIPT`) |

The third kind is listed in the table too, so that a test can hold every `WARPINE_*` variable the source reads to one of the three.

### 2. The order

Command line, then environment variable, then `settings.toml`, then `C:\CONFIG.SYS` where it has the setting (`COUNTRY=`, `CODEPAGE=`, `THREADS=`), then the host's (locale, display), then Warpine's default.
The variables keep their names, values and place above the file, so scripts and tests go on as they are.

### 3. The file

`settings.toml` stays where it is, with more tables. Its drives, packages and high-memory tables do not change.

```toml
[settings]
format = "1"
[desktop]
size = "1280x800"
scale = 1.5
text-scale = 1
compositor = "layered"      # or "software"
fullscreen = false
shared = true               # false: a desktop of its own for each program
[text]
font = "auto"               # "plex", "unifont"
[fonts]
host = true
directories = ["/home/me/fonts"]
[locale]
country = 81
codepage = 932
[notifications]
show-on = "auto"            # "host", "desktop"
[session]
memory-max = "8G"
tasks-max = 8192
threads = 256
services = true
[crash]
dialog = true
[log]
level = "info"
trace = "strace"            # "json"
```

- **Numbers** are new in the TOML subset it shares with package manifests (`wap::manifest::parse_document`):
  a decimal integer or fraction without sign or exponent. No manifest key takes one, so a manifest with a number is refused as before, by its key's kind.
- A key outside the schema, or a value out of bounds, is told with its line number, and the file then counts as absent, as today: a bad file never keeps a program from starting.
- An older Warpine refuses the new keys, so it falls back to its defaults, drives included, until they are taken out. `format` stays `"1"`: another number would be refused by it all the same.
- Guests cannot read or write the file, as before. A package's process inside its namespaces cannot either; its anchor passes it the values that apply (`settings::pass_to`).

### 4. Protections are switched off for one run only

`sandbox`, `namespaces`, `nx`, `cgroup`, the package starter and GDB's TCP port are of the second kind.
In the file, their keys are refused with a message naming the option (`--sandbox off`).
In a file such a switch is forgotten, and leaves every program started afterwards unprotected.
Limits (`memory-max`, `tasks-max`) and what adds protection (`aslr`) may be kept.

### 5. The command line

`warpine [options] PROGRAM [arguments]`

- An option is `--name VALUE` or `--name=VALUE`; the name is the table's (`--scale 1.5`, `--country 81`, `--sound off`).
- Options end at the first word that is none, or at `--`. All that follows is the program's: `warpine prog.exe --scale 2` gives the program its `--scale`.
- An unknown option, one without its value and a value out of bounds end Warpine with a message and exit code 1, before anything runs. A mistake typed for this run should be seen; one in a file or a variable is a warning, as today.
- The commands (`--settings`, `--compat`, `--licenses`, …) stay as they are, as the first word. No option takes a command's name:
  `--services` starts the service manager, so `session.services` is `--session-services`. A test holds the two apart.
- `warpine --help` lists the options, grouped as the file's tables are.
- When Warpine starts itself for a guest, it puts `--` before the program. A guest can then never have its program's name or arguments taken as options.

### 6. Options become variables, once

Warpine already runs itself again at its start with variables it needs set (`sandbox::turn_off_shader_caches`). Options are taken at the same step:
read, checked, written as their variables, and removed from the arguments. When that run cannot be made, Warpine ends with a message:
an option is never dropped silently. After it:

- everything that reads a variable today sees the option, with nothing changed there;
- child processes and the session's servers inherit an option as they inherit a variable;
- no process changes its own environment, which the code forbids (`set_var`).

### 7. Settings of a session

The scale, the compositor, the desktop's size and full screen, and the session's limits are fixed by the first program of a session, when it starts the desktop server and the scope.
For a program that joins later, such an option can do nothing: it says so in one line on stderr and starts.
Variables and the file say nothing there, as they are set for all programs at once.

### 8. `warpine --settings`

- Without arguments it shows every setting with its value and where that came from (`desktop.scale = 1.5 (settings.toml)`).
- `set KEY VALUE` and `unset KEY` change any kept setting. The present commands (`map-drive`, `desktop-size`, `sound`, …) stay.
- The file is written whole, as today, so comments in it are lost. `set` says so the first time it would drop one.

## Consequences

- A user can keep any setting without a shell's start-up file, and try one for a single run without knowing its variable.
- A new setting is one row, and is then in the file, the options, the help and the manual.
- **A country, code page or `THREADS=` in the file wins over `C:\CONFIG.SYS`.** What System Setup saves there then has no effect on programs started later.
  `--settings` shows which source holds; its Country page is to say that the host's settings decide, which needs a way for it to ask (an item for the step that adds `[locale]`).
  Users of System Setup should leave `[locale]` out.
- With an option, a start costs one more run of Warpine's own program, unless the shader caches' step does it anyway.
- The reader's fuzz target (`host_settings`) covers the new tables; the options are not a guest's input and get unit tests.

## Alternatives considered

- **A second file for behaviour.** Two files to look in, and the drives' one has the safe place, reader and writer already.
- **A library for the command line (`clap`).** Its help and parsing are good, but it would be a second list of settings beside the table, and a new dependency for about forty rows of one shape.
- **A full TOML library.** The subset is fuzzed, gives line numbers and is shared with manifests, where less is better.
- **Protections in the file, with a warning at each start.** A warning seen each day is not read, and programs started from a menu have nowhere to show it.
- **Passing options to child processes as options.** Each of the many places that start Warpine would have to build them; the variables are passed already.

## Steps

1. The table with today's variables, the test that holds the source to it, numbers in the subset, the file's new tables, and the manual's generated table.
2. The options, `--help`, and `--` before a guest's program.
3. `--settings` with the sources, `set` and `unset`; the note of a session's setting; System Setup's Country page.

## Addendum 2026-12-23: built (round fifty-three a)

The three steps are built: `src/settings/table.rs` (the rows), `start.rs` (the options and the file, taken before anything else), `file.rs` (the reader and writer over the rows).

**The twelve factors.** The maintainer asked during the round that technical decisions follow [the twelve factors](https://12factor.net/).
The third, [config](https://12factor.net/config), stores configuration in the environment, and asks for settings that stand each on its own rather than in named groups.
So this is a rule here, not a detail of how it was built:

- **The environment is the one interface.** The options and the file only fill variables, at the start.
  No code reads a value of the file any other way, but for the drives and packages' overrides, which are lists of host folders and grants and no single values, and the scale in a login session, which works out the desktop's size before it runs the program.
- A variable wins over the file, so a run is described wholly by its environment, as CI and the tests need it.
- The log stays a stream on stderr ([logs](https://12factor.net/logs)). There is no setting for a log file; `--desktop-log` is only for the desktop server, which has no stderr of anyone's.

**What building it changed:**

- **Decision 5:** the package starter's option is `--start-helper`, as `--package-starter` is a command of Warpine's own. A test keeps options and commands apart.
  An option for a file (`--settings-file`, `--desktop-log`) takes a path from the current folder and passes it on whole; a settings file named so has to exist and be good.
- **Decision 6:** `--gdb` has no variable, and is the one option left as an argument: a child must not open the debugger's socket again.
  If the second run cannot be made, Warpine ends when options were given, and goes on without the file's settings, saying so, when none were.
- **Decision 7:** only `[desktop]`'s size, scales, compositor and full screen are a session's. The limits are not:
  each program started from the host makes its own scope (ADR-0116) and holds itself to its own `THREADS=`.
  The note is given when the session's desktop server answers, whatever the program is.
- **`WARPINE_NO_SOUND=0`** now means sound on. It was off by any value; without a word for on, `--sound on` could not win over the file.
- **System Setup** asks `WrpQueryHostLocale` (WARPINE.51) and says on its Country page when the host decides.
- **A login session** (ADR-0206) takes the file's scale, but the display's size, not the file's.

**A fault found on the way:** a program started by a confined program could not read `settings.toml`, which Landlock leaves out, and fell back to the defaults:
no drive but C, sound on. Its values are now in the variables it inherits, and its parent passes it the drives and overrides (`WARPINE_PASSED_SETTINGS`).

**What the review found:**

- **One run means one run.**
  A protection switched off by an option (decision 4) was inherited by the session's bus, services, desktop server and package starter, which outlive the run and start programs for others.
  They are started without it now (`WARPINE_RUN_ONLY` names what the options switched). An exported variable still reaches them: it is the user's environment.
- **The bus's launcher and the service manager**, started by a confined program, could not read the file either, so services had the defaults, and a package run in place was not held to the user's `deny-grant`.
  They are passed the settings as child programs are.
- **`--settings` writes only what it can read back.** A log filter over 1024 bytes was written, and the whole file refused at the next start.
- A session's limits have a floor (256M, 64 tasks): `8` for `8G` would have kept every program from starting.
- **Left open:** a package that a program starts gets its country, code page and how it is shown, not its other options.

**Warpine's own (unverified):** as decided above, and `WrpQueryHostLocale`.

Tests:
`settings::table`, `settings::start`, `settings::file` (unit); `the_settings_file_s_values_reach_a_program`, `options_come_before_the_program_s_name`, `a_child_program_keeps_the_settings_drives`, `gui_an_option_too_late_for_the_session_s_desktop_is_told`, `system_setup_built_by_gcc_and_clang_shows_and_saves_settings`; the fuzz targets `host_settings` and `wap_manifest`.

**Amended by ADR-0233 (2026-12-26):** the locale has seven settings instead of two:
a language, a region (`locale.country`, now also by two letters), four single aspects and the code page. The region alone no longer decides the code page.
System Setup's Country page is its Language page.
