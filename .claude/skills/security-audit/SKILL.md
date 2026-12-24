---
name: security-audit
description: Perform project-wide security audits focused on KVM hypervisor escape, guest memory safety, and dependency vulnerabilities.
---

Report before changing anything.

1. **Dependencies:** `cargo audit` and `cargo deny check`. A Critical or High finding is a blocker; note a remedy for the others.
2. **Static analysis:** `cargo clippy -- -W clippy::all -W clippy::pedantic`, looking for overflow in address arithmetic, unchecked indexing, and `unwrap` / `expect` on guest input.
3. **Hypervisor escape:** read every `unsafe` block in `src/`. Guest addresses reach host memory only through the bounds-checked accessors (`guest_mem`, `guest_ptr`), at both widths; KVM results are checked; descriptors and page tables cannot be made to reach outside the guest's memory or Warpine's protected area; API traps count only from ring 3.
4. **Guest-controlled input:** follow registers, stack and structures from the VMEXIT into host code. Lengths capped before allocation, ordinals and indexes range-checked, paths resolved beneath the drive's root, parsers fuzzed.
5. **Around the guest:** the Landlock policy, the seccomp lists, namespaces and package grants still match what the code opens and calls; clients of the desktop server, the bus and the input service are not trusted.
6. **Clean room:** no proprietary binaries or disassembly: `file vendor/**/* samples/**/* 2>/dev/null | grep -vE 'text|directory|makefile|script|source'`.
7. **Report** by severity (Critical, High, Medium, Low): file and line, the weakness, the remedy. After the user has seen it, fix Critical and High at once and put the rest into `doc/TODOs.md`.
