//! 32-bit stand-ins for a WE program's pointers into the reservation area
//! (ADR-0213 stage 5b). Warpine's own handling of a control keeps the
//! pointers a program gave it as 32-bit words: a record's `pszText`, a
//! container's title, the `pStorage` of a sort. One into the reservation
//! area has no 32-bit address, so such a word holds an alias: an address
//! in a range that is no memory in any process, which stands for the
//! program's own address and is given back to it whole (`we_raise`).
//!
//! An alias is not memory: `guest_read` and `guest_write` fail on it, as
//! on any address there. Code that follows such a word resolves it first
//! (`Loader::alias_ptr`) and reaches the memory through the `GuestPtr`
//! accessors, which bound it as any other access to the area. Unverified,
//! Warpine's own design.

use std::collections::HashMap;

use super::guest_ptr::{GuestPtr, NO_MEMORY};
use super::mutex_ext::MutexExt;

/// The aliases' range: past [`NO_MEMORY`], below the integer atoms
/// (`0xFFFF_xxxx`), in no region of guest memory.
pub(crate) const ALIAS_BASE: u32 = 0xF810_0000;
/// The addresses one alias takes: a word a few bytes past an aliased
/// pointer (a field of a structure there) resolves into the same memory.
pub(crate) const ALIAS_STEP: u32 = 0x100;
/// The most aliases a process makes; a pointer past them is refused, as
/// every pointer into the area was before.
pub(crate) const ALIAS_MAX: usize = 0x1_0000;
const ALIAS_END: u32 = ALIAS_BASE + ALIAS_STEP * ALIAS_MAX as u32;
const _: () = assert!(ALIAS_BASE > NO_MEMORY && ALIAS_END <= 0xFFFF_0000);

/// A process's aliases: each address once, never forgotten while the
/// process runs (a word holding one may be read back at any time).
#[derive(Default)]
pub struct Aliases {
    /// An address's alias, and how many steps of the table it has: one,
    /// or a run for a longer object ([`Aliases::spanning`]).
    by_address: HashMap<u64, (u32, usize)>,
    addresses: Vec<u64>,
    /// The table filled, and that was logged, once.
    full_logged: bool,
}

impl Aliases {
    /// The alias of `va`, made at its first use; None once the table is full.
    fn of(&mut self, va: u64) -> Option<u32> {
        if let Some(&(a, _)) = self.by_address.get(&va) { return Some(a); }
        self.run(va, 1)
    }

    /// An alias of `va` that stands for `len` bytes there: a run of the
    /// table's steps, so that an address counted from the alias is counted
    /// in the object. The address's alias from then on; an earlier, shorter
    /// one still resolves.
    fn spanning(&mut self, va: u64, len: u32) -> Option<u32> {
        let steps = len.div_ceil(ALIAS_STEP).max(1) as usize;
        match self.by_address.get(&va) {
            Some(&(a, has)) if has >= steps => Some(a),
            _ => self.run(va, steps),
        }
    }

    /// `steps` new entries for `va` and the addresses after it.
    fn run(&mut self, va: u64, steps: usize) -> Option<u32> {
        let end = va.checked_add(steps as u64 * u64::from(ALIAS_STEP));
        if end.is_none() || self.addresses.len() + steps > ALIAS_MAX {
            if !self.full_logged {
                self.full_logged = true;
                tracing::warn!("the stand-ins for pointers into the reservation area are used up ({ALIAS_MAX}): further ones are refused");
            }
            return None;
        }
        let alias = ALIAS_BASE + ALIAS_STEP * self.addresses.len() as u32;
        self.addresses.extend((0..steps as u64).map(|i| va + i * u64::from(ALIAS_STEP)));
        self.by_address.insert(va, (alias, steps));
        Some(alias)
    }

    /// The address `word` stands for: an alias's, or one up to
    /// [`ALIAS_STEP`] bytes into it.
    fn resolve(&self, word: u32) -> Option<u64> {
        if !(ALIAS_BASE..ALIAS_END).contains(&word) { return None; }
        let off = word - ALIAS_BASE;
        let va = *self.addresses.get((off / ALIAS_STEP) as usize)?;
        va.checked_add(u64::from(off % ALIAS_STEP))
    }
}

impl super::Loader {
    /// The 32-bit word Warpine keeps for a WE program's pointer `va`: its
    /// address below 4 GB (the pool's window lowered, `we_lower`), or an
    /// alias for one in the reservation area; None for any other.
    pub(crate) fn alias_lower(&self, va: u64) -> Option<u32> {
        if let Some(low) = self.we_lower(va) { return Some(low); }
        self.ext_offset(va)?;
        self.shared.we_aliases.lock_or_recover().of(va)
    }

    /// `word` as a stand-in for all `len` bytes of the object it names:
    /// for an alias of an object longer than [`ALIAS_STEP`], one that
    /// stands for a run of that length; `word` itself for any other, and
    /// when the table has no room (the object's first bytes are reached).
    pub(crate) fn alias_span(&self, word: u32, len: u32) -> u32 {
        if len <= ALIAS_STEP || !(ALIAS_BASE..ALIAS_END).contains(&word) { return word; }
        let mut aliases = self.shared.we_aliases.lock_or_recover();
        // Its own start only: a word into another alias's bytes names a part.
        if !(word - ALIAS_BASE).is_multiple_of(ALIAS_STEP) { return word; }
        match aliases.resolve(word) {
            Some(va) => aliases.spanning(va, len).unwrap_or(word),
            None => word,
        }
    }

    /// The address a kept word stands for, if it is an alias.
    pub(crate) fn alias_address(&self, word: u32) -> Option<u64> {
        if !(ALIAS_BASE..ALIAS_END).contains(&word) { return None; }
        self.shared.we_aliases.lock_or_recover().resolve(word)
    }

    /// A kept word as a pointer to follow: the program's own address for
    /// an alias, the word itself for any other.
    pub(crate) fn alias_ptr(&self, word: u32) -> GuestPtr {
        self.alias_address(word).map_or(GuestPtr::narrow(word), GuestPtr::wide)
    }

    /// Message parameter `k` (1 or 2) of the message being handled, whose
    /// 32-bit value reads `low`, as a word to keep: an alias for a pointer
    /// into the reservation area (`we_exec::message_pointer`), else `low`.
    pub(crate) fn alias_of_message(&self, k: usize, low: u32) -> u32 {
        match super::we_exec::message_pointer(k, low) {
            GuestPtr::Wide(va) => self.alias_lower(va).unwrap_or(low),
            GuestPtr::Narrow(_) => low,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alias_is_made_once_and_resolves_with_an_offset() {
        let mut a = Aliases::default();
        let va = 0x80_0000_1000u64;
        let first = a.of(va).unwrap();
        assert_eq!(first, ALIAS_BASE);
        assert_eq!(a.of(va), Some(first), "the same address, the same alias");
        let second = a.of(va + 8).unwrap();
        assert_eq!(second, ALIAS_BASE + ALIAS_STEP);
        assert_eq!(a.resolve(first), Some(va));
        assert_eq!(a.resolve(first + 12), Some(va + 12));
        assert_eq!(a.resolve(second + ALIAS_STEP), None, "no such alias yet");
        assert_eq!(a.resolve(NO_MEMORY), None);
        assert_eq!(a.resolve(0x0200_0000), None);
    }

    #[test]
    fn the_table_is_bounded() {
        let mut a = Aliases::default();
        for i in 0..ALIAS_MAX as u64 { assert!(a.of(0x80_0000_0000 + i).is_some()); }
        assert_eq!(a.of(0x90_0000_0000), None);
        assert_eq!(a.of(0x80_0000_0000), Some(ALIAS_BASE), "one already made is still given");
        assert_eq!(a.resolve(ALIAS_END - ALIAS_STEP), Some(0x80_0000_0000 + ALIAS_MAX as u64 - 1));
        assert_eq!(a.resolve(ALIAS_END), None);
    }

    /// A long object's alias is a run of steps: an address counted from
    /// it is counted in the object, and it is the address's alias from
    /// then on.
    #[test]
    fn a_long_object_gets_a_run() {
        let mut a = Aliases::default();
        let va = 0x80_0000_2000u64;
        let short = a.of(va).unwrap();
        let _other = a.of(0x90_0000_0000).unwrap();
        let long = a.spanning(va, 3 * ALIAS_STEP + 1).unwrap();
        assert_ne!(long, short);
        assert_eq!(a.addresses.len(), 2 + 4, "four steps for three and a byte");
        assert_eq!(a.resolve(long + 3 * ALIAS_STEP), Some(va + 3 * u64::from(ALIAS_STEP)));
        assert_eq!(a.resolve(long + 0x2FF), Some(va + 0x2FF));
        assert_eq!(a.of(va), Some(long), "the address's alias from then on");
        assert_eq!(a.resolve(short + 4), Some(va + 4), "the earlier one still resolves");
        assert_eq!(a.spanning(va, 2 * ALIAS_STEP), Some(long), "long enough already");
        assert_eq!(a.spanning(va, ALIAS_STEP * ALIAS_MAX as u32), None, "no room for such a run");
        assert_eq!(a.of(va), Some(long));
    }
}
