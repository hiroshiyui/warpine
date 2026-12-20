# Warpine's own applications

Applications that come with Warpine (ADR-0148): OS/2 programs of our own, built with Warpine's C SDK by GCC or clang. The samples in `samples/` test Warpine; these are for people to use.

| Application | What it is |
|---|---|
| [`textedit`](textedit/) | **Text Editor** (`TEXTEDIT.EXE`): a plain text editor on an MLE — New, Open, Save, Save as (the standard file dialog), asking to save changes; Undo, Redo, Cut, Copy, Paste, Delete, Select all, Find, Find next and Replace (Find next, Replace, Replace all); a toolbar of the common commands with icons from the icon library (Options > Show toolbar), and the same pictures in the File and Edit menus; Word wrap, Font (the standard font dialog) and Encoding (the process codepage, UTF-8, IBM-850 or Windows-1252, through UCONV); the last four files in the File menu; Print, on Warpine's PDF printer (a PDF file in `C:\SPOOL`, ADR-0202); help panels (`TEXTEDIT.HLP`, from `textedit.ipf`: General help, Keys help, Help index, and F1). A file named on the command line opens at start. |
| [`config`](config/) | **System Setup** (`CONFIG.EXE`, ADR-0204): a notebook of the session's settings. *Drives* lists the drives, their labels and file systems; drives D: to Z: are mapped on the host (`warpine --settings map-drive`), never by a guest. *Country* saves the country code and code page as CONFIG.SYS's `COUNTRY=` / `CODEPAGE=`, for the programs started afterwards. *Colours* applies the main system colours to the session, saves them in the user profile (`WrpPM:Colors`, which the Workplace Shell's desktop applies when a session starts; `common/syscolors.h`) or goes back to Warp 3's. *Screen* shows the desktop size and the host commands for it and for sound. *Packages* lists the `.WAP`s in `C:\WARPINE\APPS` with their manifests' permissions. `CONFIG /PAGE NAME` opens on a page, `/LIST` prints what the pages show, `/APPLY` applies the saved colours. |
| [`wpshell`](wpshell/) | **Workplace Shell process** (`WPSHELL.EXE`, ADR-0162): holds the session's Workplace objects. It serves `\PIPE\WARPINE\WPS`, and the other programs' `WinCreateObject`, `WinSetObjectData`, `WinDestroyObject` and `WinOpenObject` are carried out there; at its start it makes every recorded object. Linked with `WPSCLS.DLL`, so it loads registered class DLLs. `WPSHELL /Q` stops it. Installed in `C:\WARPINE\SHELL` with `WPSCLS.DLL`; a `WinOpenObject` that finds no shell starts it from there. |

Build them with `make -C apps` (after `cargo build --bin lx_link --bin os2rc`; `make -C apps CC=clang` for clang), then run one with `warpine apps/textedit/textedit.exe [file]`.

**Installing** (ADR-0150): `make -C apps install` copies each application with its help library to `C:\WARPINE\APPS\<NAME>\` on Warpine's drive C (`$XDG_DATA_HOME/warpine/drive_c`; `DRIVE_C=...` names another). Run it from there to have its help: `warpine ~/.local/share/warpine/drive_c/WARPINE/APPS/TEXTEDIT/TEXTEDIT.EXE`. Run from the build directory, its Help items say help is not installed. The Workplace Shell process gives each installed application a program object in Productivity.

**As packages** (ADR-0165, step 8; `cargo build --bin wap` first): `make -C apps package` packs the Text Editor with its help library and `apps/textedit/WAP.TOML` into `apps/textedit/textedit.wap`, which runs in place: `warpine apps/textedit/textedit.wap`. `make -C apps install-package` drops it into `C:\WARPINE\APPS\TEXTEDIT.WAP`, where the Workplace Shell gives it a program object. The command-line tools stay plain programs on the `PATH`: CMD.EXE does not start a package by name.

**As WE programs** (ADR-0148 addendum): `make -C apps we` (after `make -C sdk we`; `CC=clang` for clang) builds the Text Editor, the command-line tools and the Workplace Shell as 64-bit WE programs beside the 32-bit ones, `apps/textedit/textedit_we.exe` and so on (the Shell `apps/wpshell/we/wpshell.exe`, with the SDK's WE `WPSCLS.DLL`; its `install-we` puts the WE `WPSCLS.DLL` in `C:\WARPINE\SHELL` in place of the 32-bit one, so 32-bit Workplace class DLLs registered there no longer load into the Shell, `ERROR_BAD_EXE_FORMAT`, until `make install` puts the 32-bit Shell back); `make -C apps install-we` installs them on drive C in the 32-bit programs' places, under the same names. The sources are the same for both widths: the network tools close sockets and look names up through `common/net.h` and `getaddrinfo`, and a WE `host` names no aliases (TCPIP64 has no `gethostbyname`).

The help library `textedit.hlp` is committed; after editing `textedit.ipf`, rebuild it with `make -C apps/textedit help` (the pinned Open Watcom `wipfc`, `./vendor/setup_watcom.sh`).

| Tool | What it is |
|---|---|
| [`hostname`](hostname/) | **HOSTNAME.EXE**: the host's name. |
| [`host`](host/) | **HOST.EXE**: `host name` gives its addresses (IPv6 ones too, through `getaddrinfo`, ADR-0181) and aliases, `host a.b.c.d` or `host x:y::z` its name; exit code 1 when not found. |
| [`find`](find/) | **FIND.EXE**: `find [/v] [/c] [/n] [/i] "string" [file ...]` prints the lines of the files, or of the standard input, that contain the string (`/v` those that do not, `/c` only their number, `/n` with their numbers, `/i` any case); exit code 1 when none. |
| [`sort`](sort/) | **SORT.EXE**: `sort [/r] [/+n] < input` writes the lines of its input in order, any case alike, `/r` reversed, `/+n` from column n. |
| [`more`](more/) | **MORE.EXE**: `more < file` or `command \| more` shows its input a screenful at a time, waiting at `--More--` for any key; to a file or a pipe it passes the text through. |
| [`ping`](ping/) | **PING.EXE** (ADR-0152): `ping [-6] [-c count] [-s size] [-w seconds] host` sends ICMP echo requests through a raw ICMP socket (a Linux ping socket stands for it, no privileges needed) and prints each reply's time and TTL, then the statistics; `-6` pings over IPv6 with ICMPv6 (RFC 4443) through a raw ICMPv6 socket, its lines without a TTL (ADR-0181). |

Command-line tools install into `C:\WARPINE\BIN`, which Warpine's default `PATH` names, so `ping 127.0.0.1`, `hostname`, `host`, `find`, `sort` and `more` work in CMD.EXE (`type notes.txt | sort | more`) after `make -C apps install`.

The file manager is the Workplace Shell itself: its folders.
