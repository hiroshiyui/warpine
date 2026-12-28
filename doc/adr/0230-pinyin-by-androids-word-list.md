# ADR-0230: Pinyin by the word list of Android's PinyinIME

## Status

Accepted (2026-12-25)

## Context

ADR-0215 stage 6 asks for Pinyin, the most used way to type Chinese on the mainland. The maintainer chose Android's PinyinIME as its source, on the condition that where the data comes from and its licence are certain.

They are:
the Android Open Source Project publishes the whole project, its word list included, under Apache 2.0 (`MODULE_LICENSE_APACHE2`, and a `NOTICE` over all of it).
GPL-3.0-or-later takes that in (ADR-0175). The list has 65,105 words of one to four characters with their readings and frequencies.
It has not changed since 2014, so newer words are missing.

Its decoder is about 9,400 lines of C++: tables of pointers, made for the memory of a telephone of 2009.

## Decision

1. **The word list is taken, the decoder is not.** `apps/pinyin` is an engine of Warpine's own, about 800 lines of Rust without `unsafe`: a WE DLL and a package like the others.
2. **The list is in the repository**, 1.1 MB of text (`words/words.txt`), made from the original by `words/make_words.py`, which refuses any other file by its SHA-256.
   A line has a reading and its words with their frequencies, so that a change of it can be read. The package has it as it is; the engine reads it at its start.
3. **Conversion:**
   a word costs the logarithm of how rare it is, and the cheapest way through all the letters is offered first; behind it come the words the letters begin with, longer ones first.
   This looks at single words, not at pairs: the list has no figures for those.
   - `'` parts two syllables (`xi'an`); `v` is `ü`.
   - A syllable may be its first letter alone (`srf` for 输入法; `zh`, `ch`, `sh` count as one), at a cost, so that one written out comes first. The last one may be unfinished.
   - At most 4,096 readings are looked at from one place, as short forms can stand for very many.
4. **Keys:**
   Space takes the chosen one, `1` to `9` one of the page; `-` and `=` or PgUp and PgDn turn the page; Enter types the letters as they are; Backspace takes back a choice, then a letter.
   A shorter word taken leaves the other letters waiting. Punctuation is Chinese, but `.` `,` and `:` behind a digit; Shift+Space changes to full-width characters.
   A shortcut goes to the program, and the letters wait on.
5. **Learning:** a word taken although something else came first is near it after the first time and before it after the second.
   How much that takes is measured by the word list alone, so that two words taken in turns do not drive each other up and pull sentences apart.
   A phrase put together of several choices is a word from then on, and comes first.
   Letters that spell a word out keep it before one they only shorten (`hen` stays 很, not 和你). The first offer taken teaches nothing, and nothing is written then.
   At most 4,096 words are kept, in `LEARNED.DAT` (ADR-0227), whose last line tells a file cut short.

**Twelve factors:**
the word list is declared by commit and SHA-256 and carried along, so a build needs nothing else ([dependencies](https://12factor.net/dependencies)); the engine can be ended at any moment ([disposability](https://12factor.net/disposability)).

**Warpine's own (unverified):** all but the word list.

## Alternatives not taken

- **Porting the decoder:** much code with unchecked pointers, in an engine that reads what is typed; what it adds over the word list is mostly its compact dictionary.
- **libpinyin** (GPL 3) and **librime** (BSD): need large libraries, and the open-gram data many use is CC BY-SA 3.0, which GPL 3 does not take in, or states no licence.
- **The list by a script at build time**, as libchewing's data: that is 9 MB; this is 1 MB of text, and the build needs no net.

## Consequences

- Names and words since 2014 are typed character by character once, and learned.
- Without word pairs a long sentence is right less often than with a language model; a shorter word can be taken from the list at any place.
- Traditional characters are in the list only one by one: the package is for Simplified Chinese (`zh-Hans`).
- Not there: fuzzy sounds (`z` for `zh`), double Pinyin (Shuangpin), a cursor within the letters.

Sources: https://android.googlesource.com/platform/packages/inputmethods/PinyinIME at `49aebad1c1cfbbcaa9288ffed5161e79e57c3679` (the word list, and `jni/share/dictbuilder.cpp` for the meaning of its columns), read 2026-12-24.

Tests: `input::sdk_tests::pinyin_*` (the engine's code on the host), `the_pinyin_engine_types_and_learns`, `gui_pm_ime_test_types_pinyin`.
