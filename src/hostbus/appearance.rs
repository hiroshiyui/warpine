// SPDX-License-Identifier: GPL-3.0-or-later
//
// What the user set for the host desktop's look, through the Settings
// portal (https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html):
// so far whether motion is to be reduced (ADR-0216, decision 7). Read only.

use super::message::{Value, Writer};
use super::HostBus;
use std::io;

const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";

/// The portal's own key: a `u`, 1 for reduced motion; any other value,
/// one not known included, is no preference.
const REDUCED_MOTION: (&str, &str) = ("org.freedesktop.appearance", "reduced-motion");
const REDUCED: u32 = 1;
/// GNOME's switch, a `b`, for a portal that does not know the key above.
const ENABLE_ANIMATIONS: (&str, &str) = ("org.gnome.desktop.interface", "enable-animations");

/// The setting `key` of a namespace; `None` when the portal answered but
/// has none.
fn read(bus: &mut HostBus, (namespace, key): (&str, &str)) -> io::Result<Option<Value>> {
    let mut w = Writer::default();
    w.string(namespace);
    w.string(key);
    // `ReadOne` came with the interface's version 2; `Read`, deprecated
    // since, puts one variant more around the value.
    for member in ["ReadOne", "Read"] {
        match bus.call(PORTAL_NAME, PORTAL_PATH, SETTINGS, member, "ss", &w.buf) {
            Ok(reply) => {
                let mut value = reply.body.into_iter().next();
                while let Some(Value::Variant(inner)) = value { value = Some(*inner); }
                return Ok(value);
            }
            // An error reply: no such key, or no such method.
            Err(e) if e.kind() == io::ErrorKind::Other => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Whether the user asks the host's desktop for less motion; `None` when
/// the host does not say. An error is a bus that failed or did not answer
/// in time.
pub fn reduced_motion(bus: &mut HostBus) -> io::Result<Option<bool>> {
    if let Some(Value::U32(v)) = read(bus, REDUCED_MOTION)? { return Ok(Some(v == REDUCED)); }
    Ok(match read(bus, ENABLE_ANIMATIONS)? {
        Some(Value::Bool(on)) => Some(!on),
        _ => None,
    })
}
