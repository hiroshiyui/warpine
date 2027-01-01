# ADR-0106: CI: the test matrix in a pinned image, on GitHub's runners and on a workstation alike

- **Status:**
  Accepted; builds on ADR-0101 (pinned compilers), ADR-0066 (pinned third-party inputs); amended by ADR-0112 (the watcom entry also runs `cargo deny check` with advisories, and fuzzes; the image gains cargo-deny and the fuzz toolchain)
- **Date:** 2026-11-21
- **Sources:**
  - GitHub's documentation of Actions on Linux runners: KVM on the standard runners (a udev rule gives the runner's user `/dev/kvm`), Podman on `ubuntu-24.04`.
  - Debian's snapshot archive, including `debian-security`.
  - rustup's release archive and its published SHA-256 files.

## Context

The project had no CI. The pre-commit hook runs the unit and integration tests against Open Watcom's sample builds.
Since ADR-0101 the integration suite can also run against every C sample built by GCC and by clang (`WARPINE_SAMPLES`), but only by hand.

The tests need KVM, SDL3, GDB, the pinned Open Watcom snapshot and the pinned compilers. Third-party inputs must be pinned and verified (ADR-0066), and that includes the CI's own.

## Decision

1. **One script per matrix entry, run in a pinned image** (`ci/matrix.sh watcom|gcc|clang`):
   - **`watcom`:** fetch the pinned Open Watcom snapshot, build its samples, run every test, clippy, and the `gen_api` / `gen_arch` checks;
   - **`gcc` / `clang`:** build every C sample with that compiler (`OUT_TAG=ci-<cc>`), and run the integration tests on those builds (`WARPINE_SAMPLES=ci-<cc>`; `sample_path` takes the `ci-` prefix);
   - every entry requires `/dev/kvm` and fails when a Warpine process is left after the tests.
2. **The image** (`vendor/setup_ci_image.sh`, `localhost/warpine-ci:<suite>-<snapshot>-rust<version>`):
   - the Debian base digest and snapshot timestamp of `vendor/setup_compilers.sh`, so the same GCC 14.2 and clang 19.1.7;
   - the snapshot's updates and security suites too, since the base image already carries their updates;
   - SDL3, pkg-config, GDB, curl, xz;
   - `rustup-init` 1.29.3 checked against its SHA-256, installing the toolchain `rust-toolchain.toml` names.
3. **`ci/run.sh [entries]`** builds the image if needed and runs the entries in it:
   - with `/dev/kvm`, the repository at its own path and the caller's user id;
   - with cargo's output in `target/ci`, apart from a workstation's own builds (`os2.mk` and `build_sdk.sh` follow `CARGO_TARGET_DIR`);
   - with the network on, for the crates `Cargo.lock` pins and the Open Watcom snapshot.
4. **The workflow** (`.github/workflows/ci.yml`) runs the three entries on `ubuntu-24.04`:
   - on pushes to `main`, pull requests, and by hand;
   - with read-only permissions and no third-party actions: the checkout is plain `git fetch` of the commit;
   - it gives the runner's user `/dev/kvm` with a udev rule, then calls `ci/run.sh <entry>`.

## Warpine's choices (unverified)

- **Untested on GitHub:** whether GitHub's runners give enough memory and time for the three entries (150 minutes each). The entries were run locally with `ci/run.sh` in the same image.
- **No caching** between runs: each builds the image and the crates from scratch.
- **The pre-commit hook stays** as it is; CI adds the GCC and clang builds and a clean environment.

## Consequences

- The GCC and clang sample builds are tested on every change, in an environment pinned like the compilers themselves. `ci/run.sh` reproduces a CI failure on a workstation.
- **Problems found while setting it up:**
  - `samples/build_sdk.sh` reported `cxx_test` as a failure (fixed; see ADR-0107);
  - the tool paths in `os2.mk`, `build_sdk.sh` and `samples/c_hello` ignored `CARGO_TARGET_DIR`;
  - `WARPINE_COUNTRY` set only the country code, while the date and number formats followed the host's `LANG`, so `pm_container_test`'s golden depended on the developer's locale.
    A country now decides its formats, and the golden is recorded with country 1's;
  - GDB 16 (the image's) reads the symbols of the DLLs in its first library list only after `sharedlibrary` (ADR-0104).
- **The first run on GitHub** failed the `gcc` and `clang` entries, on gaps a workstation's leftovers had hidden:
  - `pm_pointer_test`'s pointer files are written by `make_ptr.py`, which only its Open Watcom Makefile ran; `build_sdk.sh` now runs it too;
  - `test_ne_hello` and `test_som_samples_run_on_the_som_runtime` ran Open Watcom builds that a `gcc` / `clang` entry does not have; they now skip without them, like the other tests.

  The `gcc` entry was then run from a fresh worktree with `ci/run.sh`, which reproduces a clean checkout.
- `.gitignore` ignores the debug companions (`*.dbg`) and the message files built in `samples/c_msg_test`.

## Addendum (2026-11-25): the image is published once and pulled by digest

**Context.** Each CI job built the image itself:
Debian packages from snapshot.debian.org, rustup and two toolchains, cargo-deny — three builds a push, dozens of downloads each.
On 2026-11-25 two runs out of three failed this way (`curl: (56) Connection died` in rustup's self-update check), before any of Warpine's code was built.

**Decision.**
- `.github/workflows/ci-image.yml` builds the image once and publishes it to GitHub's registry (`ghcr.io/hiroshiyui/warpine-ci`) under the tag `setup_ci_image.sh` already derives from every pin; it runs when those inputs change, and on demand, with `packages: write` (the only workflow that has it) and three tries.
  A tag already published is not pushed again: a rebuild would not give the same digest.
- `ci/image.digest` pins each tag to the digest it was published with (`<tag> <digest>`, committed by hand from the workflow's summary).
  `setup_ci_image.sh --pull` takes the current tag's image by that digest, so a replaced or tampered image fails the pull, and builds the image as before when the tag has no pin yet or the pull fails three times.
- `ci.yml` and `fuzz.yml` set `CI_IMAGE_PULL=1` and log in with a read-only token; a workstation keeps building unless it sets `CI_IMAGE_PULL=1` too.
- The build itself retries its downloads (`curl --retry`, apt's `Acquire::Retries`) and installs the fuzz toolchain with `--no-self-update`, which removes the call that failed.

**Consequences.** A test job downloads one image from GitHub's own registry instead of building it.
A change of the pins takes two commits to reach the pulled path: the change (the jobs build, the image is published) and the pin.
The registry's copy is trusted only through the committed digest; the image's own inputs stay pinned as before.

## Addendum (2026-12-09): the crates kept between runs by GitHub's own cache action

Each job fetched every crate `Cargo.lock` pins on every run. The project's owner chose (2026-12-09) to keep them between runs with an action, the first the workflow uses:
- only GitHub's own `actions/cache`, pinned to the full commit of a release (v6.1.0, `55cc8345863c7cc4c66a329aec7e433d2d1c52a9`), as every other third-party input is pinned; no other actions;
- it keeps cargo's registry and git checkouts:
  `ci/run.sh` passes `CI_CARGO_HOME` into the container as `CARGO_HOME` (`target/ci-cargo-home`, inside the repository so the runner sees it); the toolchain and `cargo-deny` stay in the image's `/opt/cargo/bin` on `PATH`;
- keyed by `Cargo.lock` and `fuzz/Cargo.lock`, an older key restored when they change;
- not the compiled build: `target/ci` is about 2 GB a job, too much for the repository's 10 GB of cache.

**Warpine's choices (unverified):** what is kept, and the key.

**Consequences.** A restored cache is trusted as cargo trusts its own:
every crate is checked against `Cargo.lock`'s checksum when it is used, so a tampered cache fails the build rather than changing it.
The cache saves the downloads, not the compiling. A workstation's `ci/run.sh` is unchanged unless it sets `CI_CARGO_HOME`.

## Addendum (2026-12-09): the matrix split so its entries take about as long

A run took as long as its slowest entry, `watcom`, about 30 minutes; `gcc` and `clang` took 9. Most of `watcom` was its 18 fuzz targets, a minute each, one after another. Its work is now four kinds of entries, run in parallel:
- `watcom`: Open Watcom's samples, every unit and integration test;
- `lint`: clippy, the generators' checks and `cargo deny` with advisories (the only entry that does not need `/dev/kvm`);
- `fuzz-1`, `fuzz-2`, `fuzz-3`: every third target of the same 18 (from the first, second or third), still a minute each, seeded from Open Watcom's samples;
- `gcc` and `clang` as before.

**Warpine's choices (unverified):** the shares by position in the list, not by measured time.

**Consequences.** A run should take about as long as `watcom`'s tests, some 12 minutes.
Each entry builds Warpine itself, so a run uses more runner time in all (the crate cache spares the downloads).
The weekly `fuzz` entry and `probe` are unchanged; `ci/run.sh` with no arguments runs every entry of `ci.yml` in turn.
The jobs are named after their entries (`watcom`, `lint` …), not "samples from …".

## Addendum (2026-12-17): the suite before a push runs in the pinned image too

**Context.** The pre-push hook ran `cargo test` on the workstation, whose GCC 16 and clang 21 build the SDK and the samples the tests compile.
CI's GCC 14 and clang 19 then refused what they had passed:
libc++ needed `INT32_C` and limits that clang 21 supplies itself and clang 19 does not, and a push that was green here was red there.

**Decision.**
- `githooks/pre-push` runs `ci/run.sh push`: the whole suite on the working tree, in the same image as CI, under the hook's caps (`CI_MEMORY_MAX`, `CI_TASKS_MAX`; ADR-0031). Open Watcom's samples are the working tree's, built already.
- `WARPINE_TEST_ON_HOST=1`, or a host without Podman, runs it with the host's compilers in the systemd scope as before.
- It refuses untracked files as well as uncommitted ones: a file never added would pass here and be missing on CI.
- `sdk_macros_expand_with_gcc_and_clang` compiles every function-like macro of the SDK's C headers it can, with both compilers at both widths.

**Warpine's choices (unverified):** that a push is tested by CI's compilers and not the host's.

**Consequences.** A push takes about as long as before (some 8 minutes), plus Warpine's own build in `target/ci` the first time.
The host's newer compilers are no longer tested at each push; `cargo test` by hand does, and `WARPINE_SAMPLES=gcc` with the host's.

## Addendum (2026-12-22): the tests that build their own programs run once

**Context.** A run took 27 minutes, `watcom` the longest and `gcc` and `clang` 23 to 25. In `watcom` 21 of them were the integration tests:
about 71 minutes of tests on four threads (run 50922370449, each test's time worked out from the log). 83 of the 488 tests take about 53 of those minutes:
they build their programs themselves, with GCC, clang or the Rust nightly, whatever `WARPINE_SAMPLES` says, and `watcom`, `gcc` and `clang` each ran them all.

**Decision.**
- Those tests are a module of their own, `tests/integration/own_builds.rs`, in the same test binary. A new entry, `own-builds`, runs only them; `watcom`, `gcc` and `clang` skip them (`--skip own_builds::`).
- A module rather than a list of names, which would go stale: `tests_that_build_their_programs_are_in_own_builds` fails when a test in `tests/integration.rs` runs `make`, cargo, GCC or clang.
- One exception stays in every entry: `gui_pm_xdrag_test_drags_between_widths` drags between a WE program it builds and the entry's own 32-bit sample.
- `push`, the pre-push hook's entry, runs every test, as before.

**Consequences.** Every test still runs on each push to GitHub, those 83 once instead of three times.
Seven of them also start a prebuilt sample beside their own program (`pm_font_test`, `hello`, `pm_background_test`): on CI that is Open Watcom's build only now.
The first run took 20 minutes in place of 27 (50945589775): `own-builds` 20, the fuzz entries 16, `watcom` 10, `gcc` and `clang` under 8.
`own-builds` decides how long a run takes now, and can be split as the fuzz entries are.

## Addendum (2026-12-26): one SDK for all the tests, and a test for each compiler

**Context.** The integration tests took 13 minutes of a push's 15 (12 threads, each test's time taken with `--report-time`).
131 tests that build their own programs had 74 % of it, and most of those built the C SDK for themselves first: 11 s, for a program that then took one.
36 went through GCC and clang one after the other in one test, so that the longest, of 5 minutes, ran alone at the end.

**Decision.**
- `tests/integration/shared_sdk.rs` builds the SDK once for each compiler, all targets in parallel (6 s), in `target/tmp`.
  Its folder is named after a hash of the SDK's sources, the tools and the compiler's version, so it is used again only while all of these are the same.
- Nobody writes in it: `OS2_SDK_READY=1` takes the rules that build the SDK out of `sdk/os2.mk`. Those rules have a test of their own, `os2_mk_builds_each_part_of_the_sdk`.
- Each such loop is a test for each compiler, and System Setup's for each width too. The checked Workplace Shell classes are a test apart from the others.
- The window effects' three tests take the software compositor's pictures, which all compare with, once.

**Warpine's choices (unverified):** a hash of the contents and not make's timestamps, which a fresh checkout or a switched branch gets wrong.

**Consequences.** All integration tests take 6 and a half minutes on the same machine (383 s in place of 771 to 851).
Nothing is tested less, but one thing is tested once and not many times: that a makefile gets the SDK built when it is missing.
What is left is mostly waiting, for scripted sessions that run by the clock.

## Addendum (2026-12-27): libchewing kept between runs

codeberg.org was down for hours, and `own-builds` failed in two runs in a row, five attempts each: it fetches libchewing and its dictionary there (ADR-0229), and GitHub's copies of the two repositories lack the pinned commits.

**Decision.** That job keeps what `vendor/setup_chewing.sh` downloads with the same pinned `actions/cache`:
git's objects of the two commits, the language model and the crate.
The rule of the crates' cache holds, that only what is checked again when it is used may be kept:

- **Git's objects** are checked with `git fsck` against their names, starting from the pinned commit.
  git does not do that when it checks out, so the script does, also after a fetch.
  The repository around them (its configuration, hooks and index) is not kept but made anew, as git would run what it names.
- **The language model and the crate** are refused unless their SHA-256 match, as before.
- What does not pass is thrown away and fetched again.

**Consequences.** A run fails for codeberg.org only when that site is down and the cache is empty:
the first time, after the cache was dropped (GitHub does so after seven days without use), or when the pinned commits changed.
The cache is saved only by a run whose tests passed.

## Addendum (2026-12-30): changed samples are tried with GCC and clang before a push

The suite before a push runs Open Watcom's builds of the samples.
What failed only with the SDK's compilers showed on GitHub, 25 to 30 minutes after the push had begun: `pm_focus_test` built a part of itself with Open Watcom alone.

**Decision.** Before the suite, the hook has the samples of the pushed commits built with CI's GCC and clang and runs their integration tests on both builds.
When the SDK, `lx-link` or `os2rc` changed, every sample is built, as it is part of each.

- `ci/sample_tests.sh NAME...` finds the tests: those that name the sample, themselves or through a constant or a helper function, in `tests/integration.rs` and in its modules that run built samples. It says which samples have none.
- `CI_SAMPLES="NAME NAME" ci/run.sh sdk-samples` runs this part alone.
- A failure ends the push at once. The suite does not start.

**Not taken:** `fail-fast` in the workflow. A run should name every entry that fails, and a new push cancels the old run anyway.

**Consequences.** On a machine of twelve cores, 15 changed samples with every sample built take 80 seconds more; the failure above is found after 24.
A change of Warpine alone that breaks only a GCC or clang build still shows on GitHub first.
