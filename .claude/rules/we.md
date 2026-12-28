---
paths:
  - "src/loader/we_*.rs"
  - "src/loader/guest_ptr.rs"
  - "src/loader/vcpu.rs"
  - "src/loader/som*.rs"
  - "src/bin/lx_link*"
  - "src/bin/lx_link/**"
  - "samples/we_*/**"
  - "tests/we_area_gaps.txt"
---

# WE (Warpine Executable)

Warpine's 64-bit format and platform (ADR-0179, 0180; never "64-bit OS/2"). The contract is the reference manual's chapter *The WE Platform*; the call boundary: ADR-0213 and its addenda.

- **Build:** `lx-link --we` links x86-64 objects (`$(OS2_WE_CFLAGS)`, `$(OS2_WE_CRT0)`, `$(OS2_WE_LIBC)`; `samples/we_hello`). `ULONG` stays 32-bit, the `_PTR` types are pointer-sized (ADR-0214). No 32-bit DLLs in a WE process.
- **The call boundary** is `loader/we_exec.rs`:
  the generated `WE_CALLS`, each with one route (`route`) and reach (`reach`; `REACH_COUNTS`, `PARTLY` change only by decision).
  Arguments `we_args.rs`, structures `we_structs.rs` / `we_convert.rs`, threads `we_thread.rs`.
- **Memory past 4 GB:** the pool's window (`OBJ_ANY`, ADR-0187) and the reservation area (`WRP_OBJ_AREA`, `WrpAllocMem`; `we_ext.rs`, ADR-0210).
- **Handlers take pointers at the program's width:**
  one handler for both widths takes `guest_ptr::GuestPtr`s, made only at the call boundary, and reaches memory through `read_at` / `write_bytes_at` / `string_cp_at` … or `through_low`; a pointer that is no memory is `guest_ptr::NO_MEMORY`.
  - **A new call with pointers** joins its module's table — `we_native.rs`'s `WE_NATIVE`, `we_pm.rs`'s `PM_WHOLE`, `we_sized.rs` (its pointers' lengths), `we_sub.rs`, `som_at` / `bus_at` — and the three-place list (`loader/we_places.rs`, `WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places`).
  - **A message whose parameter is a value kept for the program** joins `value_mparams` (ADR-0214).
    **A pointer Warpine keeps** is a stand-in (`we_alias.rs`) with a `Keeper` that releases it; a new SOM table keeping one joins `SomRuntime::keeps` and `forget_words`.
- **Tests:** `samples/we_places`; the WE samples run with `WARPINE_HIGH_MEMORY=area` too (a line in `tests/we_area_gaps.txt` is a regression).
- **Calls into the program** are built by `vcpu.rs`'s `set_up_guest_call`; every kind is a row of `loader/we_calls_in.rs`, and a new one fails its tests until it is decided there.
