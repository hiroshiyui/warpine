---
paths:
  - "src/uls/**"
  - "src/loader/locale*.rs"
  - "src/loader/libuni*"
  - "src/loader/translations.rs"
  - "src/texts.rs"
  - "texts/**"
  - "sdk/libc/locale.c"
  - "apps/**/texts.def"
  - "sdk/wps/wptexts.def"
  - "src/settings/locale_names.rs"
---

# Locales and texts

- **Locales** (ADR-0233 – 0237):
  each POSIX category is chosen alone, and the language never follows from the region; the languages are an ordered list, and a program's translations lie in `LANG` beside it (`loader/translations.rs`; new WE programs link with `--utf8`).
  `loader/locale.rs` decides, `loader/locale_formats.rs` has the formats; LIBUNI is `loader/libuni*` over `src/uls/` (one handler for both widths, calls known by name, no place in the WE tables).
  The C library's `<locale.h>` (`sdk/libc/locale.c`) is on LIBUNI; what follows a locale looks at `__libc_locale` alone.
  - **Warpine's own texts:**
    a new one is English in the code's list (`src/texts.rs`, an application's `texts.def` with `T( NAME )`, the Shell classes' `sdk/wps/wptexts.def` with `TR( "…" )`) and needs both translations in `texts/<locale>/*.po`, or a test fails.
