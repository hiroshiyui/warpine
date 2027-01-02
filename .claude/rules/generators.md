---
paths:
  - "targets/**"
  - "src/bin/gen_*"
  - "src/bin/gen_*/**"
  - "sdk/include/**"
  - "src/loader/api_registry.rs"
  - "doc/architecture/**"
  - "fuzz/**"
  - "samples/api_abuse/**"
  - "samples/kernel_errors/**"
  - "samples/console_errors/**"
  - "samples/socket_errors/**"
  - "samples/pm_errors/**"
---

# Generators

`ci/gen.sh write` runs them; each has a test that fails when stale.

- `gen_api`: `targets/os2api.def` is the single source of ordinals. After a header changes: `gen-we-calls` and `gen-rust-sys`.
  What a call or header promises is its line in `targets/api_marks.toml` (ADR-0243:
  stable, provisional, private, and retired for a call of Warpine's own that ended:
  `api_registry::RETIRED`, ADR-0246), then `gen-marks`; `gen-abuse` puts a stable call among those `samples/api_abuse` makes wrongly (ADR-0244; what it needs to succeed, or why it is not made:
  `hints.inc`); then `gen-record` writes it down (`targets/api_record.txt`), and refuses when a stable thing changed: delete its line only if that is meant.
  An ordinal is never used twice. Programs of older releases (`tests/old_programs`) are never built again.
- `gen_arch` (ADR-0021): a new, renamed or removed module needs `doc/architecture/layers.toml` and `-- render`.
- `gen_compat -- render` (ADR-0033): after an API is added, removed or stubbed.
  `targets/missing_calls.toml` answers for each public call that is missing or a stub, and `[WE]` for each that only WE programs lack (ADR-0245): a call that is added loses its answer there.
  `targets/call_errors.toml` (ADR-0247, 0249 to 0251) lists the errors of the kernel's, Warpine's own, PM's, the console's, the sockets', UCONV's and LIBUNI's calls: a new or changed answer needs its entry and a line in `samples/kernel_errors`, `pm_errors`, `console_errors` or `socket_errors`, else debug builds end the program.
  `targets/pm_messages.toml` (ADR-0249) lists PM's messages and styles: a new or changed one needs its line, a stable one the test that holds it; then `gen_compat -- render`.
- `gen_locales` (ADR-0234, after `./vendor/setup_cldr.sh`): `src/uls/texts.rs`, after a language or territory joins `settings/locale_names.rs`.
- A file a fuzz target includes by `#[path]` (`fuzz/fuzz_targets/`) must not name modules the target lacks: `cargo check --bins` in `fuzz/` shows it.
