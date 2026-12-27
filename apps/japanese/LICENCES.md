# What this package holds, and by whom

- `JAPANESE.DLL`: Warpine's engine, GPL-3.0-or-later (`GPL3.TXT`). How it converts is written after **Mozc**'s converter, © Google Inc., BSD-3-Clause (`MOZC.TXT`).
- `DICT.DAT`: made from the data of **Mozc**, <https://github.com/google/mozc>, commit `83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb`, packed in another form by the Warpine project in December 2026 (`apps/japanese/dictionary/pack.rs`; `vendor/setup_mozc.sh` in Warpine's sources fetches it):
  - the words and the costs of their classes (`src/data/dictionary_oss`): largely IPAdic, © 2000–2003 Nara Institute of Science and Technology, with entries of ICOT Free Software; names from the Okinawa dictionary (public domain); words added by Google, BSD-3-Clause. The terms are in `DICT.TXT` and `MOZC.TXT`, and **the paragraphs there headed "NO WARRANTY" go with every copy**;
  - the rules for phrases, the table of Latin letters, single characters and signs (`src/data/rules`, `preedit`, `single_kanji`, `symbol`): © Google Inc., BSD-3-Clause.
