# 0242. The physical address width a program's CPU names

- **Status:** Accepted
- **Date:** 2026-12-27

## Context

A WE program's memory past 4 GB lies behind the reservation area in regions of guest-physical memory (ADR-0210), as much as the host's setting `high-memory.frames` allows.
It allowed 48 GB at most, on any machine. The reason was the program's CPU:
Warpine's CPUID table names no physical address width, and KVM then takes the guest to have 36 bits, which is 64 GB of addresses.
The maintainer's machine has 64 GB, and wants more than 48 of them usable.

What a CPUID table says is also what a program can find out about the machine.
ADR-0131 shows a 32-bit program NX and long mode alone; the addendum of ADR-0180 shows a WE program the instruction sets of the psABI's levels.
Serial numbers, core counts, brand strings and mitigations' bits are left out by decision. So naming one more thing needs a decision too.

## Decision

1. **A program's CPU names the width its own memory needs, not the machine's.**
   The width is the least that covers the last region the setting allows, 37 to 40 bits.
   It follows from how much memory the program may use, which the program can find out by asking for it, so it learns nothing new of the machine from it.
   The leaf is CPUID `0x80000008`: EAX has this width and the linear one (48), and every other bit of the leaf (features, core counts) is zero.
2. **Only where it is needed.** A setting of up to 51 GB fits in 36 bits, and there the table stays what it was, without the leaf. 32-bit programs, whose memory ends at 4 GB, never see it.
3. **The limit is the machine's.** The setting takes 1 to 512 GB, as much as the largest reservation area has addresses for.
   Three things lower it, each with a warning:
   the session's and the cgroups' memory limits, the machine's memory (both as before, `cgroup::memory_bound`), and now the machine's physical addresses (`VmBackend::phys_bits`:
   what KVM supports for guests, bits 23 to 16 of the leaf where they are narrower than the processor's).
   The default stays 3 GB, and the session's default limit of 8 GB still leaves a program 5: whoever wants more says so with both settings.
   Past 64 GB the area needs raising too (`high-memory.area`): it is the address space the memory is used in, and Warpine warns when it is the smaller.
4. **The regions stay as they are**, 4 GB each from guest-physical 16 GB, now up to 128 of them, each added when a commit needs it.

By the twelve factors (https://12factor.net/): the amount is configuration, kept in the environment and the settings file (factor III), and one program behaves alike on every machine that can hold it (factor X), as its CPU tells it of its memory and not of the processor.

## Considered

- **The machine's own width in every program's table:** simpler, one table for all. It tells every program a trait of the processor, and the table of programs that need nothing changes.
- **Another place for the regions, below 64 GB:** there are 13 GB between the low memory and the first added region, partly used (shared graphics memory). It would move the limit a little and keep it.
- **Passing the machine's whole CPUID:** what other hypervisors do. It undoes ADR-0131 and ADR-0180.

## Consequences

- More than 48 GB can be used where the machine has them.
- A program that reads CPUID can tell that it may use more than 51 GB, to a power of two.
- On processors whose guests have 39 bits (many Intel desktop ones), the limit is 499 GB; no such machine takes that much memory.

**Warpine's choices (unverified):** the width told, and when; 512 GB as the most; the order of the limits.

**Sources:** Intel, *Software Developer's Manual*, Vol. 2A, CPUID, leaf 80000008H; AMD, *APM* Vol. 3, "Function 8000_0008h" (GuestPhysAddrSize); the Linux kernel's *KVM API* documentation (`KVM_GET_SUPPORTED_CPUID`, `KVM_SET_CPUID2`).

**Tests:**
`we_ext.rs`'s `frames_and_address_widths_agree` (the limit at each width) and `the_frames_are_as_many_as_the_host_set` (a machine of 37 bits);
`kvm_backend.rs`'s `the_machines_address_width_is_read_from_its_leaf`, `a_program_sees_the_width_of_its_memory_alone` and `code_reaches_memory_past_36_bits`, which runs code on this machine's KVM that writes and reads memory at guest-physical 64 GB and reads the width from CPUID (it shows that such memory works, not that the leaf is needed:
with nested paging the processor does not hold a guest to its CPUID's width); `we_big_test commit` with 56 GB, which is all committed on a machine that has them and lowered with a warning on another.

**Not tested:** more than 48 GB in use at once. Memory is handed out in the order it is touched, so a test would have to fill 48 GB first, more than a test should take of a machine.
