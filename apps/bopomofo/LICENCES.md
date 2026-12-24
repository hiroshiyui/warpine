# What this package holds, and by whom

- `BOPOMOFO.DLL`: Warpine's engine, GPL-3.0-or-later (`GPL3.TXT`), built with
  - **libchewing**, © its authors and the libchewing Core Team, LGPL-2.1-or-later (its key bindings GPL-3.0-or-later), changed by the Warpine project in December 2026: <https://codeberg.org/chewing/libchewing>, commit `8534735b14a858ff467ff86c2070b045da540bdf`; the changes are Warpine's `vendor/chewing-port`;
  - **scoped-error**, © Kan-Ru Chen, Apache-2.0 WITH LLVM-exception, changed likewise; **bstr** and **log**, MIT or Apache-2.0; **memchr**, Unlicense or MIT; **libm**, MIT. Their notices: `NOTICES.TXT`.
- `WORDS.BIN`, `DICT.BIN` and `SYMBOLS.DAT`: libchewing's word list and symbols, LGPL-2.1 (`LGPL21.TXT`).
- `LM.BIN`: the *Chewing Chinese Bigram Language Model* by the libchewing project, trained on [CC-100](https://data.statmt.org/cc-100/), CC BY 4.0 (`CCBY40.TXT`), compiled into libchewing's binary form.

The data comes from <https://codeberg.org/chewing/libchewing-data>, commit `8875689e4d78387aad6def4d124b65282993eb95`. The sources of all of it: Warpine's `vendor/setup_chewing.sh` fetches and builds them.
