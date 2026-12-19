// SPDX-License-Identifier: GPL-3.0-or-later
//! A WE call's arguments, shaped for the handlers, without the loader
//! (ADR-0213 addendum 2026-12-19), so the fuzz target `we_args` reaches
//! them: every value here is the program's. The System V registers and
//! stack slots become the argument words a handler takes (`we_args`), a
//! pointer the address Warpine reaches it at (`lower_address`, ADR-0187)
//! or a refusal, never a cut-short address.

use super::constants::{WE_HIGH_BASE, WE_POOL_ALLOC_END, WE_POOL_BASE, WE_POOL_END};

/// The System V AMD64 psABI's integer argument registers, in order, as
/// `we_args` takes them: RDI, RSI, RDX, RCX, R8, R9; more arguments are on
/// the stack above the return address.
pub const REGISTER_ARGS: usize = 6;
/// The most arguments a WE call passes on (the argument array the
/// handlers' slots read; 16, as the rows' bit masks are `u16`). It was 12,
/// which kept `WinCreateWindow` (13) from WE programs (2026-12-11).
pub const MAX_ARGS: usize = 16;
/// The arguments a registry handler takes (`api_registry::ApiEntry`).
pub const REGISTRY_ARGS: usize = 10;

/// The first `REGISTRY_ARGS` of a WE call's arguments, for a registry handler.
pub fn registry_args(args: [u32; MAX_ARGS]) -> [u32; REGISTRY_ARGS] {
    std::array::from_fn(|i| args[i])
}

/// Why a WE call's arguments were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgError {
    /// Argument `n` is a pointer Warpine does not reach: at or above 4 GB
    /// outside the high-memory window, or at the pool's own addresses
    /// (ADR-0180 point 3, ADR-0187).
    PointerAbove4Gb(usize),
    /// Argument `n` points to data whose 64-bit layout is not defined yet:
    /// only NULL is taken.
    LayoutNotYet(usize),
    /// A stack argument could not be read.
    StackUnreadable(usize),
}

/// The 32-bit argument array the registry's handlers take, from a WE
/// call's System V arguments: `registers` (RDI … R9), then `stack(i)` for
/// argument `REGISTER_ARGS + i`. Pointers (`pointers`, bit per argument)
/// become the guest addresses `lower` gives (below 4 GB as they are, the
/// high-memory window's in the pool, ADR-0187; refused otherwise), those of
/// `null_only` must be NULL; the other values keep their low 32 bits.
pub fn we_args(argc: usize, pointers: u16, null_only: u16, registers: [u64; REGISTER_ARGS],
               stack: impl Fn(usize) -> Option<u64>, lower: &dyn Fn(u64) -> Option<u32>) -> Result<[u32; MAX_ARGS], ArgError> {
    let mut args = [0u32; MAX_ARGS];
    for (i, slot) in args.iter_mut().enumerate().take(argc.min(MAX_ARGS)) {
        let value = match registers.get(i) {
            Some(&v) => v,
            None => stack(i - REGISTER_ARGS).ok_or(ArgError::StackUnreadable(i))?,
        };
        if null_only & (1 << i) != 0 && value != 0 {
            return Err(ArgError::LayoutNotYet(i));
        }
        *slot = if pointers & (1 << i) != 0 && value != 0 {
            lower(value).ok_or(ArgError::PointerAbove4Gb(i))?
        } else {
            value as u32
        };
    }
    Ok(args)
}

/// Whether every argument of `narrow` (bit per argument) fits in 32 bits:
/// a window procedure (code, below 4 GB) or a message parameter, which the
/// host carries as 32 bits (ADR-0188); else the argument it fails at.
pub fn narrow_values_fit(argc: usize, narrow: u16, registers: [u64; REGISTER_ARGS], stack: impl Fn(usize) -> Option<u64>) -> Result<(), ArgError> {
    for i in (0..argc.min(MAX_ARGS)).filter(|i| narrow & (1 << i) != 0) {
        let v = match registers.get(i) { Some(&v) => v, None => stack(i - REGISTER_ARGS).ok_or(ArgError::StackUnreadable(i))? };
        if u32::try_from(v).is_err() { return Err(ArgError::PointerAbove4Gb(i)); }
    }
    Ok(())
}

/// A WE program's address `va` as the guest address Warpine reaches it at
/// (ADR-0187), in a process with the pool or without (`pool`): below 4 GB
/// as it is but the pool's own addresses; in the window, the pool's
/// allocatable part, its pool address; None for any other. Calls lower
/// their pointers through it (`Loader::we_lower`), and the GDB stub its
/// client's addresses (`gdb_stub.rs`).
pub fn lower_address(pool: bool, va: u64) -> Option<u32> {
    if let Ok(low) = u32::try_from(va) {
        return (!(pool && (WE_POOL_BASE..WE_POOL_END).contains(&low))).then_some(low);
    }
    if !pool { return None; }
    let gpa = va.checked_sub(WE_HIGH_BASE)?.checked_add(u64::from(WE_POOL_BASE))?;
    u32::try_from(gpa).ok().filter(|&g| g < WE_POOL_ALLOC_END)
}

/// The SOM call whose parents' sequence comes by value.
pub const SOM_INIT_MI_CLASS: &str = "WrpSOMClass_somInitMIClass";

/// The registry's argument words of SOM call `name` (`SOM_SPECIAL_CALLS`)
/// from a WE caller's `registers` and `stack` slots, its pointers lowered
/// by `lower`; None for one that cannot be.
pub fn som_special_args(name: &str, registers: [u64; REGISTER_ARGS], stack: impl Fn(usize) -> Option<u64>,
                    lower: &dyn Fn(u64) -> Option<u32>) -> Option<[u32; MAX_ARGS]> {
    let mut a = [0u32; MAX_ARGS];
    if name != SOM_INIT_MI_CLASS { return Some(a); }
    // somInitMIClass(self, inheritVars, className, parents (a 24-byte
    // sequence: the stack's first three slots), dataSize, dataAlignment,
    // maxStaticMethods, majorVersion, minorVersion): the registry takes
    // the sequence as three words after className.
    let ptr = |v: u64| if v == 0 { Some(0) } else { lower(v) };
    let [this, inherit, name, size, align, max_static] = registers;
    let words = [ptr(this)?, inherit as u32, ptr(name)?, stack(0)? as u32, stack(1)? as u32, ptr(stack(2)?)?,
                 size as u32, align as u32, max_static as u32, stack(3)? as u32, stack(4)? as u32];
    a[..words.len()].copy_from_slice(&words);
    Some(a)
}

/// A resource's mark in a pointer's place, `MAKELONG(id, 0xFFFF)`, as its
/// 32 bits: zero-extended or sign-extended to 64 (from a signed `LONG`).
pub fn resource_mark(p: u64) -> Option<u32> {
    let low = p as u32;
    (low >> 16 == 0xFFFF && matches!(p >> 32, 0 | 0xFFFF_FFFF)).then_some(low)
}

/// Whether `addr` is canonical in 48-bit long mode: bits 63–47 all equal.
pub fn is_canonical(addr: u64) -> bool {
    let top = addr >> 47;
    top == 0 || top == 0x1_FFFF
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fuzz target `we_args` carries these constants itself
    /// (`fuzz/fuzz_targets/we_args.rs`): a change here changes them there.
    #[test]
    fn the_fuzz_targets_constants_are_these() {
        assert_eq!((WE_POOL_BASE, WE_POOL_END, WE_POOL_ALLOC_END, WE_HIGH_BASE), (0x4000_0000, 0xF000_0000, 0xEFA7_D000, 0x1_0000_0000));
    }

    /// A pointer is lowered or refused, never cut short; the window's
    /// addresses reach the pool's allocatable part alone.
    #[test]
    fn pointers_are_lowered_or_refused() {
        let lower = |v: u64| lower_address(true, v);
        let registers = [WE_HIGH_BASE + 0x10, 0x2_0000_0000_0000, 5, 0, 0, 0];
        assert_eq!(we_args(3, 0b001, 0, registers, |_| None, &lower).unwrap()[..3], [WE_POOL_BASE + 0x10, 0, 5]);
        assert_eq!(we_args(3, 0b011, 0, registers, |_| None, &lower), Err(ArgError::PointerAbove4Gb(1)));
        assert_eq!(we_args(3, 0, 0b100, registers, |_| None, &lower), Err(ArgError::LayoutNotYet(2)));
        assert_eq!(we_args(7, 0, 0, registers, |_| None, &lower), Err(ArgError::StackUnreadable(6)));
        assert_eq!(lower_address(true, u64::from(WE_POOL_BASE)), None, "the pool's own address");
        assert_eq!(lower_address(true, WE_HIGH_BASE + u64::from(WE_POOL_ALLOC_END - WE_POOL_BASE)), None, "its tables");
        assert_eq!(lower_address(false, WE_HIGH_BASE), None);
        assert_eq!(narrow_values_fit(2, 0b10, registers, |_| None), Err(ArgError::PointerAbove4Gb(1)));
    }
}
