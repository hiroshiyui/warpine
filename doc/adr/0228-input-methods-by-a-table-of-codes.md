# ADR-0228: Input methods by a table of codes, Cangjie and Array first

- **Status:** Accepted (2026-12-24, asked for by the maintainer)
- **Date:** 2026-12-24
- **Deciders:** the maintainer, with Claude.
- **Extends:** ADR-0215 (input methods; its stage 6, engines with a dictionary), ADR-0175 (licences, judged file by file)
- **Sources:**
  the inventor's [specification of Array 30](https://github.com/gontera/array30/tree/master/array30_spec) and its [supplement of 2026](https://github.com/gontera/array30/blob/master/array30_spec/ar30supplement2026.md); OpenVanilla's [description of `.cin` files](https://github.com/openvanilla/openvanilla/blob/master/CinHowTo.markdown); OpenVanilla's tables, below.

## Context

The maintainer asks for Cangjie (third and fifth generation) and Array (30 and 40 keys). These input methods, and many others, are a table:
a code of a few keys stands for one or more characters. They need no language model, so one small engine serves them all.

Tables have been passed around as `.cin` files since xcin, so a user of a rarer method often has one already.

## Decision

1. **One engine, a package for each table.** `apps/tableinput` is one engine (Rust, a WE DLL) that reads `TABLE.CIN` beside it.
   Cangjie 3 and Array 30 are two packages of it, so a user installs what they type with, and the engine that runs holds one table.
   An engine is granted nothing (ADR-0215), so it cannot read a table from a drive: `make own-package TABLE=...` packs a user's own.
2. **The format is `.cin`,** as others write it, in UTF-8. What the engine does not know is left out, not refused. Two more directives are read:
   `%quickkey` for what a code offers before it is ended (Array's short codes) and `%prompt` for the mode indicator.
3. **It behaves as Array's inventor specifies,** which suits Cangjie too:
   - the characters of the code so far are listed while typing, and a selection key takes one at once;
   - Space ends the code: one character is typed, several are listed, and a code that stands for nothing is given up. Space again takes the only page's chosen one, or turns the page;
   - typing on takes the chosen one first;
   - `?` stands for one key; `*` for some keys, or before others for any order; where a table has codes of these signs, as many of OpenVanilla's have, they are keys like others;
   - a key of `%endkey` that ends no code with what is composed takes the chosen one of what that stands for and is then typed itself, as a comma after a character;
   - at most 4096 characters are found; Warpine is told of the whole pages around the chosen one, 256 at most.
   - Shift+Space changes to full-width characters and back.
4. **The engine names its selection keys.** The desktop numbered candidates 1 to 9, nine to a page.
   Array 30 takes ten by `1` to `0`, and in some tables the digits are part of the codes, so other keys choose.
   An answer now carries its keys (engine protocol 3, desktop protocol 42): they label the candidates, and there are as many to a page, at most ten.
   An engine that names none gets `1` to `9`.
5. **The tables come from OpenVanilla only** (the maintainer's decision, 2026-12-24:
   no other source whose origin cannot be made certain), made from a pinned commit of its [`DataTables`](https://github.com/openvanilla/openvanilla/tree/master/DataTables) by `apps/tableinput/tables/make_tables.py` and committed.
   OpenVanilla's own licence (MIT) sends the reader to each table for that table's:

   | Table | OpenVanilla's file | Licence |
   |---|---|---|
   | Cangjie 3 | `tcj.cin` (Chao Wei-Lun, 1999) | GPL, stated in the file without a version |
   | Array 30 | `array30.cin`, `array-shortcode.cin` | the inventor's statement; since the addendum his public licence |
   | Cangjie 5 | `cj5.cin` | none stated, so it is not passed on; `make own-package` makes a user's own package of it *(since 2026-12-27 a package, from its inventor's own table: the addendum)* |

   **The inventor's statement** ([kept in the wiki of the tables' editor](https://github.com/gontera/array30/wiki)) gives "the method itself and its code tables" for free to the makers of Chinese systems, for any of them, with no contract, fee or notice, and has him answer for the right to do so.
   OpenVanilla's `lookup-array30.cin`, an earlier release by the same editor, says it is as public as the originals, or under the GPL 2 or later.
   The present release states no licence itself; its head names the editor's site and wiki, where the statement is.
   That the statement covers the editor's tables, which are made from the inventor's, is Warpine's reading.
   It is what sets this table apart from `cj5.cin` and `array40.cin`, for which there is no statement at all.

**Twelve factors:** one codebase with many builds, each an executable and its data ([build, release, run](https://12factor.net/build-release-run)); which one runs is the configuration's ([config](https://12factor.net/config)).

## Not taken

- **Array with 40 keys** (OpenVanilla's `array40.cin`): its file names no licence, so it was dropped completely (the maintainer's decision, 2026-12-24).
- **Array's list of 60,000 phrases:** given for the writing of Array input methods only, which the GPL does not allow as a condition.
- OpenVanilla's `cj.cin` and `cj-ext.cin` (no licence stated), `dayi3` ("free to download and use"), the Hakka tables (no commercial use) and Jyutping.
- Array 30's ideographs beyond the basic plane: few fonts have them, and they would triple the table.

## Consequences

- Traditional and Simplified Chinese can be typed without the host.
- The engine of round 60 (Bopomofo) finds ten candidates to a page and its own selection keys ready.
- Space looks up the ended code, so in Array it may type another character than the short code chosen in the list; Enter types that one.
- Where all ten short-code places of a code are empty (`hg`), the list shows what the code stands for, not ten empty places as the specification has it. Its number may then belong to a longer code: `hg1` is a page of symbols.
- A program that lists the candidates itself (OS2IM) is not told the engine's selection keys: `<os2im.h>` has no place for them.
- The left and the right Shift are not told apart, so in Array 30 `?` and `*` always ask. The specification allows that where a system cannot tell them.
- No sound tells a wrong code or a choice to make, as the specification wishes: an engine has no sound.
- The table is read by the engine in its own guest and sandbox, not by Warpine, so it has no fuzz target; a unit test feeds it files cut anywhere.

**Warpine's own (unverified):** the selection keys in the engine's answer; that a composition shows a table's key names; that a code of no character is given up for Cangjie too; the mode's names.

Tests:
`input::sdk_tests::` (the format, Cangjie's table, OpenVanilla's way of writing the fifth generation's, Array 30 by its specification's own examples, a table whose digits are keys), `gui::desktop_server::overlays::`, `the_table_engine_types_by_the_table_of_its_package` (both packages installed, a user's own, a table without a code).

## Addendum 2026-12-25: Array's public licence

The maintainer pointed to the [Array Input Method Public License](https://array.com.tw/company/array_license.pdf) of the inventor (issued 2010-11-24, revised 2011-12-20 and 2013-07-05; read 2026-12-25).
It covers "all mapping tables and related information for Array Input Method", with the right to make derivative works and to sublicense, and states that no patents exist or will be claimed.
So it no longer rests on Warpine's reading of the earlier statement that Array 30's table may be passed on.
Its condition (who offers a warranty holds the licensor harmless) is one GPL 3 allows (section 7f).

It covers the table of Array with 40 keys by the same words, so the maintainer has it back (2026-12-25): people still type by it.
`org.warpine.array40` is OpenVanilla's `array40.cin` (0.15, by the editor of the 30-key table, made from the inventor's own Windows release), the characters of Big-5.
The digits are keys of its codes, so the signs `'` `[` `]` `-` `=` `"` `{` `}` `_` choose, and end the code of a page of signs, as its file says.
The engine needed no change.

The 30-key table's own home is [gontera/array30](https://github.com/gontera/array30), kept up to date by its long-term maintainer (老刀).
OpenVanilla has its files: both were compared on 2026-12-25 and are the same, v2026-1.11. A later version may be taken from there.

The list of 60,000 phrases stays out: its home gives it "for the development of Array input methods", which is narrower than the licence.

Test: `input::sdk_tests::array_with_40_keys_chooses_by_signs`.

## Addendum 2026-12-27: Cangjie's fifth generation, from its inventor's site

The maintainer pointed out that Chu Bong-Foo gave up the patent for Cangjie in 1982 ([Wikipedia](https://en.wikipedia.org/wiki/Cangjie_input_method)), and to the table his studio offers for Linux ([the page](http://cbflabs.com/index.php?id=135), [`linuxcjbig5.zip`](http://cbflabs.com/upfile/135/linuxcjbig5.zip), 2002, "supplied by Mr.
Chu"; both read 2026-12-27).

**Decision (the maintainer's):** `org.warpine.cangjie5` is that table, the second exception to OpenVanilla as the only source: its origin is certain. `make_tables.py` takes the archive by its SHA-256.

**What it rests on,** so that a later reader can judge it anew:

- The method is free for all: its patent was given up.
- The table is a work of its own, and the archive names no licence. Its head says 「此源碼表完整放出，以方便個人修改」, "this source table is released in full, to make it easy for people to modify".
- The foot of every page of the site says 「本站之資料、著作歡迎網友註明出處後轉載，但嚴禁以商業行為牟利」:
  material and works of this site may be copied with the source named, commercial gain is strictly forbidden.
  A table under that condition could not be passed on under the GPL. The maintainer reads it as being about the web pages, not about the table.
- If that reading should turn out wrong, the package goes and nothing else changes. A table of the fifth generation under the MIT licence exists:
  [Jackchows/Cangjie5](https://github.com/Jackchows/Cangjie5), revised by users of Cangjie, with codes that differ in places.

**Made from it:** 14,843 codes, the characters of Big-5. The file is in Big-5 with ETEN's radicals and signs.
139 codes of characters in the studio's own fonts, which have no Unicode, are left out, and so is the code of the full-width space, which the format cannot tell from a gap.
The engine needed no change.

Test: `input::sdk_tests::cangjie_5_differs_where_its_inventor_changed_it`; `the_table_engine_types_by_the_table_of_its_package` types by the package.
