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
//!
//! An alias lives as long as the memory it names: when the program frees
//! an object of the area (`DosFreeMem`), the aliases of every address in
//! it are released (`Aliases::release`, ADR-0213 addendum, round
//! twenty-nine), and a word still holding one names no memory, as a
//! pointer into freed memory does. Their steps are given out again only
//! once the table has no step left that was never used.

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

/// A process's aliases: each address once, kept until the memory it
/// names is freed (a word holding one may be read back at any time
/// before).
#[derive(Default)]
pub struct Aliases {
    /// An address's alias, and how many steps of the table it has: one,
    /// or a run for a longer object ([`Aliases::spanning`]).
    by_address: HashMap<u64, (u32, usize)>,
    /// Each step's address and the address its run began at; None for
    /// one released.
    addresses: Vec<Option<(u64, u64)>>,
    /// How many steps are released, and that none lies below this one.
    released: usize,
    lowest_released: usize,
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

    /// `steps` entries for `va` and the addresses after it: steps never
    /// used while there are enough, then released ones (a stale word
    /// names no memory for as long as the table allows).
    fn run(&mut self, va: u64, steps: usize) -> Option<u32> {
        va.checked_add(steps as u64 * u64::from(ALIAS_STEP))?;
        let first = if self.addresses.len() + steps <= ALIAS_MAX {
            self.addresses.resize(self.addresses.len() + steps, None);
            self.addresses.len() - steps
        } else if let Some(first) = self.released_run(steps) {
            self.released -= steps;
            if first == self.lowest_released { self.lowest_released += steps; }
            first
        } else {
            // Logged when not even one step is left (code review: a run
            // that did not fit said so while single steps still did).
            if !self.full_logged && self.addresses.len() >= ALIAS_MAX && self.released == 0 {
                self.full_logged = true;
                tracing::warn!("the stand-ins for pointers into the reservation area are used up ({ALIAS_MAX}): further ones are refused");
            }
            return None;
        };
        for (i, slot) in self.addresses[first..first + steps].iter_mut().enumerate() {
            *slot = Some((va + i as u64 * u64::from(ALIAS_STEP), va));
        }
        let alias = ALIAS_BASE + ALIAS_STEP * first as u32;
        self.by_address.insert(va, (alias, steps));
        Some(alias)
    }

    /// How many steps hold an address (tests).
    #[cfg(test)]
    pub(crate) fn made(&self) -> usize {
        self.addresses.len() - self.released
    }

    /// The first of `steps` released steps in a row, if there are such.
    fn released_run(&self, steps: usize) -> Option<usize> {
        if self.released < steps { return None; }
        let mut run = 0;
        for (i, slot) in self.addresses.iter().enumerate().skip(self.lowest_released) {
            run = if slot.is_none() { run + 1 } else { 0 };
            if run == steps { return Some(i + 1 - steps); }
        }
        None
    }

    /// The memory from `start` to `end` is freed: every run that began
    /// in it is released whole, its steps free for others, also the
    /// steps that name addresses past `end` and a run the address has
    /// since replaced. A run that began outside keeps all its steps (its
    /// object is not the one freed). (Code review: a run across the end
    /// of its block left its later steps behind for good.)
    pub(crate) fn release(&mut self, start: u64, end: u64) {
        if self.addresses.len() == self.released { return; }
        let freed = |va: &u64| (start..end).contains(va);
        self.by_address.retain(|va, _| !freed(va));
        for (i, slot) in self.addresses.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|(_, began)| freed(began)) {
                *slot = None;
                self.lowest_released = if self.released == 0 { i } else { self.lowest_released.min(i) };
                self.released += 1;
            }
        }
    }

    /// The address `word` stands for: an alias's, or one up to
    /// [`ALIAS_STEP`] bytes into it; None for one released.
    fn resolve(&self, word: u32) -> Option<u64> {
        if !(ALIAS_BASE..ALIAS_END).contains(&word) { return None; }
        let off = word - ALIAS_BASE;
        let (va, _) = (*self.addresses.get((off / ALIAS_STEP) as usize)?)?;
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
        assert_eq!(a.released_run(1), None);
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
        assert_eq!(a.released, 0);
        assert_eq!(a.resolve(long + 3 * ALIAS_STEP), Some(va + 3 * u64::from(ALIAS_STEP)));
        assert_eq!(a.resolve(long + 0x2FF), Some(va + 0x2FF));
        assert_eq!(a.of(va), Some(long), "the address's alias from then on");
        assert_eq!(a.resolve(short + 4), Some(va + 4), "the earlier one still resolves");
        assert_eq!(a.spanning(va, 2 * ALIAS_STEP), Some(long), "long enough already");
        assert_eq!(a.spanning(va, ALIAS_STEP * ALIAS_MAX as u32), None, "no room for such a run");
        assert_eq!(a.of(va), Some(long));
    }

    /// Freed memory's aliases are released: they resolve to nothing, the
    /// address gets a new one, and a full table is filled again from the
    /// released steps (ADR-0213 addendum, round twenty-nine).
    #[test]
    fn freed_memorys_aliases_are_released_and_their_steps_reused() {
        let mut a = Aliases::default();
        let (block, other) = (0x80_0000_0000u64, 0x90_0000_0000u64);
        let half = ALIAS_MAX as u64 / 2;
        for i in 0..half { assert!(a.of(block + i * 8).is_some()); }
        for i in 0..half { assert!(a.of(other + i * 8).is_some()); }
        assert_eq!(a.of(0xA0_0000_0000), None, "full");
        let stale = a.of(block + 16).unwrap();
        a.release(block, block + 0x10_0000);
        assert_eq!(a.released, half as usize);
        assert_eq!(a.resolve(stale), None, "a word still holding one names no memory");
        let others = a.of(other).unwrap();
        assert_eq!(a.resolve(others), Some(other), "the other object's stay");
        // The table fills again, from the released steps, runs too.
        let long = a.spanning(0xA0_0000_0000, 3 * ALIAS_STEP).unwrap();
        assert_eq!(long, ALIAS_BASE, "the first three released steps");
        assert_eq!(a.resolve(long + 2 * ALIAS_STEP + 1), Some(0xA0_0000_0000 + 2 * u64::from(ALIAS_STEP) + 1));
        for i in 3..half { assert!(a.of(block + i * 8).is_some(), "{i}"); }
        assert_eq!((a.released, a.of(0xB0_0000_0000)), (0, None), "full again");
        // Several times over: nothing is lost.
        for _ in 0..3 {
            a.release(other, other + 0x10_0000);
            assert_eq!(a.released, half as usize);
            for i in 0..half { assert!(a.of(other + i * 8).is_some()); }
        }
    }

    /// `DosFreeMem` of an object in the area releases its stand-ins: a
    /// kept word names no memory then, and the other object's stay.
    #[test]
    fn freeing_area_memory_releases_its_stand_ins() {
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let (mut one, mut two) = (0u64, 0u64);
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { one = v; true }), NO_ERROR);
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { two = v; true }), NO_ERROR);
        let (first, last) = (l.alias_lower(one).unwrap(), l.alias_lower(one + 0x1FF0).unwrap());
        let long = l.alias_span(first, 0x400);
        let others = l.alias_lower(two + 8).unwrap();
        assert_eq!((l.alias_address(first), l.alias_address(long + 0x300)), (Some(one), Some(one + 0x300)));
        assert_eq!(l.ext_free_mem(l.ext_offset(one).unwrap()), NO_ERROR);
        assert_eq!((l.alias_address(first), l.alias_address(last), l.alias_address(long)), (None, None, None));
        assert_eq!(l.alias_ptr(first), GuestPtr::narrow(first), "no memory: nothing below 4 GB is there");
        assert_eq!(l.alias_address(others), Some(two + 8));
        assert_eq!(l.shared.we_aliases.lock_or_recover().released, 1 + 1 + 4);
    }

    /// A run for an object that began before the freed memory keeps its
    /// steps; an address's earlier, shorter alias goes with its memory.
    #[test]
    fn a_release_takes_whole_runs_only() {
        let mut a = Aliases::default();
        let va = 0x80_0000_0F00u64;
        let short = a.of(va + 0x200).unwrap();
        let long = a.spanning(va, 4 * ALIAS_STEP).unwrap();
        let relong = a.spanning(va + 0x200, 2 * ALIAS_STEP).unwrap();
        a.release(va + 0x100, va + 0x1000);
        assert_eq!(a.resolve(long + 3 * ALIAS_STEP), Some(va + 0x300), "begun before: whole");
        assert_eq!((a.resolve(short), a.resolve(relong)), (None, None));
        assert_eq!(a.released, 3);
        a.release(0, u64::MAX);
        assert_eq!(a.released, a.addresses.len());
        assert!(a.by_address.is_empty());
        a.release(0, u64::MAX);

        // A run across the end of its block (an object the program says
        // is longer than its memory): the next block's free leaves it,
        // its own block's takes all of it.
        let mut a = Aliases::default();
        let (block, next) = (0x80_0000_0000u64, 0x80_0000_1000u64);
        let across = a.spanning(next - 0x100, 4 * ALIAS_STEP).unwrap();
        a.release(next, next + 0x1000);
        assert_eq!((a.released, a.resolve(across + 3 * ALIAS_STEP)), (0, Some(next + 0x200)));
        a.release(block, next);
        assert_eq!((a.released, a.resolve(across), a.resolve(across + ALIAS_STEP)), (4, None, None));
    }
}
