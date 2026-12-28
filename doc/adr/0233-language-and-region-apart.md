# ADR-0233: Language and region are separate settings

- **Status:** Accepted (2026-12-26)
- **Date:** 2026-12-26
- **Deciders:** the maintainer (that a region is not a language, and that users set every aspect themselves, as with POSIX), with Claude (the choices below)
- **Amends:** ADR-0016 (country and code page from the host's locale), ADR-0204 (System Setup), ADR-0225 (the settings' table)
- **Sources:**
  - IBM's *Unicode Programming Reference* (Toolkit 4.5), [`UniCreateLocaleObject`](https://www.os2.kr/komh/os2books/os2tk45/uniapi.htm): OS/2's locale variables, their order, and an example of `LANG=de_DE` with `LC_MONETARY=en_US`.
  - EDM/2, [`SET LANG`](https://www.edm2.com/index.php/LANG) in CONFIG.SYS: names such as `ja_JP`; "Legacy applications can still use the COUNTRY settings."
  - IBM VisualAge C++, [Locale Implementation](https://komh.github.io/os2books/dbcs/xprmos2/016_L3_LocaleImplementation.html): `SET LANG=en_us` with `SET LC_TIME=de_de`.
  - POSIX.1-2024, [8.2 Internationalization Variables](https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap08.html).
  - Unicode's CLDR (Unicode-3.0) for number separators and the place of the currency symbol.

## Context

Somebody from Taiwan who lives and works in Japan pays in yen, writes dates as Japan does, and reads messages in Taiwanese Mandarin. Warpine cannot be told so:

- **One value decides all.**
  `Os2Locale` takes the first of the host's `LC_ALL`, `LC_CTYPE` and `LANG`, and derives the country, the formats of dates, times and money, and the code page from it.
  A host that has `LC_TIME` and `LC_MONETARY` set for Japan is not heard.
- **A country brings a code page.** `--country 81` alone also starts programs in code page 932, where most Traditional Chinese text cannot be written.
- **The yen sign is a byte of code page 437** (0x9D), whatever code page the program has. In 932 and 950 that byte is the first half of a character, so the text after it is spoiled.
- **The host's number separators do not arrive.** `localeconv()` is read, but nothing calls `setlocale` first, so it probably always answers for the C locale.
- **Han characters** have regional shapes. A UTF-8 program gets the Japanese ones, for Chinese text too, as only the code page is looked at.

OS/2 had the answer itself. Its Unicode API reads `LANG`, `LC_ALL` and six categories from the environment, the same names in the same order as POSIX, and `COUNTRY=` stayed for older programs.

## Decision

### 1. Six aspects, each with a locale of its own

POSIX's categories, which are also IBM's. A value is a locale's name, `zh_TW` or `ja_JP`.

| Aspect | Category | What follows it now |
|---|---|---|
| Messages | `LC_MESSAGES` | nothing yet; translated texts (rounds seventy-three b and c) |
| Characters | `LC_CTYPE` | the code page, the shapes of Han characters |
| Sorting | `LC_COLLATE` | nothing yet; LIBUNI (rounds seventy-two b and seventy-three) |
| Dates and times | `LC_TIME` | order and separators of the date, 12 or 24 hours |
| Money | `LC_MONETARY` | the currency, its symbol's place, its decimals |
| Numbers | `LC_NUMERIC` | the decimal, thousands and list separators |

### 2. Two choices fill the six

- The **language** fills messages, characters and sorting.
- The **region** fills dates and times, money and numbers. It is what OS/2 calls the country.
- Any aspect can be set alone, and then follows neither.

A user who chooses two things gets a whole that fits; one who needs more has all of it.

### 3. Where they are set

For each aspect the first source that says something about it wins. Within a source, the aspect's own value comes before the choice that fills it.

1. **Warpine's settings** (command line, variable, `settings.toml`, in ADR-0225's order):
   - new rows `locale.language`, `locale.time`, `locale.money`, `locale.numbers` and `locale.sorting`;
   - `locale.country` is the region. Beside the OS/2 number it takes the two letters of ISO 3166 (`81` or `JP`), as the numbers do not tell every country apart;
   - `locale.codepage` stays, and beats what the characters' locale would give.
2. **`C:\CONFIG.SYS`:** `SET LC_ALL=`, `SET LC_…=`, then `COUNTRY=` for the region's aspects, then `SET LANG=`; `CODEPAGE=` for the code page.
3. **The host:** `LC_ALL`, `LC_…`, `LANG`, each aspect from its own category. An empty value counts as none, as POSIX says.
4. The United States and code page 437, as now.

The region of a host is `LC_MONETARY`'s territory. People set `LC_TIME` to a foreign or neutral locale to get ISO dates; the money is where they live.

**The code page follows the language, not the country.** `--country 81` alone changes the formats and leaves the code page. This is a change for who relied on it; `--language ja_JP` or `--codepage 932` says what is meant.

### 4. What programs see

- **`DosQueryCtryInfo`:** the country code is the region's, and each format comes from its own aspect.
- **The currency** is kept as text and written in the code page that is asked for. Where that has no such sign, the ISO 4217 code stands in (`JPY`).
- **Formats come from a table of Warpine's own,** the number separators included. `localeconv()` goes, with its `unsafe` blocks, so every host gives the same answer.
- **The environment** a program starts with has `LANG`, and each `LC_…` that differs from it, as decided above.
  Ported C programs and LIBUNI then find what they look for. The names are Warpine's own, checked ones: nothing of the host's environment is copied (ADR-0066).
- **Han shapes** follow the code page where that tells the language (932, 936, 949, 950 and their relatives), else the characters' locale. Japanese shapes stay the default for other languages.

### 5. Running programs

- System Setup gives the session its new values by a new call, `WrpSetSessionLocale`, all in one, so that no program sees half of a change. A package may not call it, as with `WrpSetSessionCountry`, which stays and sets the region.
- The desktop protocol carries all aspects instead of a country (version 45), and so does the session's record (ADR-0224). `org.warpine.Settings` signals `LocaleChanged` beside `CountryChanged`.
- A running program gets the new formats of dates, money and numbers. Its language, code page and environment stay as it started: its texts are in memory already.
- `WrpQueryLocale` tells any program an aspect's locale as it is now.

### 6. System Setup

The *Country* page becomes *Language and region*: two lists by name, a line that shows a date, a time, a number and an amount as they will look, and the single aspects behind a button. It writes the lines of CONFIG.SYS named above.

### 7. What stays separate

Input methods, the keyboard and the time zone follow neither. A choice for a single program, and a list of languages in order of preference, come with round seventy-three b; `locale.language` takes one name until then.

**Twelve factors:** the locale is configuration, kept in the environment, as separate variables and not as one bundle ([config](https://12factor.net/config)).

**Warpine's own (unverified):**
which aspects a language and a region fill, the order between `COUNTRY=` and `LANG`, the host's region from `LC_MONETARY`, the two calls, the currency's stand-in, and the table of formats where IBM's own values are not public.

## Alternatives not taken

- **One locale with a region key** (`zh-TW-u-rg-jpzzzz`, Unicode's): two choices in one name, but not a third, and unknown to OS/2 programs. LIBUNI may use it inside.
- **Only a language and a region:** simpler, but the maintainer asked for every aspect, and hosts already have them.
- **The code page from the country, as now:** it is the mistake this record is about.
- **The user profile's `PM_National`** as the place: Warpine has none of it today, and programs in packages and text programs would not see it. It can be filled from the aspects later.
- **ICU4X now, for the formats:** LIBUNI needs it and decides about it (round seventy-two b). The few values here fit a small table.

## Consequences

- A host whose locale variables differ from each other gives other formats, or another code page, than before. So does `--country` alone. The changelog says so.
- Programs that choose their language by the country code go on doing so: with region Japan they speak Japanese. Warpine cannot know what they would do.
- Tests pin a language beside the country and the code page.
- Two places name a region: `COUNTRY=` for OS/2 programs and `LC_…` for newer ones. System Setup writes both from one choice.

## Steps

1. The six aspects, their sources and the settings' rows; the table of formats; `DosQueryCtryInfo` and the currency.
2. The environment, the code page and the Han shapes.
3. Running programs: the two calls, the protocol, the record, the signal; a sample at both widths, with messages in Taiwanese Mandarin and Japan's dates and yen.
4. System Setup's page.

## Addendum 2026-12-26: as built (round seventy-two)

- **A third call:** `WrpQueryLocaleInfo` gives the `COUNTRYINFO` a choice would bring, before it is saved. System Setup's preview needs it, and so has no table of formats of its own.
- **What the session says stands in CONFIG.SYS's place,** after Warpine's settings and before the host. System Setup saves the same choice there, so a choice taken back does not return from the file read at a program's start.
- **CONFIG.SYS gets an `LC_…` line only for an aspect that differs** from its region's or its language's, and for the formats of a region whose country code belongs to another first (Argentina and Mexico are both 3).
  `CODEPAGE=` is written only when the user names one: a code page kept from before would beat the new language's.
- **The page is called *Language*,** as a tab has little room; `CONFIG /PAGE COUNTRY` still opens it. A region is listed once, its formats in the language most spoken there.
- **A language in the settings decides the code page too,** so `WrpQueryHostLocale` reports both.
- **Sorting** is told to programs (`LC_COLLATE`, `WrpQueryLocale`) and changes nothing in `DosQueryCollate`, which has one table.
- **Programs that `WinStartApp` starts take the locale of that moment** (the Workplace Shell's, so a language chosen in System Setup shows in the next program opened); `DosExecPgm`'s children inherit the environment, as IBM documents.
  An environment somebody changed is left alone.
- **Dates and clocks are CLDR's too,** after the review; the departures are in the manual's *Locale*.
- **Some formats changed** where CLDR and Warpine's guesses differed: the euro in Bulgaria, for one.

Tests:
`settings::locale_names`, `loader::locale`, `loader::locale_formats` (unit);
`a_language_and_a_region_reach_a_program_apart`, `a_program_speaks_one_language_and_counts_in_another_region`, `locale_test_runs_as_a_we_program`, `gui_pm_xcountry_test_running_programs_follow_the_sessions_country`, `system_setup_built_by_…_shows_and_saves_settings`;
the fuzz targets `host_settings`, `config_sys`, `desktop_proto` and `desktop_state`.
