// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Extension trait for Mutex that recovers from poisoned locks instead of panicking.
/// If a thread panics while holding a lock, the data is still accessible.
/// [`Ordered`] mutexes take it too, with their own guard.
pub trait MutexExt<T> {
    type Guard<'a> where Self: 'a;
    fn lock_or_recover(&self) -> Self::Guard<'_>;
}

impl<T> MutexExt<T> for Mutex<T> {
    type Guard<'a> = MutexGuard<'a, T> where T: 'a;
    fn lock_or_recover(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A mutex with a place in `SharedState`'s lock order, checked in debug
/// builds (ADR-0191 rule 5): taking it while the thread holds one of the
/// same or a later level panics there and then, naming both, instead of
/// deadlocking some day. Its `lock_or_recover` recovers from poisoning,
/// as [`MutexExt`]'s does; release builds check nothing.
pub struct Ordered<T> {
    inner: Mutex<T>,
    level: u8,
    name: &'static str,
}

/// The guard of an [`Ordered`] mutex.
pub struct OrderedGuard<'a, T> {
    guard: MutexGuard<'a, T>,
    #[cfg(debug_assertions)]
    level: u8,
}

impl<T> Ordered<T> {
    pub const fn new(value: T, level: u8, name: &'static str) -> Self {
        Ordered { inner: Mutex::new(value), level, name }
    }

    /// Its level in the lock order.
    pub fn level(&self) -> u8 { self.level }

    /// [`MutexExt::lock_or_recover`] as `Mutex::lock`'s shape, for code
    /// written against a plain mutex (`.lock().unwrap()`): never an error.
    pub fn lock(&self) -> Result<OrderedGuard<'_, T>, std::convert::Infallible> {
        Ok(self.lock_or_recover())
    }

    /// The lock if it is free now, its order checked as when it is
    /// taken; `None` while another thread holds it.
    pub fn try_lock(&self) -> Option<OrderedGuard<'_, T>> {
        let guard = match self.inner.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        #[cfg(debug_assertions)]
        order::enter(self.level, self.name);
        Some(OrderedGuard {
            guard,
            #[cfg(debug_assertions)]
            level: self.level,
        })
    }
}

impl<T> MutexExt<T> for Ordered<T> {
    type Guard<'a> = OrderedGuard<'a, T> where T: 'a;
    fn lock_or_recover(&self) -> OrderedGuard<'_, T> {
        #[cfg(debug_assertions)]
        order::enter(self.level, self.name);
        OrderedGuard {
            guard: self.inner.lock().unwrap_or_else(PoisonError::into_inner),
            #[cfg(debug_assertions)]
            level: self.level,
        }
    }
}

impl<T> std::ops::Deref for OrderedGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T { &self.guard }
}

impl<T> std::ops::DerefMut for OrderedGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T { &mut self.guard }
}

impl<T> Drop for OrderedGuard<'_, T> {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        order::leave(self.level);
    }
}

/// Whether this thread holds an [`Ordered`] lock of `level` or later
/// (always false in release builds).
pub fn holds_level(level: u8) -> bool {
    #[cfg(debug_assertions)]
    { order::holds(level) }
    #[cfg(not(debug_assertions))]
    { let _ = level; false }
}

#[cfg(debug_assertions)]
mod order {
    use std::cell::RefCell;

    thread_local! {
        /// The ordered locks this thread holds: level and name.
        static HELD: RefCell<Vec<(u8, &'static str)>> = const { RefCell::new(Vec::new()) };
    }

    pub fn enter(level: u8, name: &'static str) {
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(&(l, held)) = h.iter().find(|&&(l, _)| l >= level) {
                drop(h);
                panic!("lock order (ADR-0191): taking {name} (level {level}) while holding {held} (level {l})");
            }
            h.push((level, name));
        });
    }

    pub fn leave(level: u8) {
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(i) = h.iter().rposition(|&(l, _)| l == level) { h.remove(i); }
        });
    }

    pub fn holds(level: u8) -> bool {
        HELD.with(|h| h.borrow().iter().any(|&(l, _)| l >= level))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_taken_in_order_pass() {
        let (a, b) = (Ordered::new(1, 10, "a"), Ordered::new(2, 20, "b"));
        let ga = a.lock_or_recover();
        assert!(holds_level(10) && !holds_level(11));
        let gb = b.lock_or_recover();
        assert_eq!(*ga + *gb, 3);
        drop(ga);
        assert!(holds_level(20));
        drop(gb);
        assert!(!holds_level(1));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "lock order (ADR-0191): taking a (level 10) while holding b (level 20)")]
    fn a_lock_taken_out_of_order_panics_in_debug_builds() {
        let (a, b) = (Ordered::new(1, 10, "a"), Ordered::new(2, 20, "b"));
        let _gb = b.lock_or_recover();
        let _ga = a.lock_or_recover();
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "taking a (level 10) while holding a (level 10)")]
    fn the_same_lock_twice_panics_instead_of_deadlocking() {
        let a = Ordered::new(1, 10, "a");
        let _g1 = a.lock_or_recover();
        let _g2 = a.lock_or_recover();
    }
}
