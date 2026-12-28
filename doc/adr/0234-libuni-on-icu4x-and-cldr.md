# ADR-0234: LIBUNI on ICU4X, with CLDR's texts

- **Status:** Accepted (2026-12-26)
- **Date:** 2026-12-26
- **Deciders:**
  the maintainer (ICU4X as the base; the locales of Warpine's country settings, in any mix of language and region), with Claude (the choices below, by the maintainer's word that open questions of the plan follow the recommendation)
- **Builds on:** ADR-0233 (six aspects, each with a locale), ADR-0213 (pointers at the program's width)
- **Sources:**
  - IBM's *Unicode Programming Reference* (Toolkit 4.5): [the calls, items and structures](https://www.os2.kr/komh/os2books/os2tk45/uniapi.htm).
  - Open Watcom's `unidef.h`, `ulsitem.h`, `ulserrno.h` (constants) and `libuls.lib` (ordinals).
  - [ICU4X](https://github.com/unicode-org/icu4x) 2.4 and [CLDR 49.1](https://github.com/unicode-org/cldr-json), both Unicode-3.0.

## Context

LIBUNI.DLL is the locale half of Warp 4's Universal Language Support: 78 exports, none of them in Warpine. UCONV, the conversion half, is there.
A program needs LIBUNI to use what ADR-0233 decides for it: the names of months, the letters of any script, sorting that fits the language.

It needs two kinds of data: Unicode's (what a character is, its other case, its place in the order) and the locales' (names, formats).

## Decision

### 1. ICU4X for Unicode, a table from CLDR for the locales' texts

- **ICU4X's component crates**, not the `icu` crate: `icu_properties`, `icu_casemap` and `icu_normalizer` now, `icu_collator` in round seventy-three.
  They are plain Rust in the host's process, with their data built in, so every host gives the same answers.
  Pinned exactly, as other libraries that see a guest's data are.
- **The locales' texts** (names of days, months, languages and countries, yes and no, long dates) come from a table that `gen_locales` writes from CLDR's JSON files.
  `vendor/setup_cldr.sh` fetches those at a pinned version and digest; the table is committed, as `gen_gl`'s are.
  ICU4X has the names of languages and countries only in its experimental crate, with 54 MB of data for every locale there is, and no `strftime`.
- **Separators, currencies and the order of short dates** are those of `locale_formats.rs` (ADR-0233), so that LIBUNI and `DosQueryCtryInfo` never tell a program two things.

### 2. Which locales there are

- Every language and every territory of ADR-0233's table, **in any mix**: `zh_TW`, `ja_JP`, and `en_JP`. A language that is not spoken in the territory gives the texts, the territory the numbers and the money.
- **Names** are taken as `LocaleName` reads them: `ja_JP`, `ja_JP.UTF-8`, `ja`, `zh-Hant-TW`, in either case. They are given back as `ja_JP`. `UNIV` is the locale without a language or a region; `C` and `POSIX` are other names for it.
- A language or a territory Warpine has no texts for is `ULS_UNSUPPORTED`, and a name that is none is `ULS_INVALID`.

### 3. A locale object holds six locales

- One for each category. A name fills all six.
  An **empty name** takes the program's environment, each category from `LC_ALL`, its own variable, then `LANG`, as IBM and POSIX say.
  What nobody says is the session's (ADR-0233).
  An environment that names a territory Warpine does not know gets the language's main one, as everywhere else in Warpine.
- The **name of all categories** (`LC_ALL`) is the one name where they agree, else the six with a space between, in the order of the categories' numbers. `UniCreateLocaleObject` reads that back.
- A **token** is the four letters of language and territory in four octets. It needs no table, and is never 0 but for `UNIV`.
- Objects are **handles**, as UCONV's are, not addresses: a program cannot forge one into Warpine's memory. A NULL object is `UNIV`'s behaviour.

### 4. Items

- An item follows its category: names of months follow `LC_TIME`, the currency `LC_MONETARY`, yes and no `LC_MESSAGES`, the code page `LC_CTYPE`.
- The formats of dates and times are `strftime`'s, which `UniStrftime` takes. The three Windows ones (`LOCI_w…`) and Java's (`LOCI_j…`) are in those systems' own letters.
- An item Warpine has nothing for (an EBCDIC code page, a keyboard to set) is an empty string or 0, and succeeds. A number that is no item is `ULS_INVALID`.

### 5. Characters

- Every attribute is **worked out from Unicode's properties** by one function, and kept as `UNICTYPE`s in one table.
  `UniQueryCharType`, `UniQueryCharTypeTable`, `UniQueryStringType`, the attribute objects and the twelve `UniQuery…` calls all read it, so they agree.
- `digit` is 0 to 9 alone, as IBM says; `number` is a decimal digit of any script.
- **A `UniChar` is 16 bits.** Half of a surrogate pair has no attributes. The calls for strings map whole pairs.
- **Case changes one character into one.** `UniStrupr` works in place, so ß stays ß. `UniTransUpper` and the transforms `upper` and `lower` know Turkish's i; the calls without a locale do not.
- `compose` and `decompose` are Unicode's NFC and NFD. The three Japanese transforms are Warpine's own mapping, over Unicode's compatibility forms for half-width letters.

### 6. Both widths, one handler

- A call takes its arguments as 64-bit words and a width, and reaches memory through `GuestPtr`s, as OpenGL's do (ADR-0217). There is one table of calls, and no copy below 4 GB.
- **What a call allocates** for the program (an item, a name, a `UniLconv`) is Warpine's memory in the program, recorded, and freed by `UniFreeMem` and `UniFreeLocaleInfo` only.
  Any other address is `ULS_BADOBJ`. In WE, `UniLconv` has 64-bit pointers.
- A string is read a page at a time to its NUL, at most 16 million characters. One that cannot be read gives the call's failure value, where OS/2 would end the program.

### 7. What comes when

- **This round:** locale objects and items, character types, case, transforms, and the plain string calls (`UniStrcpy` and its like): 61 calls.
- **Round seventy-three:** `UniStrftime`, `UniStrptime`, `UniStrfmon`, `UniStrtod`, `UniStrtol`, `UniStrtoul`, `UniStrcoll`, `UniStrxfrm`, the four calls for a user's own locales, and `<locale.h>`: 12 calls.
- **Not at all:** `UniMakeKey`, `UniGetOverride`, `UniGetColval`, `UniProcessUconv` and `Locale`. No public source says what they do.

**Twelve factors:**
the libraries are declared and pinned, nothing is taken from the host's ICU or C library ([dependencies](https://12factor.net/dependencies)); the locale is read from the environment ([config](https://12factor.net/config)).

**Warpine's own (unverified):**
the form of tokens and of the name of all categories, the category of each item, `UNIV`'s values, items without a value, which characters have which attribute where IBM gives only a name, the numeric value of characters other than digits, and CLDR's texts where Warp's locale files had others.

## Alternatives not taken

- **ICU4C:** complete, but a C++ library in the process that guards the guest, reached through `unsafe`, and either the host's version or a large one to build.
- **The host's C library** (`newlocale`, `strftime_l`): only the locales a host has installed, and different answers on each.
- **ICU4X's `icu_datetime` for the names of months:** it has them, but not those of countries, so the table would be needed all the same, and two sources could disagree in version.
- **Reading CLDR's JSON at run time:** files to ship and to parse, for texts that never change between releases.
- **LIBUNI as a DLL inside the guest,** with the string calls in guest code: quicker for short strings, but built twice, for both widths, and its data would be in every program's memory.

## Consequences

- Warpine's binary grows by ICU4X's data and the table, as measured in the addendum.
- A new version of Unicode or CLDR is an update of the crates and of the pin, with the tests saying what changed.
- `UniStrlen` and its like cost a call into the host each. A program that calls them in an inner loop is slower than on OS/2.
- Two copies of CLDR's version exist: the table's, and the one ICU4X's data was made from. Only sorting and case use the latter.

## Steps

1. The crates; what a character is (`src/uls/chars.rs`), its case and the transforms.
2. `gen_locales`, the pinned download and the table; locales and their items (`src/uls/`), without the guest.
3. The module: ordinals, the calls at both widths, the memory they give.
4. The SDK's headers, a sample at both widths, a fuzz target.

## Addendum 2026-12-26: as built in round seventy-two b

The 61 calls are there at both widths, with `<unidef.h>`, `samples/uni_test` (42 checks, the same source for Open Watcom, GCC and clang) and the fuzz target `uls_text`.
The steps came in another order: the module with the characters first, since Warpine's lint refuses code nobody calls, then the locales.

**What the building decided** (Warpine's own, unverified, where IBM's text is silent):

- **A NULL locale object** is `UNIV` in every call but `UniQueryLocaleObject`, which IBM has answer for the environment's locale.
- **Names in `zh`:**
  `UniQueryLanguageName` and `UniQueryCountryName` take two letters, which do not say whether the traditional or the simplified characters are meant.
  When the reader's own `LC_MESSAGES` is in that language, its form is used; without this rule, somebody from Taiwan would read the names in simplified characters.
  A whole name (`zh_TW`) is taken, too.
- **Days and months** are named as they stand alone:
  `sunnuntai` and `styczeń`, not `sunnuntaina` ("on Sunday") and `stycznia` ("of January"), which CLDR has for the inside of a date. IBM says "Name of month 1".
  `UniStrftime` will need the other form too, for the languages where the two differ.
- **A 32-bit program that calls one of the 12 calls** still to come gets `ULS_NOTIMPLEMENTED`, or 0 where the call gives a count or a pointer, and a warning is logged.
- **Hong Kong and Macao** have CLDR's short names.
- **The country of a locale object** (`LOCI_sCountryID`, `LOCI_iCountry`) is where its money is, as ADR-0233 has it for the user's region; its language is `LC_MESSAGES`'.
- **Clocks** are `COUNTRYINFO`'s in all three notations, not CLDR's, so that they agree. Only the dates in words are CLDR's.
- **Empty or 0:** Windows' locale number and abbreviation, eras and the alternate formats, a month 13, keyboards, sorting tables, resources, the Macintosh and EBCDIC code pages.
- **`unidef.h` is not part of `os2.h`:** it takes the names `LANG` and `LC_ALL` for other numbers than the C library's.

**What it costs:** the release binary went from 58,198,696 to 59,180,584 bytes, 959 KB more.

**Left for round seventy-three:** the 12 calls of decision 7, and `<locale.h>`.
