// SPDX-License-Identifier: GPL-3.0-or-later
//! A Warpine login session, level 1 (ADR-0206): `warpine --login-session
//! [PROGRAM ARGS…]`, run by `dist/session/warpine-session` under the kiosk
//! compositor cage, which a display manager starts from the
//! `wayland-sessions/warpine.desktop` entry.
//!
//! It asks the display for its size, before any other Warpine process
//! makes a window, and starts the session's program (the installed
//! Workplace Shell's desktop, `WPSHELL /DESKTOP`, unless another is named)
//! with the desktop that size (`WARPINE_DESKTOP_W` / `_H`, which every
//! process of the session reads alike), at the display's scale
//! (`WARPINE_SCALE`), and full screen (`WARPINE_DESKTOP_FULLSCREEN`). The
//! session ends when that program does: the Shell's Shut down ends it, cage
//! then ends and the display manager shows its login screen again.
//!
//! It runs unconfined, as the user's own command: what it starts confines
//! itself. cage holds the display, input and seat, so nothing else changes.

use std::path::{Path, PathBuf};

/// The switch.
pub const LOGIN_SESSION_SWITCH: &str = "--login-session";
/// Set to `1`: the desktop's window is made full screen.
pub const FULLSCREEN_ENV: &str = "WARPINE_DESKTOP_FULLSCREEN";

/// Whether the desktop's window is to be full screen.
pub fn fullscreen() -> bool {
    std::env::var_os(FULLSCREEN_ENV).is_some_and(|v| v == "1")
}

/// The display's size in pels and its scale: its mode's pixels at the
/// session's scale (the display's content scale unless `WARPINE_SCALE`
/// gives one), or `None` without a display.
fn display_pels(env: &dyn Fn(&str) -> Option<String>) -> Option<((u32, u32), f32)> {
    let sdl = sdl3::init().ok()?;
    let video = sdl.video().ok()?;
    let display = video.get_primary_display().ok()?;
    let mode = display.get_mode().ok()?;
    let density = if mode.pixel_density.is_finite() && mode.pixel_density > 0.0 { mode.pixel_density } else { 1.0 };
    let (w, h) = ((mode.w.max(1) as f32 * density) as u32, (mode.h.max(1) as f32 * density) as u32);
    let dp = crate::gui::scale::SessionScale::choose(display.get_content_scale().ok(),
        env(crate::gui::scale::SCALE_ENV).as_deref(), None).dp;
    Some((crate::gui::scale::to_pels(w, h, dp), dp))
}

/// The variables the session's program gets: the desktop's size and scale
/// where the environment (`env`) does not give them, full screen, and a
/// Warpine session of its own (`WARPINE_SESSION=private`: its pipes,
/// services, desktop server and shared tables) unless the environment
/// names one, so it never joins a desktop server the user runs on another
/// seat or VT, whose windows would open there (code review of group D).
pub fn session_env(display: Option<((u32, u32), f32)>, env: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    use crate::loader::npipe::{PIPE_DIR_ENV, SESSION_ENV, SESSION_PRIVATE};
    let mut out = vec![(FULLSCREEN_ENV.to_string(), "1".to_string())];
    if env(SESSION_ENV).is_none() && env(PIPE_DIR_ENV).is_none() {
        out.push((SESSION_ENV.to_string(), SESSION_PRIVATE.to_string()));
    }
    if let Some(((w, h), dp)) = display {
        let (w, h) = (w.clamp(crate::settings::file::MIN_DESKTOP_SIDE, crate::settings::file::MAX_DESKTOP_SIDE),
                      h.clamp(crate::settings::file::MIN_DESKTOP_SIDE, crate::settings::file::MAX_DESKTOP_SIDE));
        for (name, value) in [(crate::settings::DESKTOP_W_ENV, w.to_string()), (crate::settings::DESKTOP_H_ENV, h.to_string()),
                              (crate::gui::scale::SCALE_ENV, format!("{dp}"))] {
            if env(name).is_none() { out.push((name.to_string(), value)); }
        }
    }
    out
}

/// The installed Workplace Shell on drive C at `drive_c`, with `/DESKTOP`.
fn shell_command(drive_c: &Path) -> Option<Vec<String>> {
    let shell = drive_c.join("WARPINE/SHELL/WPSHELL.EXE");
    shell.is_file().then(|| vec![shell.display().to_string(), "/DESKTOP".into()])
}

/// Run the session: `program` (else the installed Shell's desktop) in this
/// process's place, with [`session_env`], so the display manager's signals
/// reach it and its exit code is the session's (code review of group D: a
/// waiting parent passed no signal on); 1 when it cannot be started.
pub fn run(program: &[String]) -> i32 {
    use std::os::unix::process::CommandExt;
    let command = if program.is_empty() {
        match shell_command(&crate::loader::vfs::DriveManager::default_drive_c_path()) {
            Some(c) => c,
            None => {
                eprintln!("warpine {LOGIN_SESSION_SWITCH}: the Workplace Shell is not installed in drive C \
                           (make -C apps install); name a program to run instead");
                return 1;
            }
        }
    } else { program.to_vec() };
    // The settings file's scale counts here as the variable does; its
    // desktop size does not, the display's being the session's.
    let scale = crate::settings::current().values.get("desktop.scale").map(crate::settings::table::text);
    let env = |n: &str| std::env::var(n).ok().or_else(|| scale.clone().filter(|_| n == crate::gui::scale::SCALE_ENV));
    let vars = session_env(display_pels(&env), &env);
    let Ok(exe) = std::env::current_exe() else { return 1 };
    let e = std::process::Command::new(exe).arg(crate::settings::start::END_OF_OPTIONS).args(&command).envs(vars).exec();
    eprintln!("warpine {LOGIN_SESSION_SWITCH}: {}: {e}", PathBuf::from(&command[0]).display());
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_display_s_size_and_scale_unless_given() {
        let none = |_: &str| None;
        let got = session_env(Some(((1920, 1080), 1.5)), &none);
        assert_eq!(got, [(FULLSCREEN_ENV.into(), "1".into()), ("WARPINE_SESSION".into(), "private".into()),
                         ("WARPINE_DESKTOP_W".into(), "1920".into()),
                         ("WARPINE_DESKTOP_H".into(), "1080".into()), ("WARPINE_SCALE".into(), "1.5".into())]);
        let given = |n: &str| (n == "WARPINE_DESKTOP_W").then(|| "800".to_string());
        assert!(!session_env(Some(((1920, 1080), 1.0)), &given).iter().any(|(n, _)| n == "WARPINE_DESKTOP_W"));
        assert_eq!(session_env(None, &none).len(), 2, "no display: full screen and a session alone");
        let joined = |n: &str| (n == "WARPINE_PIPE_DIR").then(|| "/run/x".to_string());
        assert!(!session_env(None, &joined).iter().any(|(n, _)| n == "WARPINE_SESSION"), "a session named is kept");
    }

    #[test]
    fn the_installed_shell_is_the_default() {
        let c = tempfile::tempdir().unwrap();
        assert!(shell_command(c.path()).is_none());
        std::fs::create_dir_all(c.path().join("WARPINE/SHELL")).unwrap();
        std::fs::write(c.path().join("WARPINE/SHELL/WPSHELL.EXE"), b"MZ").unwrap();
        assert_eq!(shell_command(c.path()).unwrap()[1], "/DESKTOP");
    }
}
