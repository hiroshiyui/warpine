# ADR-0139: Keyboard layouts

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:** IBM's *Command Reference* (`CMDREF.INF`, read through Warpine's own INF reader, ADR-0132):
  `DEVINFO=KBD,layout,filename` "specifies your keyboard layout and a file named KEYBOARD.DCP that contains a keyboard layout table", US the default without it;
  `KEYB layout [subcountry]` "selects a keyboard layout to replace the current keyboard layout for all OS/2 and DOS sessions", an error without a keyboard `DEVINFO`, the current keyboard code-page information without a layout;
  the layout codes (GR Germany, FR France, UK United Kingdom, US …) and subcountry codes (FR 189 / 120, UK 166 / 168; the first the default).
  The KBD reference (EDM/2): `KbdXlate` translates a scan code and shift state into a character.
  The layouts' key assignments from public descriptions of the national layouts ([QWERTZ](https://en.wikipedia.org/wiki/QWERTZ), [AZERTY](https://en.wikipedia.org/wiki/AZERTY), [British and American keyboards](https://en.wikipedia.org/wiki/British_and_American_keyboards), Wikipedia)

## Context

`KbdXlate` translated with a US table only, and the VIO windows built the characters of symbol keys from SDL's key codes with US shift rules, so on a host with another layout Shift+7 on a German keyboard typed `&` instead of `/`.
OS/2 chooses the layout in CONFIG.SYS (`DEVINFO=KBD,…`) and switches it with `KEYB`; its layouts live in `KEYBOARD.DCP`, IBM's binary file, which Warpine does not read (clean room, ADR-0004).

Keystrokes reach Warpine already translated by the host: a terminal sends characters, SDL reports key codes for the host's layout and text. Translating them again with an OS/2 layout would apply two layouts to one keystroke.

## Decision

- **Typed keys follow the host's layout.**
  The VIO windows take a key's character from SDL's key code for the scan code with the modifiers applied (`SDL_GetKeyFromScancode` with Shift and Caps Lock), so symbol keys type what the host keyboard shows; characters beyond ASCII keep coming through SDL's text input in the active codepage.
  A terminal's characters pass as they are.
- **`KbdXlate` translates with the OS/2 layout** (`kbd_layout.rs`):
  a table per layout of scan code (set 1) to plain, shifted and AltGr (`KBDSTF_RIGHTALT`) characters as Unicode, encoded into the keyboard's codepage (`KbdSetCp`'s, otherwise the process codepage); a character the codepage lacks gives 0.
  Built in: US, UK (166), GR and FR (189) — Warpine's own tables of the public layouts.
  Caps Lock capitalizes a key whose shifted character is its plain one in capitals (letters, `ü` …), Shift reverses it; Ctrl turns a–z into 1–26; Alt alone gives the extended-key form, as before.
- **CONFIG.SYS `DEVINFO=KBD,layout[subcountry],file`** selects the starting layout; the file is not read. Without the statement, or with a layout Warpine does not have, the layout is US.
- **`KEYB layout [subcountry]`** is a CMD built-in:
  it switches the layout of the CMD process and of the programs it starts afterwards (passed to children as `WARPINE_KBD_LAYOUT`, `inherit.rs`), refused without a keyboard `DEVINFO` statement; `KEYB` alone shows the layout and the keyboard codepage.
- **Warpine's own (unverified):**
  dead keys (`^`, `´`, `` ` ``, `¨`, `~`) translate to their spacing characters, not an interim state; the Caps Lock rule above; the subcountry codes accepted (the defaults, or none); `KEYB` as a CMD built-in reaching the CMD process and its later children rather than every session; its messages; unknown layouts falling back to US at start.

## Consequences

- Programs calling `KbdXlate` get the configured national layout's characters; typed input matches the host keyboard in VIO windows on non-US hosts.
- A program that relies on the OS/2 layout changing what typed keys produce sees the host's layout instead.
- More layouts are a table each in `kbd_layout.rs`.

## Addendum (2026-12-02): more layouts

Spain (SP), Italy (IT, subcountry 141), Sweden (SV) and Switzerland German (SG) join US, UK, GR and FR:
Warpine's own tables of the public layouts ([Spanish](https://en.wikipedia.org/wiki/QWERTY#Spanish_(Spain)), [Italian](https://en.wikipedia.org/wiki/QWERTY#Italian), [Swedish](https://en.wikipedia.org/wiki/QWERTY#Swedish), [Swiss German](https://en.wikipedia.org/wiki/QWERTZ#Switzerland), Wikipedia).
Two items stay open because no public source describes them:
the alternate subcountry keyboards (FR 120, UK 168, IT 142 …), which are refused rather than guessed, and dead keys as an interim state — the KBD reference's interim bits (`fbStatus` bits 7–6, `bNlsShift` kept between calls) belong to DBCS input conversion and say nothing of accent keys, so dead keys keep giving their spacing characters.


## Addendum (2026-12-16): dead keys over several calls (round seven K4)

**Context.** The 2026-12-02 addendum left dead keys giving their spacing characters, because the *KBD reference*'s interim bits belong to DBCS conversion. Two public pages describe accent keys after all:
- The 16-bit *Programming Reference*'s `KbdXlate` ([prcp/545](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/545_L2_KbdXlate.html)) says that "it may take several calls to complete a translation because of accent key combinations".
  `xlate` (`fsXlate`) 0 means incomplete. `xlatestate1` / `xlatestate2` (`fsShift`, `sZero`) carry the state between calls:
  zero to start, kept by the caller until the translation is complete.
- The *Control Program Reference*'s `KBD_SETTRANSTABLE` remarks ([cp2/1315](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/1315_L3H_KBD_SETTRANSTABLE50h.html)) give the rules.
  The key after an accent key gives its accented character when the accent's table has it. Space gives the accent character itself.
  Any other key gives the accent character, followed by the key's own translation.

**Decision.**
1. Each layout lists its dead accents (grave, acute, circumflex, diaeresis, tilde). `Layout::xlate_step` takes the scan code, the shift state and the record's `fsShift`:
   - A dead key gives no character. It is incomplete, and its accent's number (1–5) becomes the state.
   - The next key gives its accented character, or the accent for Space. The translation is complete and the state 0.
   - Any other key gives the accent, incomplete, with state bit `0x0100`. The next call then gives the key's own character, complete.
2. A state Warpine did not set, or an accent that is not dead in the layout, is ignored.
3. `KbdXlate` reads and writes `fsShift` (offset 14). A dead key's `fbStatus` is 0.

**Warpine's own (unverified):** the dead accents of each layout:
- GR: `^ ´ \``
- FR: `^ ¨`
- SP: `\` ^ ´ ¨`
- SV and SG: all five
- US, UK and IT: none

Also Warpine's own: the state's values; the accented letters (Latin-1's:
vowels, `y` with acute and diaeresis, `ã ñ õ`); the accent-then-key case taking a further call rather than one; the dead key's `fbStatus` 0.
Typed keys still follow the host's layout, dead keys included.

**Tests:** `dead_keys_take_several_calls`, `every_accent_composes_into_latin1` (`kbd_layout.rs`). `kbd_layout_test`'s German checks (`GR done 10/10`): `^` then `e` gives `ê`, `^` then Space gives `^`, `^` then `n` gives `^` and then `n`.

## Addendum (2026-12-16): more of the Command Reference's table (round eight C7)

The Command Reference's KEYB examples list 41 layouts ("Keyboard Layout Table") and five countries with an alternate subcountry ("Enhanced keyboard Table":
FR 189 / 120, IT 141 / 142, PL 214 / 457, RU 441 / 443, UK 166 / 168). Nine more Latin-1 layouts join the eight:
Finland (SU, Sweden's keys), Denmark (DK), Norway (NO), the Netherlands (NL), Belgium (BE), Portugal (PO), Switzerland French (SF), Latin America (LA) and Brazil (BR, ABNT2 with its extra key at scan code 0x73).
Their tables are Warpine's own, from the public descriptions of the national layouts ([Danish, Norwegian, Dutch, Portuguese, Latin American, Brazilian](https://en.wikipedia.org/wiki/QWERTY), [Belgian](https://en.wikipedia.org/wiki/AZERTY#Belgium), [Swiss French](https://en.wikipedia.org/wiki/QWERTZ#Switzerland), Wikipedia);
every accent key of theirs is one of the five dead accents of the 2026-12-16 addendum, all dead.

Left for later, in `doc/TODOs.md`:
the Latin-2, Baltic and Turkish layouts need accents beyond the five and their codepages; the Cyrillic, Greek, Hebrew, Arabic and Thai ones a national shift state; TW an input method; Iceland and Canada French a description of OS/2's own keyboards.

## Addendum (2026-12-17): the Latin-2 layouts (round nine C2)

Seven layouts of the Command Reference's table join:
Czechia (CZ), Slovakia (SK), Hungary (HU), Croatia (HR), Slovenia (SL, Croatia's keys), Poland (PL, the typists' keyboard 214 and the programmers' 457, the Enhanced keyboard Table's two subcountries) and Romania (RO).
Their tables are Warpine's own, from the public descriptions of the national layouts ([QWERTZ](https://en.wikipedia.org/wiki/QWERTZ)'s Czech, Slovak, Hungarian, Croatian / Slovene and Polish keyboards;
the [Polish programmers'](https://en.wikipedia.org/wiki/Polish_alphabet#Computers) and [Romanian](https://en.wikipedia.org/wiki/Romanian_alphabet#Romanian_keyboards) ones, Wikipedia), with code page 852's characters:
Romania's older QWERTZ keyboard with the cedilla letters `ş ţ` (852 has no comma-below `ș ț`), and a key whose character 852 lacks (Polish 214's `·`) left without one.

1. **Seven more dead accents**:
   caron `ˇ`, ogonek `˛`, breve `˘`, double acute `˝`, dot above `˙`, cedilla `¸` and ring `°` (the degree sign the Czech and Slovak keys show; 852 has no spacing ring above), states 6–12.
   Each composes Latin Extended-A's letters of the Latin-2 languages (`č ď ě ľ ň ř š ť ž`, `ą ę`, `ă`, `ő ű`, `ż`, `ç ş ţ`, `ů`), and the acute also `ć ń ś ź ĺ ŕ`.
   The layouts' AltGr digit row `~ ˇ ^ ˘ ° ˛ \` ˙ ´ ˝ ¨ ¸` is dead, as are their plain accent keys; PL 457 has none.
2. **Shift with AltGr** gives an AltGr letter's capital, for PL 457's `ą … ż` and Latin-2's `đ ł`; an AltGr symbol stays itself.
3. **A code with two keyboards** has a layout for each; `find` takes the first without a subcountry, and the layout passed to a child is named with its subcountry (`Layout::name`, `PL457`), so that the child gets the same keyboard.
   That also fixed `KEYB UK166` and the others' children, which were given the code alone (harmless while each code had one keyboard).
4. Found on the way: code page 852's table had five wrong characters (0xB8, 0xE7, 0xE8, 0xEA, 0xEB), so `š` could not be encoded; it now follows Unicode's CP852.TXT.

**Warpine's own (unverified):**
the tables, which follow today's layouts and may not match OS/2's `KEYBOARD.DCP`; which accents are dead; the states' values; the ring as `°`; Romania's older keyboard.
**Tests:** `latin2_layouts`, `the_latin2_accents_are_in_codepage_852`, `cp852_is_unicodes_mapping`; `kbd_layout_test` after `KEYB CZ` (`CZ done 7/7`:
`ě`, `š`, `ů`, acute then `n`, Shift+´'s caron then `c`) and `KEYB PL457` (`PL457 done 5/5`).
