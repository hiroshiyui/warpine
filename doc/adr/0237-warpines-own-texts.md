# ADR-0237: Warpine's own texts in the user's languages

- **Status:** Accepted (2026-12-27)
- **Date:** 2026-12-27
- **Deciders:** the maintainer (Taiwanese Mandarin and Japanese first; the language chosen by the user, never by the region), with Claude (the choices below, by the plan's rule that open questions follow the recommendation)
- **Builds on:** ADR-0236 (the list of languages, the folder `LANG`), ADR-0099 (`os2rc`), ADR-0148, 0150, 0204 (Warpine's applications), ADR-0231 (the process manager)
- **Sources:** GNU gettext's manual, [The Format of PO Files](https://www.gnu.org/software/gettext/manual/html_node/PO-Files.html).

## Context

Since ADR-0236 a program shows its texts in the user's languages, if somebody translated it. Warpine itself is in English only. Its texts stand in three places:

| Where | Examples | Texts, about |
|---|---|---|
| Warpine itself (Rust) | system menus, the buttons of message boxes, the file and font dialogs, the process manager, `CMD.EXE`'s messages | 200 |
| the resources of its applications | the dialogs of System Setup, the menus of the Text Editor | 150 |
| the C code of its applications and of the Workplace Shell's classes | "No objects were found.", the Settings notebook's pages | 350 |

A translator should see all of them in one form, and a text without a translation should be noticed by a test, not by a user.

## Decision

### 1. The English text is the key, in PO files

`texts/<locale>/<module>.po`, with `zh_TW` and `ja` today and a file for each of `warpine`, `textedit`, `config`, `wpshell` and `wpscls`:

```
msgid "~Restore"
msgstr "還原(~R)"
```

- **PO** is what translators and their tools know. Warpine reads a part of it: `msgid`, `msgstr`, comments, texts over several lines.
  Plural forms and contexts are refused with a message, not ignored. An entry marked `fuzzy` counts as not translated, as in gettext.
- **English is no file.** It stands where the text is used, or listed.

### 2. Warpine's own process: a list of texts

`src/texts.rs` lists every text that Warpine itself shows, each with a name, and only the texts in that list can be shown in another language. The PO files are part of the program, so a language is there without anything installed.

- **In a program's process** the languages are the program's (ADR-0236 decision 2): the system menu of a program in Japanese is in Japanese.
- **In the desktop server** they are the session's. The process manager follows at once when the user changes them.
- **Code pages:** menus, dialogs and message boxes are drawn by Warpine, in Unicode, so any language can be shown there.
  What goes out as the program's bytes, as `CMD.EXE`'s messages do, must be writable in the code page.
  If it is not, the next language's text is taken, and English at the end. So after `CHCP 437`, `CMD.EXE` speaks English.

### 3. The applications: resources, translated by the resource compiler

- **`os2rc --po texts/ja/config.po config.rc -o LANG/ja/CONFIG.RES`** compiles the same script again with each text replaced by its translation, in UTF-8.
  Only strings, menus and dialogs are written. Ids, styles and layout are the program's by construction, which is what ADR-0236 asks of a translation.
  A text without a translation is reported with its line.
- **Texts in the C code become string resources.** Each module has a list, `texts.def`, with number, name and English text. The C code and the resource script both include it, so an English text stands in one place.
- **They are installed as any program's are:** the folder `LANG` beside the program, and in its package. Somebody else can add `LANG\de` without building anything.
- **`WPSCLS.DLL`** has the classes' texts. A program linked with the classes statically has no such resources and shows the English ones.

### 4. Names on the disk stay

The folders `Desktop`, `System`, `Drives` or `Trash Bin` are directories, and a program or script finds them by name.
Changing the language must not rename them.
The Shell shows a translated title for an object that Warpine made, as long as it has the title that Warpine gave it.
Once the user renames it, the user's name is shown.

### 5. What a translation must keep

Checked by a test for every PO file:

- the mnemonic: `~Open` becomes `開く(~O)`, the letter in brackets as usual for Japanese and Chinese, so that keys do the same in every language;
- the key after a tab, and `...` at the end;
- the places for values, `%s` and `{name}`: the same ones, and for `%` in the same order;
- it can be written in the language's usual code page, 950 or 932, and is not longer than a string resource may be.

A second test fails when a text has no translation, or when a PO file has one that nothing uses.

### 6. What stays English

- What Warpine writes for scripts, logs and developers: `warpine --help`, its messages in a terminal, crash reports, what the applications print, the texts of MMPM/2's errors.
- Names: `IBM Plex Mono`, `CMD.EXE`'s commands and switches, `<DIR>`.
- Help files (ADR-0236 leaves them open).

**Twelve factors:**
the texts are part of the build and the language is configuration, read from the environment ([config](https://12factor.net/config)); one build serves every language ([build, release, run](https://12factor.net/build-release-run)).

**Warpine's own (unverified):** all of it, and every translation. No IBM translation was looked at or copied.

## Alternatives not taken

- **Numbers in the PO files,** or a translated `.RC` for each language: layout and styles would be kept twice, and drift apart.
- **gettext's library and `.mo` files:** the applications would need a second mechanism beside ADR-0236's.
- **A call by which an application asks Warpine for a translation:** its texts would be in Warpine and not in the program, and no other program could do the same.
- **Real names on the disk in the user's language:** they would change with the language, or be wrong after it.

## Consequences

- A new text is written in English and fails a test until both translations are there.
- Tests and golden pictures run in `en_US`; what the other languages look like is seen in a few pictures of their own.
- The translations are by Claude and wait for readers. Correcting one is a line in a PO file.

## Steps

1. The PO reader, the list of texts, and Warpine's windows: system menus, message boxes, standard dialogs, the help window, text windows.
2. The process manager.
3. `CMD.EXE`'s messages.
4. `os2rc --po`, and the Text Editor.
5. System Setup.
6. The Workplace Shell's classes and the Shell.

## Addendum 2026-12-27: as built in round seventy-three c

All six steps are done, in Taiwanese Mandarin and Japanese. What the work showed, and where it differs from the decision:

- **The classes look a text up by its English** (`TR( "~Open" )`, `sdk/wps/wptexts.c`).
  The same code is linked into programs that have no translations, and shows its English there.
  The list is `sdk/wps/wptexts.def`, the resource script `sdk/wps/wpscls.rc`.
- **The classes find their resources by the name `WPSCLS`,** not by an address of their code (decision 3).
- **Which titles are translated:**
  the system folders and the find folder by their place, drives and Trash Bins by their class, programs of Warpine's own by the object ID the Shell gave them; each only while it has the title Warpine gave it.
  A user's own folder "System" elsewhere stays "System". A shadow shows its object's title. The titles of classes are not translated, as they name new files.
- **A shown title never becomes a name.** The title field of the Settings is saved only after the user changed it.
  Lists are sorted by the shown titles, and the patterns of a folder's *Include* page match either title.
  Its criteria name the columns in English, in every language.
- **More room was needed.** Some buttons became wider, and some translations shorter; a test measures the dialogs and the Settings pages. It found three English labels that were cut before, now shorter too.
- **English stays,** besides decision 6: the file types of `.TYPE`, the first line that `WPSHELL` prints, and the reasons it gives a package for a refusal.
- **An item drawn by its owner gives its text** to `MM_QUERYITEMTEXT`: the Text Editor's File menu had to show its labels from the resource.
- **Big5 was compared by bytes:** `WinCompareStrings` took two characters for equal whose second bytes differ as a small and a capital letter do. Fixed in this round.

**Left open:**
help files; the names in packages' manifests; dates in the Settings pages, in one form for all; the C library's `stricmp`, which has the same fault with the second bytes, and code that looks for `\` byte by byte in a Shift-JIS path.
