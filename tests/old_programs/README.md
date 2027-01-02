# Programs of older releases

Each folder holds programs built with that release's own SDK (headers, C library, linker) by `tools/old_programs.sh TAG`, from the samples of its tag; their source is Warpine's own, in git under that tag. They are what a user's old programs are to a later Warpine, so they are never built again.

`old_programs_still_run` (`tests/integration/old_programs.rs`) runs each of them on the current Warpine (ADR-0243). A check that fails there is a broken promise, unless the test names it with its reason.

| Release | Programs | Built with |
|---|---|---|
| v0.7.0 | 13 32-bit, 12 WE | GCC 16.2, 2026-12-27 |
| v0.9.0 | 13 32-bit, 12 WE | GCC 16.2, 2027-01-01 |
| v0.10.0 | 13 32-bit, 12 WE | GCC 16.2, 2027-01-02 |
