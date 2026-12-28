# ADR-0235: Dates, money and sorting in LIBUNI, and `<locale.h>`

- **Status:** Accepted (2026-12-26)
- **Date:** 2026-12-26
- **Deciders:** the maintainer (the plan's round seventy-three; open questions follow the recommendation), with Claude (the choices below)
- **Builds on:** ADR-0234 (LIBUNI on ICU4X and CLDR), ADR-0233 (six aspects, each with a locale), ADR-0096 (the SDK's C library)
- **Changes:** ADR-0234's decision 7: the four calls for a user's own locales are not built.
- **Sources:**
  - IBM's *Unicode Programming Reference* (Toolkit 4.5): [the calls and their conversions](https://www.os2.kr/komh/os2books/os2tk45/uniapi.htm).
  - POSIX.1-2024:
    [`strftime`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strftime.html), [`strptime`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strptime.html),
    [`strfmon`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strfmon.html), [`localeconv`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/localeconv.html),
    [`setlocale`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/setlocale.html).
  - [ICU4X's collator](https://docs.rs/icu_collator/2.4.1/) (Unicode-3.0).

## Context

LIBUNI tells a program what a locale is like, but does not yet write a date or sort a list by it: 12 calls are missing. A C program cannot ask at all, as the SDK's library knows the C locale only and has no `<locale.h>`.

## Decision

### 1. Dates: `UniStrftime`, `UniStrptime`

- **Every conversion IBM lists**, and POSIX's `%F`, `%G`, `%g`.
  `%c`, `%x` and `%X` are the items `LOCI_sDateTime`, `LOCI_sShortDate` and `LOCI_sTimeFormat`, so that a program that reads the item gets the same text.
  `%r` is `%I:%M:%S%p` everywhere, as IBM has it.
- **A month has two names.**
  `%B` and `%b` are the form inside a date (`5 stycznia`), `%OB` and `%Ob` the one that stands alone (`styczeń`), as POSIX.1-2024 has it.
  `gen_locales` takes both from CLDR. The items stay the form that stands alone.
- **`E` and `O`** change nothing else: there are no eras and no other digits yet.
- **`%Z`** is the name in the program's `TZ`, by `tm_isdst`; without one, nothing.
- **`UniStrptime`** takes either form of a name, short or long, in any case. A year of two digits is 1969 to 2068. When year, month and day are known, it fills in the day of the week and of the year. A field nobody named keeps its value.

### 2. Numbers and money: `UniStrtod`, `UniStrtol`, `UniStrtoul`, `UniStrfmon`

- **`UniStrtod`** takes the locale's decimal sign, and no thousands separators, as C has it. A text without a number is 0, its end the beginning, and success.
- A C `long` is the program's: 64 bits in WE.
- **`UniStrfmon`** is the one call with arguments of any number. Its doubles are read as the format asks for them:
  from the stack of a 32-bit program, from the floating point registers and then the stack of a WE program.
  A format that asks for more than there are reads what lies there, as on OS/2, and never outside the program's memory.
  A text that does not fit is -1, as in POSIX.

### 3. Sorting: `UniStrcoll`, `UniStrxfrm`

- **`icu_collator`**, pinned as the other ICU4X crates are, with CLDR's order for the language of `LC_COLLATE`, at the third level (letters, accents, case).
  `zh_TW` sorts by strokes and `zh_CN` by pinyin. A NULL locale is Unicode's own order.
- **`UniStrxfrm`** gives ICU's sort key, two octets to a `UniChar`.
  No octet of a key is 0, so none is the string's end, and `UniStrcmp` of two keys answers as `UniStrcoll` does. A key is good for one version of Warpine only:
  a program must not store it.

### 4. A user's own locales are not built

`UniMakeUserLocale`, `UniSetUserLocaleItem`, `UniDeleteUserLocale` and `UniCompleteUserLocale` stay `ULS_NOTIMPLEMENTED`.

- `UniSetUserLocaleItem` takes a type (`ULTYPE_UNICODE` in IBM's example) whose numbers no public source has, IBM's Toolkit headers included.
  A program's value could not be told from another's, and without this call the other three are of no use.
- What they were for, a user's own mix of formats, is ADR-0233's: every aspect is chosen alone, for all programs.

### 5. `<locale.h>` in the SDK's C library, on LIBUNI

- **`setlocale` and `localeconv`** as C99 has them, for 32-bit and WE programs. A program begins in the C locale. `setlocale(LC_ALL, "")` takes the user's six locales; a name sets one category or all.
- **What follows the locale:**
  `strftime` (`LC_TIME`), the decimal sign of `printf`, `scanf` and `strtod` (`LC_NUMERIC`), `strcoll` and `strxfrm` (`LC_COLLATE`), `localeconv` (`LC_MONETARY`, `LC_NUMERIC`).
  Texts are in the process' code page.
- **What does not:** `<ctype.h>` and the multibyte functions stay the C locale's. `LC_CTYPE` and `LC_MESSAGES` are kept and given back.
- **The categories have LIBUNI's numbers** (`LC_ALL` -1, `LC_COLLATE` 0 …), which C leaves to the library, so a program that includes both headers cannot mix them up.
- **Only a program that calls `setlocale` links any of it.** The other functions look at one pointer, which is NULL until then.

**Twelve factors:** the collator is declared and pinned ([dependencies](https://12factor.net/dependencies)); a program's locale comes from its environment ([config](https://12factor.net/config)).

**Warpine's own (unverified):**
`UniStrftime` for a field out of its range (`?` for a name), `%Z`'s source, what `UniStrptime` fills in and its two-digit years, `UniStrtod` and its like without a number, `UniStrfmon`'s failure, the form of a sort key.

## Alternatives not taken

- **Own numbers for `ULTYPE_…`:** good for programs built with Warpine's SDK only, which have ADR-0233's settings. A program built with IBM's Toolkit would set the wrong thing and be told it succeeded.
- **The C library's own tables of names:** a second source beside CLDR's, in every program.
- **C's usual numbers for the categories** (`LC_ALL` 0 or 6): `<unidef.h>` redefines them, and the header included last would win without a warning.
- **Sorting by the host's `strcoll_l`:** other answers on every host, and only for the locales it has.

## Consequences

- Warpine's binary grows by the collator's data, as measured in the addendum.
- `printf` writes a decimal comma after `setlocale(LC_ALL, "")` for a German user, as C has it. A program that writes files for other programs keeps `LC_NUMERIC` at `"C"`.

## Steps

1. Dates (`src/uls/dates.rs`), and the months' second form in the table.
2. Numbers and money (`src/uls/numbers.rs`), with arguments of any number at both widths.
3. Sorting (`src/uls/sorting.rs`).
4. The SDK's header, the sample in Chinese, Japanese and German, a fuzz target.
5. `<locale.h>`.

## Addendum 2026-12-26: as built in round seventy-three

Eight calls more, 69 in all, at both widths, and `<locale.h>` with `<clocale>`.
`samples/uni_test` has 64 checks now, in Chinese, Japanese and German; `samples/c_locale_test` 27, and 4 in code page 932, built by GCC and clang for both widths.
The fuzz target `uls_text` takes its text as a format of dates, of money, as a number, and as two texts to sort, whose keys must have the order the texts have.

**What the building decided** (Warpine's own, unverified, where the sources are silent):

- **`UniStrfmon`'s `+`** fails for a locale without signs (`UNIV`), as POSIX has it; without the flag a negative amount gets a `-` there.
- **A sort key's last byte,** when it has no partner, stands before a 0. The C library's `strxfrm` takes the bytes apart again, so its keys are ICU's own.
- **In Japanese** hiragana and katakana of one sound are equal to `UniStrcoll`: CLDR tells them apart at the fourth level only.
- **A run of more than 30 marks** on one letter is cut for sorting, as Unicode's [Stream-Safe Text Format](https://www.unicode.org/reports/tr15/#Stream_Safe_Text_Format) has it:
  the collator's time grows with the square of the run, and a program chooses its length.
- **A day its year does not have** (February 30, day 366 of 2023) is no date to `UniStrptime`. Spaces before a name are skipped, as before a number: IBM's own example needs it.
- **`localeconv`'s currency** where the code page lacks the sign: the wide yen or won sign, else the three letters, as `COUNTRYINFO` has it.
- **A byte that is no character** in the code page is sorted and written by the C library as Unicode's replacement character, so that every text has its place in one order.
- **`%z`** is not in IBM's list. The C library puts in its own before LIBUNI sees the format.
- **The C library's `strftime` in the C locale** lacked eighteen of C99's conversions. They are there now, as a program would otherwise get them only after `setlocale`.
- **A program and each DLL** with the C library in it have a locale each, because each has a copy of the library.
- **The code page** is the one at the last `setlocale`; a program that changes its code page calls it again.

**What it costs:** the release binary went from 59,180,584 to 60,600,424 bytes, 1,386 KB more.

**Left open:** Japan's eras, and the calls of decision 4.
