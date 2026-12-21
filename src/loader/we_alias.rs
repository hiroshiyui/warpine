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
//!
//! A stand-in also lives no longer than what keeps it (round
//! thirty-six): each run notes its keepers ([`Keeper`]), the one current
//! on its thread when it was made or found again. A message to a
//! built-in window makes that window the keeper (`with_builtin_message`),
//! a call that creates its keeper (`WinCreateHelpInstance`) makes the
//! window it returns one, and a run whose last keeper goes is released
//! as freed memory's are: a window destroyed (`release_kept_by`), a SOM
//! object freed (`release_object`). A stand-in made with no keeper known
//! ([`Keeper::Memory`]: SOM's and the bus's arguments, a standard
//! dialog's structure) stays until its memory is freed, as before.
//! Unverified, Warpine's own design.

use std::cell::Cell;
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

/// What keeps a stand-in: as long as one of a run's keepers is there,
/// the run stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keeper {
    /// No keeper known: the run stays until its memory is freed.
    Memory,
    /// A window (a built-in control, a help instance): released when it
    /// is destroyed.
    Window(u32),
    /// A call that creates its keeper, while it runs: handed to what it
    /// created when it returns (`Aliases::hand_over`).
    Call(u64),
}

thread_local! {
    /// The keeper of the stand-ins this thread makes now.
    static KEEPER: Cell<Keeper> = const { Cell::new(Keeper::Memory) };
}

/// Run `f` with `k` as the keeper of the stand-ins it makes or finds
/// again; the keeper before comes back after, also when `f` unwinds.
pub(crate) fn with_keeper<R>(k: Keeper, f: impl FnOnce() -> R) -> R {
    struct Restore(Keeper);
    impl Drop for Restore {
        fn drop(&mut self) { KEEPER.with(|c| c.set(self.0)); }
    }
    let _restore = Restore(KEEPER.with(|c| c.replace(k)));
    f()
}

/// A new [`Keeper::Call`]'s number.
pub(crate) fn next_call() -> u64 {
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn current_keeper() -> Keeper {
    KEEPER.with(Cell::get)
}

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
    /// Each run, by its first step: how many steps it has, and its
    /// keepers (round thirty-six).
    runs: HashMap<usize, (usize, Vec<Keeper>)>,
}

impl Aliases {
    /// The alias of `va`, made at its first use; None once the table is full.
    fn of(&mut self, va: u64) -> Option<u32> {
        self.of_kept(va, current_keeper())
    }

    /// [`Self::of`], kept by `k`.
    fn of_kept(&mut self, va: u64, k: Keeper) -> Option<u32> {
        if let Some(&(a, _)) = self.by_address.get(&va) {
            self.keep(a, k);
            return Some(a);
        }
        self.run(va, 1, k)
    }

    /// `k` keeps the run alias `a` begins, too.
    fn keep(&mut self, a: u32, k: Keeper) {
        let first = ((a - ALIAS_BASE) / ALIAS_STEP) as usize;
        if let Some((_, keepers)) = self.runs.get_mut(&first)
            && !keepers.contains(&k) { keepers.push(k); }
    }

    /// An alias of `va` that stands for `len` bytes there: a run of the
    /// table's steps, so that an address counted from the alias is counted
    /// in the object. The address's alias from then on; an earlier, shorter
    /// one still resolves.
    fn spanning(&mut self, va: u64, len: u32) -> Option<u32> {
        let steps = len.div_ceil(ALIAS_STEP).max(1) as usize;
        let k = current_keeper();
        match self.by_address.get(&va) {
            Some(&(a, has)) if has >= steps => {
                self.keep(a, k);
                Some(a)
            }
            _ => self.run(va, steps, k),
        }
    }

    /// `steps` entries for `va` and the addresses after it: steps never
    /// used while there are enough, then released ones (a stale word
    /// names no memory for as long as the table allows).
    fn run(&mut self, va: u64, steps: usize, k: Keeper) -> Option<u32> {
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
        self.runs.insert(first, (steps, vec![k]));
        Some(alias)
    }

    /// The `steps` steps from `first` are free for others.
    fn free_steps(&mut self, first: usize, steps: usize) {
        for slot in &mut self.addresses[first..first + steps] {
            if slot.take().is_some() { self.released += 1; }
        }
        self.lowest_released = if self.released == steps { first } else { self.lowest_released.min(first) };
    }

    /// Every run's keepers that `gone` names are no longer there: a run
    /// left with none is released, its steps free for others and a word
    /// still holding it no memory.
    pub(crate) fn release_kept(&mut self, gone: impl Fn(Keeper) -> bool) {
        self.replace_keeper(|k| if gone(k) { None } else { Some(k) });
    }

    /// Each keeper `k` of every run becomes `to(k)`, None for one that
    /// is gone; a run left with none is released.
    fn replace_keeper(&mut self, to: impl Fn(Keeper) -> Option<Keeper>) {
        let mut done = Vec::new();
        for (&first, (steps, keepers)) in &mut self.runs {
            // In place, no allocation for a run that stays as it is (code
            // review: every window destroyed walked the table this way).
            let mut i = 0;
            while i < keepers.len() {
                match to(keepers[i]) {
                    Some(k) if keepers[..i].contains(&k) => { keepers.remove(i); }
                    Some(k) => { keepers[i] = k; i += 1; }
                    None => { keepers.remove(i); }
                }
            }
            if keepers.is_empty() { done.push((first, *steps)); }
        }
        for (first, steps) in done {
            self.runs.remove(&first);
            let alias = ALIAS_BASE + ALIAS_STEP * first as u32;
            if let Some((va, _)) = self.addresses[first]
                && self.by_address.get(&va).is_some_and(|&(a, _)| a == alias) { self.by_address.remove(&va); }
            self.free_steps(first, steps);
        }
    }

    /// The call `call` returned: what it kept is kept by `to` from now
    /// on (the window it created), or by nothing (it created none).
    pub(crate) fn hand_over(&mut self, call: u64, to: Option<Keeper>) {
        self.replace_keeper(|k| if k == Keeper::Call(call) { to } else { Some(k) });
    }

    /// The object whose stand-in is `word` is freed (`somFree`): the
    /// runs for its address go, whoever keeps them, as freed memory's do.
    /// Stand-ins of addresses further into it stay: its memory may be the
    /// program's still. Nothing for a word that is no stand-in, or one a
    /// few bytes into a step (it names a part); a word at a run's later
    /// step names the address there, whose runs go.
    pub(crate) fn release_object(&mut self, word: u32) {
        if !(ALIAS_BASE..ALIAS_END).contains(&word) || !(word - ALIAS_BASE).is_multiple_of(ALIAS_STEP) { return; }
        let Some(va) = self.resolve(word) else { return };
        self.release(va, va.saturating_add(1));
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
        let addresses = &self.addresses;
        self.runs.retain(|&first, _| !addresses[first].as_ref().is_some_and(|(_, began)| freed(began)));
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

    /// The windows destroyed since the last look
    /// (`WindowManager::destroyed`) keep no stand-in any more: the runs
    /// only they kept are released (round thirty-six). Called with no
    /// lock held, after a window's destruction ends.
    pub(crate) fn release_kept_by_destroyed(&self) {
        let gone = std::mem::take(&mut self.shared.window_mgr.lock_or_recover().destroyed);
        if gone.is_empty() { return; }
        let gone: std::collections::HashSet<u32> = gone.into_iter().collect();
        self.shared.we_aliases.lock_or_recover().release_kept(|k| matches!(k, Keeper::Window(h) if gone.contains(&h)));
    }

    /// Run `f`, a call that creates the keeper of what it keeps, with a
    /// keeper of its own; when it returns, what it kept is kept by what
    /// `created` names from its result: a window (nothing, when it is no
    /// window: the call created none), or [`Keeper::Memory`] for a result
    /// that does not tell.
    pub(crate) fn with_created_keeper<R>(&self, f: impl FnOnce() -> R, created: impl FnOnce(&R) -> Keeper) -> R {
        let call = next_call();
        let r = with_keeper(Keeper::Call(call), f);
        let to = match created(&r) {
            Keeper::Window(h) => (h != 0 && self.shared.window_mgr.lock_or_recover().get_window(h).is_some()).then_some(Keeper::Window(h)),
            k => Some(k),
        };
        self.shared.we_aliases.lock_or_recover().hand_over(call, to);
        r
    }

    /// The SOM object whose stand-in is `obj` is freed: the stand-ins of
    /// its memory go (`Aliases::release_object`).
    pub(crate) fn release_object_stand_ins(&self, obj: u32) {
        self.shared.we_aliases.lock_or_recover().release_object(obj);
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

    /// Round thirty-six: a run stays while one of its keepers is there;
    /// one kept by nothing known stays until its memory is freed.
    #[test]
    fn a_run_goes_with_its_last_keeper() {
        let mut a = Aliases::default();
        let va = 0x80_0000_1000u64;
        let both = a.of_kept(va, Keeper::Window(1)).unwrap();
        assert_eq!(a.of_kept(va, Keeper::Window(2)), Some(both), "found again: kept by both");
        let alone = a.of_kept(va + 0x40, Keeper::Window(1)).unwrap();
        let pinned = a.of_kept(va + 0x80, Keeper::Memory).unwrap();
        a.release_kept(|k| k == Keeper::Window(1));
        assert_eq!((a.resolve(both), a.resolve(alone), a.resolve(pinned)), (Some(va), None, Some(va + 0x80)));
        assert_eq!(a.of_kept(va + 0x40, Keeper::Window(3)).map(|w| a.resolve(w)), Some(Some(va + 0x40)), "made again");
        a.release_kept(|k| matches!(k, Keeper::Window(_)));
        assert_eq!((a.resolve(both), a.made()), (None, 1), "only the pinned one is left");
        a.release(va, va + 0x1000);
        assert_eq!(a.made(), 0);
        assert!(a.runs.is_empty() && a.by_address.is_empty());
    }

    /// More stand-ins than the table has, inside one long-lived object,
    /// made by keepers that come and go; a table filled with kept ones
    /// refuses the next (None: the call fails as for no memory), and
    /// gives one again once a keeper goes.
    #[test]
    fn keepers_that_go_leave_room_for_more_than_the_table() {
        let mut a = Aliases::default();
        let object = 0x80_0000_0000u64;
        let mut made = 0usize;
        for window in 0..5u32 {
            for i in 0..ALIAS_MAX as u64 / 4 {
                let va = object + (u64::from(window) * ALIAS_MAX as u64 / 4 + i) * 8;
                assert!(a.of_kept(va, Keeper::Window(window)).is_some(), "window {window}, {i}");
                made += 1;
            }
            a.release_kept(|k| k == Keeper::Window(window));
            assert_eq!(a.made(), 0);
        }
        assert!(made > ALIAS_MAX);
        // Kept ones fill it: the next is refused.
        for i in 0..ALIAS_MAX as u64 { assert!(a.of_kept(object + i * 8, Keeper::Window(9)).is_some()); }
        assert_eq!(a.of_kept(object + 0x100_0000, Keeper::Window(9)), None, "full: refused");
        a.release_kept(|k| k == Keeper::Window(9));
        assert!(a.of_kept(object + 0x100_0000, Keeper::Window(10)).is_some(), "room again");
    }

    /// A call's own keeper is handed to the window it created, or to
    /// nothing; a run also kept by another stays.
    #[test]
    fn a_calls_stand_ins_are_handed_to_what_it_created() {
        let mut a = Aliases::default();
        let va = 0x80_0000_2000u64;
        let given = a.of_kept(va, Keeper::Call(7)).unwrap();
        let shared = a.of_kept(va + 0x40, Keeper::Call(7)).unwrap();
        a.of_kept(va + 0x40, Keeper::Window(5));
        let other = a.of_kept(va + 0x80, Keeper::Call(8)).unwrap();
        a.hand_over(7, Some(Keeper::Window(4)));
        assert_eq!(a.runs[&0].1, vec![Keeper::Window(4)]);
        a.hand_over(8, None);
        assert_eq!((a.resolve(given), a.resolve(shared), a.resolve(other)), (Some(va), Some(va + 0x40), None));
        a.release_kept(|k| k == Keeper::Window(4));
        assert_eq!((a.resolve(given), a.resolve(shared)), (None, Some(va + 0x40)));
    }

    /// A freed object's runs for its address go, whoever keeps them;
    /// stand-ins further into it, and a word into a run's later step,
    /// release nothing.
    #[test]
    fn a_freed_objects_runs_go() {
        let mut a = Aliases::default();
        let va = 0x80_0000_3000u64;
        let short = a.of_kept(va, Keeper::Window(1)).unwrap();
        let long = with_keeper(Keeper::Memory, || a.spanning(va, 3 * ALIAS_STEP)).unwrap();
        let inside = a.of_kept(va + 0x10, Keeper::Memory).unwrap();
        a.release_object(long + ALIAS_STEP);
        a.release_object(NO_MEMORY);
        assert_eq!(a.made(), 1 + 3 + 1);
        a.release_object(long);
        assert_eq!((a.resolve(short), a.resolve(long), a.resolve(inside)), (None, None, Some(va + 0x10)));
        assert_eq!(a.made(), 1);
    }

    /// A call that creates a window (`WinCreateHelpInstance`): its
    /// stand-ins are the window's, released when it is destroyed; one that
    /// created none keeps none.
    #[test]
    fn a_created_windows_stand_ins_go_when_it_is_destroyed() {
        use crate::loader::constants::{HWND_OBJECT, NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let made = || l.shared.we_aliases.lock_or_recover().made();
        let (h, word) = l.with_created_keeper(|| {
            let word = l.alias_lower(far).unwrap();
            (l.shared.window_mgr.lock_or_recover().create_window("Help".into(), HWND_OBJECT, 0), word)
        }, |&(h, _)| Keeper::Window(h));
        assert_eq!((made(), l.alias_address(word)), (1, Some(far)));
        l.shared.window_mgr.lock_or_recover().destroy_window(h);
        l.release_kept_by_destroyed();
        assert_eq!((made(), l.alias_address(word)), (0, None));
        let none = l.with_created_keeper(|| l.alias_lower(far + 8).unwrap(), |_| Keeper::Window(0));
        assert_eq!((made(), l.alias_address(none)), (0, None), "it created none");
        let unknown = l.with_created_keeper(|| l.alias_lower(far + 16).unwrap(), |_| Keeper::Memory);
        assert_eq!(l.alias_address(unknown), Some(far + 16), "a result that does not tell: kept");
    }

    /// The thread's keeper comes back after `with_keeper`, also when its
    /// work unwinds.
    #[test]
    fn the_keeper_before_comes_back() {
        assert_eq!(current_keeper(), Keeper::Memory);
        with_keeper(Keeper::Window(1), || {
            assert_eq!(current_keeper(), Keeper::Window(1));
            let _ = std::panic::catch_unwind(|| with_keeper(Keeper::Window(2), || panic!("unwinds")));
            assert_eq!(current_keeper(), Keeper::Window(1));
        });
        assert_eq!(current_keeper(), Keeper::Memory);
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
