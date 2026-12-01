# ADR-0139: Keyboard layouts

- **Status:** Accepted
- **Date:** 2026-12-02
- **Sources:** IBM's *Command Reference* (`CMDREF.INF`, read through Warpine's own INF reader, ADR-0132): `DEVINFO=KBD,layout,filename` "specifies your keyboard layout and a file named KEYBOARD.DCP that contains a keyboard layout table", US the default without it; `KEYB layout [subcountry]` "selects a keyboard layout to replace the current keyboard layout for all OS/2 and DOS sessions", an error without a keyboard `DEVINFO`, the current keyboard code-page information without a layout; the layout codes (GR Germany, FR France, UK United Kingdom, US …) and subcountry codes (FR 189 / 120, UK 166 / 168; the first the default). The KBD reference (EDM/2): `KbdXlate` translates a scan code and shift state into a character. The layouts' key assignments from public descriptions of the national layouts ([QWERTZ](https://en.wikipedia.org/wiki/QWERTZ), [AZERTY](https://en.wikipedia.org/wiki/AZERTY), [British and American keyboards](https://en.wikipedia.org/wiki/British_and_American_keyboards), Wikipedia)

## Context

`KbdXlate` translated with a US table only, and the VIO windows built the characters of symbol keys from SDL's key codes with US shift rules, so on a host with another layout Shift+7 on a German keyboard typed `&` instead of `/`. OS/2 chooses the layout in CONFIG.SYS (`DEVINFO=KBD,…`) and switches it with `KEYB`; its layouts live in `KEYBOARD.DCP`, IBM's binary file, which Warpine does not read (clean room, ADR-0004).

Keystrokes reach Warpine already translated by the host: a terminal sends characters, SDL reports key codes for the host's layout and text. Translating them again with an OS/2 layout would apply two layouts to one keystroke.

## Decision

- **Typed keys follow the host's layout.** The VIO windows take a key's character from SDL's key code for the scan code with the modifiers applied (`SDL_GetKeyFromScancode` with Shift and Caps Lock), so symbol keys type what the host keyboard shows; characters beyond ASCII keep coming through SDL's text input in the active codepage. A terminal's characters pass as they are.
- **`KbdXlate` translates with the OS/2 layout** (`kbd_layout.rs`): a table per layout of scan code (set 1) to plain, shifted and AltGr (`KBDSTF_RIGHTALT`) characters as Unicode, encoded into the keyboard's codepage (`KbdSetCp`'s, otherwise the process codepage); a character the codepage lacks gives 0. Built in: US, UK (166), GR and FR (189) — Warpine's own tables of the public layouts. Caps Lock capitalizes a key whose shifted character is its plain one in capitals (letters, `ü` …), Shift reverses it; Ctrl turns a–z into 1–26; Alt alone gives the extended-key form, as before.
- **CONFIG.SYS `DEVINFO=KBD,layout[subcountry],file`** selects the starting layout; the file is not read. Without the statement, or with a layout Warpine does not have, the layout is US.
- **`KEYB layout [subcountry]`** is a CMD built-in: it switches the layout of the CMD process and of the programs it starts afterwards (passed to children as `WARPINE_KBD_LAYOUT`, `inherit.rs`), refused without a keyboard `DEVINFO` statement; `KEYB` alone shows the layout and the keyboard codepage.
- **Warpine's own (unverified):** dead keys (`^`, `´`, `` ` ``, `¨`, `~`) translate to their spacing characters, not an interim state; the Caps Lock rule above; the subcountry codes accepted (the defaults, or none); `KEYB` as a CMD built-in reaching the CMD process and its later children rather than every session; its messages; unknown layouts falling back to US at start.

## Consequences

- Programs calling `KbdXlate` get the configured national layout's characters; typed input matches the host keyboard in VIO windows on non-US hosts.
- A program that relies on the OS/2 layout changing what typed keys produce sees the host's layout instead.
- More layouts are a table each in `kbd_layout.rs`.

## Addendum (2026-12-02): more layouts

Spain (SP), Italy (IT, subcountry 141), Sweden (SV) and Switzerland German (SG) join US, UK, GR and FR: Warpine's own tables of the public layouts ([Spanish](https://en.wikipedia.org/wiki/QWERTY#Spanish_(Spain)), [Italian](https://en.wikipedia.org/wiki/QWERTY#Italian), [Swedish](https://en.wikipedia.org/wiki/QWERTY#Swedish), [Swiss German](https://en.wikipedia.org/wiki/QWERTZ#Switzerland), Wikipedia). Two items stay open because no public source describes them: the alternate subcountry keyboards (FR 120, UK 168, IT 142 …), which are refused rather than guessed, and dead keys as an interim state — the KBD reference's interim bits (`fbStatus` bits 7–6, `bNlsShift` kept between calls) belong to DBCS input conversion and say nothing of accent keys, so dead keys keep giving their spacing characters.

