// SPDX-License-Identifier: GPL-3.0-or-later

//! The process manager (ADR-0231): the user ends programs in the desktop
//! server's own window, by scripted keys and presses.

use super::*;

const SAMPLE: &str = "samples/pm_processes_test/pm_processes_test.exe";
const KEY: &str = "key ctrl+shift+esc";
/// The colour of an active title bar, and where the process manager's is
/// on a desktop of 1024 × 768.
const TITLE_COLOR: u32 = 0x40_0080;
const TITLE_AT: (usize, usize) = (600, 219);

type Picture = (usize, usize, Vec<u8>);

fn shows_the_window(desktop: &Picture) -> bool { gui_pixel(desktop, TITLE_AT.0, TITLE_AT.1) == TITLE_COLOR }

/// `warpine program args` in `home` under the GUI script `steps` (`{dumpN}`
/// names a picture), to its end: what it and its children said, the
/// desktop server's log, and the pictures.
fn scripted(home: &Path, program: &str, args: &[&str], steps: &str, dumps: usize) -> (String, String, Vec<Picture>) {
    let file = |name: String| home.join(name);
    let mut text = steps.to_string();
    for i in 0..dumps { text = text.replace(&format!("{{dump{i}}}"), file(format!("{i}.ppm")).to_str().unwrap()); }
    std::fs::write(file("script".into()), text).unwrap();
    let said = file("said".into());
    let mut child = Command::new(warpine()).arg(program).args(args)
        .env_remove("WARPINE_DESKTOP").env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_HEADLESS").env_remove("WARPINE_SESSION").env_remove("WARPINE_PIPE_DIR")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H")
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home).envs(PINNED_ENV.iter().copied())
        .env("SDL_VIDEODRIVER", "dummy").env("SDL_AUDIODRIVER", "dummy").env("WARPINE_GUI_SCRIPT", file("script".into()))
        .env("WARPINE_DESKTOP_LOG", file("desktop.log".into())).env("RUST_LOG", "error,warpine::gui::desktop_server=info")
        .stdin(Stdio::null()).stdout(std::fs::File::create(&said).unwrap()).stderr(Stdio::null())
        .spawn().expect("start warpine");
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default().replace('\r', "");
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    // The program may end before the script does, and its children after both.
    while child.try_wait().unwrap().is_none() || !session_processes(home, Some("--desktop-server")).is_empty() {
        if std::time::Instant::now() >= deadline {
            end_session(home);
            let _ = child.wait();
            panic!("{program} did not end:\n{}\n{}", read(&said), read(&file("desktop.log".into())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let pictures = (0..dumps).map(|i| parse_ppm(&std::fs::read(file(format!("{i}.ppm"))).expect("a desktop dump"))).collect();
    (read(&said), read(&file("desktop.log".into())), pictures)
}

/// The processes of `home`'s session that run a program.
fn programs(home: &Path) -> Vec<i32> {
    session_processes(home, None).into_iter().filter(|pid| std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|c| c.split('\0').nth(1).is_some_and(|a| a.to_uppercase().ends_with(".EXE")))).collect()
}

/// One that refuses to close, one that hangs, some with children and some
/// without a window: each ends as the user chose, and nothing a program
/// does opens the window.
#[test]
fn gui_the_user_ends_programs_in_the_process_manager() {
    if !can_run(SAMPLE) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    // The rows: the sample; parent A, kid A; parent B, kid B; quiet; hang;
    // refuse; and Warpine's own.
    let steps = format!("3000 dump {{dump0}}
        3500 {KEY}
        4500 dump {{dump1}}
        {}
        5500 key alt+c
        6500 key alt+f\n 6700 key enter\n 6900 key alt+f\n 7100 key f
        8800 key up
        11500 key alt+f\n 11700 key f
        13200 key up\n 13400 key alt+c
        14900 key up\n 15100 key up\n 15300 key alt+f\n 15500 key w
        17000 key up\n 17200 key up\n 17400 key alt+f\n 17600 key f
        19200 key home\n 19400 key alt+c
        21000 dump {{dump2}}
        21200 key esc
        21400 quit",
        (0..7).map(|i| format!("{} key down\n", 4700 + 80 * i)).collect::<String>());
    let (said, log, pictures) = scripted(home.path(), &sample_path(SAMPLE), &[], &steps, 3);
    let left = programs(home.path());
    end_session(home.path());
    assert!(!shows_the_window(&pictures[0]), "a program opened it");
    assert!(shows_the_window(&pictures[1]) && shows_the_window(&pictures[2]));
    let lines: Vec<&str> = said.lines().map(|l| l.trim_start_matches("pm_processes_test: ")).collect();
    let at = |line: &str| lines.iter().position(|l| l.starts_with(line)).unwrap_or_else(|| panic!("no {line:?}:\n{said}\n{log}"));
    // It was asked once, and ended only by force: not by Cancel either.
    assert_eq!(lines.iter().filter(|l| **l == "refuse: asked to close, and does not").count(), 1, "{said}");
    let order = ["refuse: asked", "refuse has ended", "hang has ended", "quiet: ended in order, as asked", "quiet has ended", "parent B has ended",
                 "parent A has ended", "all have ended"].map(at);
    assert!(order.is_sorted(), "{said}");
    assert!(!said.contains("FAIL"), "{said}");
    let kid = |name: &str| home.path().join("warpine/drive_c").join(name).exists();
    assert!(kid("KID_A.TXT"), "it went on without its starter, and was asked to end:\n{said}");
    assert!(!kid("KID_B.TXT"), "it went with its starter, by force");
    assert!(log.contains("PM_PROCESSES_TEST.EXE") && log.contains("does not answer"), "the one that hangs is shown so:\n{log}");
    assert_eq!(left, [], "programs left");
}

/// A package's program and the one it started end together, whichever the
/// user chose; and the package opens nothing.
#[test]
fn gui_the_process_manager_ends_a_package_whole() {
    if !can_run(SAMPLE) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let pkg = home.path().join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("FAMILY.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.family\"\nname = \"Family\"\nversion = \"1\"\nprogram = \"FAMILY.EXE\"\n").unwrap();
    let wap = home.path().join("FAMILY.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    // A picture waits its full time for the process outside the package's
    // namespaces, which shows nothing and answers nothing.
    let steps = format!("4000 dump {{dump0}}\n 9500 {KEY}\n 11000 key down\n 11200 key alt+f\n 11500 dump {{dump1}}\n 17000 key f\n 18500 key esc\n 18700 quit");
    let (said, log, pictures) = scripted(home.path(), wap.to_str().unwrap(), &["family"], &steps, 2);
    let left = programs(home.path());
    end_session(home.path());
    assert!(!shows_the_window(&pictures[0]), "a package opened it");
    // The question is over it, which looks inactive then.
    assert!(!shows_the_window(&pictures[1]), "{log}");
    assert_eq!(said, "", "both ended by force, and were not asked");
    assert_eq!(left, [], "programs left:\n{log}");
}

/// Opened by the system menu: the list, and the question before a program
/// ends. What differs from run to run is blanked.
#[test]
fn gui_process_manager_matches_golden() {
    const MENU: &str = "samples/pm_sysmenu_test/pm_sysmenu_test.exe";
    if !can_run(MENU) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let steps = "1500 click 43 42\n 1900 key up\n 2100 key enter\n 3500 key alt+f\n 4000 dump {dump0}\n 4200 key esc\n 4400 key esc\n 4800 dump {dump1}\n 5000 quit";
    let (_, log, mut pictures) = scripted(home.path(), &sample_path(MENU), &[], steps, 2);
    end_session(home.path());
    assert!(!shows_the_window(&pictures[1]), "closed by Esc:\n{log}");
    let (w, h, mut rgb) = pictures.remove(0);
    // The program's ID, memory and processor time, and Warpine's own
    // processes, around the question (at 382..640, from 329).
    for (columns, rows) in [(380..420, 258..277), (520..650, 258..277), (161..382, 277..420), (640..863, 277..420), (382..640, 277..329)] {
        for y in rows { for x in columns.clone() { rgb[(y * w + x) * 3..][..3].fill(0xFF); } }
    }
    assert_matches_golden("process_manager", w, h, &rgb, true);
}
