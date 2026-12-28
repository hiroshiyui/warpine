# ADR-0236: Programs in the user's languages

- **Status:** Accepted (2026-12-26)
- **Date:** 2026-12-26
- **Deciders:**
  the maintainer (programs in several languages, for WE and where possible for 32-bit programs; an ordered list of languages; the test case below), with Claude (the choices below, by the plan's rule that open questions follow the recommendation)
- **Builds on:** ADR-0233 (six aspects, each with a locale), ADR-0184 (UTF-8 for programs that opt in), ADR-0099 (`os2rc`), ADR-0105 (message files), ADR-0165 (packages)
- **Sources:**
  - GNU gettext's manual, [The LANGUAGE variable](https://www.gnu.org/software/gettext/manual/html_node/The-LANGUAGE-variable.html): a priority list of languages, a `:` between two.
  - [RFC 4647](https://www.rfc-editor.org/rfc/rfc4647) (matching language tags), 3.4 *Lookup*: from the exact name to the shorter one.
  - POSIX.1-2024, [8.2 Internationalization Variables](https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap08.html).

## Context

A Taiwanese worker in Japan reads Taiwanese Mandarin best, then Japanese, then American English.
Since ADR-0233 their dates and yen are right, but programs have one language each, the one their author built in.
A program that is translated has no common place for its texts, and nobody can tell it a second choice.

Most of a PM program's texts are resources (strings, menus, dialogs), and many text programs have theirs in message files.
Warpine hands both out, so it can hand out another language's, without the program knowing. That works for old programs too.

## Decision

### 1. The languages are a list, in order

- **`LANGUAGE`** holds it: `zh_TW:ja_JP:en_US`, at most eight, as gettext has it. Its place is where the other locale variables are:
  the setting `locale.language` takes such a list, `SET LANGUAGE=` stands in CONFIG.SYS, the host's variable is read, `WrpSetSessionLocale` takes it, and a program finds it in its environment, where ported programs look for it.
- **The first one is the message language** of ADR-0233 and fills what a language fills there (characters, sorting). The list adds only what comes after it.
- **On the host** `LANGUAGE` beats `LC_ALL`, `LC_MESSAGES` and `LANG` for messages, unless that locale is C: gettext's rule, on which hosts rely.
- **In CONFIG.SYS and in a program's environment** the message locale comes first and the rest of `LANGUAGE` after it. So `SET LANG=en_US` in a command window is enough to get English there.

### 2. A program's languages are those of its environment, as it starts

- **For one program otherwise:** its environment says so.
  `SET LANG=ja_JP` before starting it, `warpine --language ja program.exe` for one run, or, kept for good, its object in the Workplace Shell:
  the *Program* page has a *Language* field, which is the object's `SET LANGUAGE=` (IBM's setup string `SET`).
- **The code page follows** the language chosen for one program, as it follows the user's (ADR-0233): Japanese for a 32-bit program brings 932. A code page set in Warpine's settings, or a program that opted in to UTF-8, keeps its own.

### 3. Translations are files beside the program

```
APP.EXE                  the program, its own texts inside
LANG\OWN                 the language of those texts: "ja" (without the file: "en")
LANG\zh_TW\APP.RES       string tables, menus, dialogs, in Taiwanese Mandarin
LANG\ja\APP.RES
LANG\ja\APP.MSG          its message file, in Japanese
```

- **The same in a package** (`.WAP`), beside the program there, and for a DLL, beside the DLL.
- **`.RES`** is what `os2rc` and Open Watcom's resource compiler write from a script: a file of data without code. **`.MSG`** is `os2msg`'s. No new format, and translators need no linker.
- **A folder's name** is looked for from the exact locale to the language alone: `ja_JP`, then `ja`. Chinese has two scripts, so a reader of `zh_HK` or `zh_MO` gets `zh_TW`, and never `zh` alone, which is Simplified Chinese.
- **`LANG\OWN` is needed for an honest list.** A reader who prefers English to Japanese must get an English program's own texts, though it has a Japanese translation. English is assumed, as most programs are in it.

### 4. Each text falls back alone

For each text the user's languages are gone through in order. The first that has it wins; the language of the program's own texts ends the search, and so does the list's end.

- **A string or message** is a text of its own. One that is missing or empty is not translated.
- **A menu or a dialog** is one text: its parts are laid out together, and half a menu in another language helps nobody.
  It is taken only when it has the same items, by their ids, as the program's own.
  A translation older than the program is passed over, so that no item goes missing.
- **Accelerator tables** go with the menus that show their keys, and are taken when they have the same commands.
- **Other resources** in such a file are ignored: icons, `RCDATA` and Warpine's own flags belong to the program.
- **A text the program's code page cannot write** counts as missing. In code page 950, a Japanese text whose characters Big5 lacks gives way to the English one, instead of showing question marks. A UTF-8 program gets every text.

### 5. Where Warpine does it

- As a module is loaded, its translations are read, put together and laid into memory of their own.
  `WinLoadString`, `WinLoadMenu`, `WinLoadDlg`, `WinCreateStdWindow`, `DosGetResource` and the others then find them as they find the program's.
  One handler serves both widths.
- **When a program changes its code page** (`DosSetProcessCp`), its texts are put together again for the new one. What it got before stays where it is.
- **`DosGetMessage`** looks for the message file's translation beside the program, by the name of the file, whether the program has its own bound in or on a drive.
- **The files are untrusted input.** They are read through the program's drives, with limits on size and number, by a parser with a fuzz target. They can change what a program shows, not what it runs.

### 6. A call for texts inside a program's code

`WrpQueryLanguages(PCSZ pszOffered, PSZ pszLanguages, ULONG cb)` (WARPINE.60): the program's languages, best first, `:` between two.
With `pszOffered`, a list of what the program has, it gives those of them that suit the user, in the user's order, by the matching of decision 3, so that programs need no matching of their own.

### 7. New WE programs are in UTF-8

The SDK's new sample links its WE program with `--utf8`, and the developer guide says to do so for every new one: only then can a program show Chinese, Japanese and German at once. Existing programs keep their code page.

### 8. System Setup

The *Language* page has a second and a third language beside the first. More of them, set by hand in CONFIG.SYS, are kept.

**Twelve factors:** the list is configuration, in the environment, and a program's own choice is its environment too ([config](https://12factor.net/config)).

**Warpine's own (unverified):** all of it but the names and the resource and message formats: the `LANG` folder and `OWN`, the fallback of each text, the check of items, the call, the code page that follows a program's own language.

## Alternatives not taken

- **Language DLLs,** as many OS/2 programs have: a DLL must be asked for by the program, needs a linker, and is code.
- **gettext's `.mo` files:** the program must call gettext, so old ones gain nothing. A ported program can still bring its own, and finds `LANGUAGE`.
- **Merging menus and dialogs item by item:** mixed languages in one window, in a layout made for neither.
- **Converting texts with `?` for what a code page lacks:** a readable second language is better than an unreadable first one.
- **A list of programs in System Setup** for choices of their own: the program's object is the place OS/2 has for them.
- **Guessing the program's own language** from its country or code page fields: they are 437 or 850 in nearly every program.

## Consequences

- A 32-bit program from the nineties can be translated by somebody who has only the program. Texts in its code, in pictures and in help files stay.
- Han characters are drawn in one regional shape for a whole program (ADR-0233), so a Japanese text in a Chinese program has Chinese shapes.
- A program that asks for a string to compare with it, not to show it, can be broken by a translation. Its translator has to leave that one out.
- Warpine's own texts (round seventy-three c) can use the same list and the same matching.

## Steps

1. The list: settings, CONFIG.SYS, the host, the session, the environment; `WrpQueryLanguages`; the code page of a program with a language of its own.
2. Translated resources, with the fuzz target.
3. Translated message files.
4. System Setup's page and the program object's field.
5. The sample in English, Taiwanese Mandarin and Japanese, at both widths and in a package.

## Addendum 2026-12-26: as built in round seventy-three b

All five steps are done, for 32-bit and WE programs. What the work showed:

- **The test case holds** (`samples/c_lang_test`).
  For a reader of Mandarin, Japanese and English the greeting is Mandarin, the goodbye, which nobody translated, Japanese, and the version English.
  The menu is Japanese, since the Mandarin one lacks an item the program got later.
- **The code page shows.** The message 続けますか cannot be written in Big5: the 32-bit program, in code page 950, asks in English, and the WE one, in UTF-8, in Japanese.
- **An old program:** a second test gives an Open Watcom program Japanese strings from outside.
- **What was put together for a code page is kept** until the module is unloaded, also after the program changes the code page, as the program may hold pointers into it. Coming back to a code page uses the same block again.
- **`LANG` outside the drives:** a program started by a host path that no drive holds has its `LANG` folder too, read through the same confined calls as a drive's files.
- **The Shell's setup string** was read only as `SET=NAME=value`; IBM's `SET NAME=value` is read too now, and the *Language* field writes that variable.
- **A DLL's file is `APP.DLL.RES`,** not `APP.RES` as decision 3 has it: a program and its DLL often have one name, and strings are told apart by their ids alone, so one would have shown the other's.
- **Accelerators go with their menu,** the one of their id: they come from the same translation, or are the program's own when the menu is.
- **A translation changes no behaviour:** the styles and attributes of menu items and controls must be the program's too, and an accelerator's kind (command, system command, help). Only layout is free.
- **Twins:** code page 932 has a wave dash, a minus, a double bar, a dash and a yen sign under other characters than some systems type. A text is written with those instead of counting as missing.
- **System Setup shows three languages.** Those after the third are kept in CONFIG.SYS and in what it tells the session.

**Left open:** help files and pictures; parameters given to a program in another code page; REXX's `SysGetMessage`; one regional shape of Han characters for a program; a running program keeps its languages.
