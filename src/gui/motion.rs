// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether windows and menus are drawn in motion (ADR-0216, decision 7):
//! what the user set for Warpine ([`ANIMATIONS_ENV`], which the option and
//! `settings.toml` fill), else what they set for the host's desktop, else
//! yes. The host is asked on a thread, so nothing waits for it, and until
//! it has answered nothing moves: one who asked for less motion sees none.

use std::io;
use std::sync::mpsc::{Receiver, TryRecvError};

use super::effects::{enabled, ANIMATIONS_ENV};
use crate::hostbus::{appearance, HostBus};

/// The switch.
#[derive(Debug)]
pub enum Motion {
    /// Decided, and told.
    Told,
    /// Decided.
    Known(bool),
    /// The host is asked; it sends whether to move.
    Asked(Receiver<bool>),
}

impl Motion {
    pub fn from_env() -> Motion {
        Motion::of(std::env::var(ANIMATIONS_ENV).ok().as_deref(), || {
            HostBus::session().and_then(|mut bus| appearance::reduced_motion(&mut bus))
        })
    }

    /// By `value` of the variable, else by `reduced`, which asks the host
    /// for its reduced-motion preference.
    fn of(value: Option<&str>, reduced: impl FnOnce() -> io::Result<Option<bool>> + Send + 'static) -> Motion {
        if let Some(on) = enabled(value) { return Motion::Known(on); }
        let (tx, rx) = std::sync::mpsc::channel();
        let asked = std::thread::Builder::new().name("host-motion".into()).spawn(move || {
            let reduced = reduced().unwrap_or_else(|e| {
                log::info!("[GUI] the host's reduced-motion preference is not known: {e}");
                None
            });
            if reduced == Some(true) { log::info!("[GUI] the host asks for reduced motion: no window effects"); }
            let _ = tx.send(reduced != Some(true));
        });
        if asked.is_err() { Motion::Known(true) } else { Motion::Asked(rx) }
    }

    /// Whether to move, told once, as soon as it is decided.
    pub fn decided(&mut self) -> Option<bool> {
        let on = match self {
            Motion::Told => return None,
            Motion::Known(on) => *on,
            Motion::Asked(rx) => match rx.try_recv() {
                Ok(on) => on,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => true,
            },
        };
        *self = Motion::Told;
        Some(on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The answer, waited for.
    fn answer(mut m: Motion) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Some(on) = m.decided() {
                assert_eq!(m.decided(), None, "told once");
                return on;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no answer");
    }

    #[test]
    fn the_users_own_setting_is_before_the_hosts() {
        for (value, on) in [("on", true), ("off", false)] {
            assert_eq!(answer(Motion::of(Some(value), || panic!("the host is not asked"))), on);
        }
        for value in [None, Some("")] {
            assert!(!answer(Motion::of(value, || Ok(Some(true)))), "reduced on the host");
            assert!(answer(Motion::of(value, || Ok(Some(false)))));
            assert!(answer(Motion::of(value, || Ok(None))), "the host does not say");
            assert!(answer(Motion::of(value, || Err(io::ErrorKind::TimedOut.into()))));
        }
    }

    /// Nothing moves before the host has answered.
    #[test]
    fn it_is_not_decided_while_the_host_is_asked() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let mut m = Motion::of(None, move || { let _ = wait.recv(); Ok(None) });
        assert_eq!(m.decided(), None);
        go.send(()).unwrap();
        assert!(answer(m));
    }
}
