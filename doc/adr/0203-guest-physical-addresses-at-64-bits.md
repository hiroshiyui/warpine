# ADR-0203: Guest-physical addresses at 64 bits in the host, in stages

- **Status:** Accepted (2026-12-16); stage 1 implemented (2026-12-16), stage 2 (2026-12-18), stage 3 in part (2026-12-18), stage 4 open.
- **Deciders:** the maintainer, with Claude.
- **Amends:** ADR-0187 (memory above 4 GB for WE programs through a window).

## Context

ADR-0187 gives WE programs memory above 4 GB through a window: guest-virtual `WE_HIGH_BASE + n` is byte `n` of a 2 GB pool at guest-physical `WE_POOL_BASE` (1 GB). The host keeps 32-bit guest-physical addresses, so the pool must lie below 4 GB, and its size is bounded by the room between the 32-bit layout's top (`GUEST_MEM_SIZE`, 256 MB) and the APIC / BIOS ranges below 4 GB. `doc/TODOs.md` keeps the rest open: guest-physical memory past 4 GB, a larger pool, memory past the window.

The host reaches guest memory through `GuestMemory` (`guest_mem.rs`). Above it, about 3,200 accessor calls and every API handler take `u32` addresses (`guest_read`, `guest_write`, `guest_slice_mut`, the `Loader` wrappers, the managers' tables). Widening them all at once would touch nearly every module, and an address cut to 32 bits on the way would be silent.

## Decision

The host's guest-physical address becomes `GuestPhys` (`u64`), in stages, from the core outwards:

1. **Stage 1, the core (done).** `guest_mem::GuestPhys` is `u64`. `GuestMemory::ptr_at_phys(gpa, len)` and `region_end_phys(gpa)` look up the region (the low memory, a WE process's pool) for any 64-bit address, with no wrap and no range straddling two regions. `ptr_at` and `region_end`, which every `u32` accessor goes through, widen into them. Nothing past 4 GB exists yet, so `ptr_at_phys` refuses it.
2. **Stage 2, the region table.** `GuestMemory` keeps a list of regions (base, size, host mapping) in place of the low memory and the pool, so that a region past 4 GB is one more entry. KVM's memory slots follow the same list (`vm_backend`), and WE's page tables map the window onto the regions in order.
3. **Stage 3, the accessors.** `guest_read` / `guest_write` / `guest_slice_mut` and their `Loader` wrappers get `GuestPhys` forms, and the WE call boundary hands a lowered pointer's 64-bit address to them (`we_lower` returns `GuestPhys`). The `u32` forms stay for 32-bit and 16-bit code, for which every address is below 4 GB. Handlers move over as their structures need it: those reached from WE programs first.
4. **Stage 4, a larger pool and memory past the window.** With stages 2 and 3, `DosAllocMem(OBJ_ANY)` can allocate in a region past 4 GB, and the window's size is bounded only by the host's memory and KVM's limits.

Each stage keeps every test passing. A stage that changes an accessor's type changes its callers in the same commit, so no address is cut to 32 bits between stages (the compiler finds each one).

## Consequences

- Stage 1 changes no behaviour: the same pointers as before, now computed at 64 bits. It gives the later stages one place to grow from.
- Stages 3–4 are recorded in `doc/TODOs.md` (Memory above 4 GB). Until stage 4, a WE program has the 2 GB pool of ADR-0187.
- **Unverified (Warpine's own):** the staging, and keeping the `u32` accessors for 32-bit and 16-bit code.
- Tests: `guest_mem.rs`'s `guest_physical_addresses_are_looked_up_at_64_bits` (the 64-bit core gives the 32-bit accessors' pointers; wrapping, straddling and addresses past 4 GB are refused).

## Addendum 2026-12-18: stage 2, the region table (round nine follow-ups)

- **`GuestMemory` holds a table of `Region`s** (`guest_mem.rs`): base, size, KVM slot and host mapping. The low memory is the first, slot 0, always there; the others are set once each, in order, by `add_region(base, size)`, which maps zeroed memory without reserving it and refuses a range not 2 MB aligned, an empty one, one overlapping a region already there, or one past the last of 8 slots (Warpine's bound). Adding the same range again gives the same region. Lookups (`regions`, `region_of`, `region_end_phys`, `ptr_at_phys`) read the table without a lock; only adds take one.
- **The pool is a region.** `enable_pool` adds the region at `WE_POOL_BASE` of `WE_POOL_SIZE`, and `enable_we_pool` (`paging.rs`) registers it with KVM under the slot the table gave it (slot 1, as before, being the first added) in place of a fixed slot number.
- **Past 4 GB.** A region past 4 GB is reached through the 64-bit core as any other; the `u32` accessors still reach only regions below 4 GB. Nothing adds one yet: WE's page tables map the window onto the pool alone until stages 3 and 4.
- No behaviour changes: the same pointers and slots as before.

**Warpine's choices (unverified):** the bound of 8 regions besides the low memory; 2 MB alignment.

Tests: `guest_mem.rs`'s `guest_memory_is_a_table_of_regions` (the low memory first, the pool slot 1, a region past 4 GB reached at its host address, straddling, overlapping, unaligned and empty ranges refused, the slots' bound), with stage 1's test unchanged; the WE integration tests (29).

## Addendum 2026-12-18: stage 3, the accessors (in part; round nine follow-ups)

- **The 64-bit accessors.** `GuestMemory::read_phys` / `write_phys` / `read_bytes_phys` / `write_bytes_phys` and the `Loader`'s `guest_read_phys` / `guest_write_phys` / `guest_read_bytes_phys` / `guest_write_bytes_phys` take a `GuestPhys`. A range wholly below 4 GB (`guest_mem::low_address`) goes through the `u32` form and keeps every check it makes: Warpine's protected memory, the shared arena's holds, the thread-local page, the guest's read-only pages. Past 4 GB, the region holding the whole range is reached, with no range straddling two regions or 4 GB. No region past 4 GB holds Warpine's structures, the shared arena or the thread-local page, which all lie in the low memory; a later stage that puts one there must give these accessors its checks.
- **The WE call boundary.** `we_lower_phys` lowers a WE program's address to a `GuestPhys`; `we_lower`, for the handlers' `u32` arguments, is it narrowed, refusing an address past 4 GB. The boundary's own reads use the 64-bit forms: every call's stack arguments (`we_stack_arg`, in place of six copies of the same closure) and a call's return address.
- **Left (in `doc/TODOs.md`):** the handlers keep their `u32` addresses, and with them the structure conversions (`narrow`, `widen_back`) and the copies they make. Each moves to `GuestPhys` when its structures can lie past 4 GB, that is, with stage 4, which puts the pool past the window there.

No behaviour changes: every address the boundary reads today is below 4 GB.

**Warpine's choice (unverified):** past 4 GB only a region's bounds are checked.

Tests: `guest_mem.rs`'s `the_64_bit_accessors_reach_past_4_gb` (a region past 4 GB read and written, its end and an address no region holds refused, a range straddling 4 GB not taken as a low address, protected memory refused through the 64-bit form); `we_exec.rs`'s `the_window_lowers_and_raises_pool_addresses` (the 64-bit lowering, a stack argument read through the window, no wrap); the WE integration tests (30).
