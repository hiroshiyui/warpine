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
    scripted_env(home, program, args, steps, dumps, &[])
}

fn scripted_env(home: &Path, program: &str, args: &[&str], steps: &str, dumps: usize, env: &[(&str, &str)]) -> (String, String, Vec<Picture>) {
    let file = |name: String| home.join(name);
    let mut text = steps.to_string();
    for i in 0..dumps { text = text.replace(&format!("{{dump{i}}}"), file(format!("{i}.ppm")).to_str().unwrap()); }
    std::fs::write(file("script".into()), text).unwrap();
    let said = file("said".into());
    let mut child = Command::new(warpine()).arg(program).args(args)
        .env_remove("WARPINE_DESKTOP").env_remove("WARPINE_COMPOSITOR").env_remove("WARPINE_HEADLESS").env_remove("WARPINE_SESSION").env_remove("WARPINE_PIPE_DIR")
        .env_remove("WARPINE_DESKTOP_W").env_remove("WARPINE_DESKTOP_H")
        .env("XDG_DATA_HOME", home).env("XDG_STATE_HOME", home).env("XDG_RUNTIME_DIR", home).envs(PINNED_ENV.iter().copied())
        .env_remove("LANGUAGE").envs(env.iter().copied())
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
    // A picture may take 3 s, as the server waits for the one that hangs;
    // the steps behind it wait too.
    let steps = format!("3000 dump {{dump0}}
        6500 {KEY}
        7500 dump {{dump1}}
        {}
        11500 key alt+c
        12500 key alt+f\n 12700 key enter\n 12900 key alt+f\n 13100 key f
        14800 key up
        17500 key alt+f\n 17700 key f
        19200 key up\n 19400 key alt+c
        20900 key up\n 21100 key up\n 21300 key alt+f\n 21500 key w
        23000 key up\n 23200 key up\n 23400 key alt+f\n 23600 key f
        25200 key home\n 25400 key alt+c
        27000 dump {{dump2}}
        30200 key esc
        30400 quit",
        (0..7).map(|i| format!("{} key down\n", 10700 + 80 * i)).collect::<String>());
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

/// The sample as FAMILY.WAP in `folder`.
fn family_package(home: &Path, folder: &Path) -> std::path::PathBuf {
    let pkg = home.join("pkg");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::copy(sample_path(SAMPLE), pkg.join("FAMILY.EXE")).unwrap();
    std::fs::write(pkg.join("WAP.TOML"), "[package]\nid = \"org.warpine.tests.family\"\nname = \"Family\"\nversion = \"1\"\nprogram = \"FAMILY.EXE\"\n").unwrap();
    let wap = folder.join("FAMILY.WAP");
    let packed = Command::new(env!("CARGO_BIN_EXE_wap")).arg("build").arg(&pkg).arg("-o").arg(&wap).output().expect("wap build");
    assert!(packed.status.success(), "wap build: {}", String::from_utf8_lossy(&packed.stderr));
    wap
}

/// A package that a program started is listed once, below that program:
/// *Close* there asks its window, and does not end the process that waits
/// for it in the program's place.
#[test]
fn gui_a_package_a_program_started_is_asked_to_close() {
    if !can_run(SAMPLE) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let drive_c = home.path().join("warpine/drive_c");
    std::fs::create_dir_all(&drive_c).unwrap();
    family_package(home.path(), &drive_c);
    // The second row is the package's first program, the third its child;
    // then the starter is alone.
    let steps = format!("6000 {KEY}\n 8000 key down\n 8200 key alt+c\n 9500 key alt+f\n 9800 key f\n 12000 key home\n 12200 key alt+c\n 14500 key esc\n 14700 quit");
    let (said, log, _) = scripted(home.path(), &sample_path(SAMPLE), &["starter"], &steps, 0);
    let left = programs(home.path());
    end_session(home.path());
    let at = |line: &str| said.find(line).unwrap_or_else(|| panic!("no {line:?} in:\n{said}\n{log}"));
    assert!(at("family: asked to close, and does not") < at("starter: ended in order, as asked"), "{said}");
    assert!(!said.contains("quiet:"), "the package ended whole, by force:\n{said}");
    assert_eq!(left, [], "programs left:\n{log}");
}

/// The process keeper ended while the window was closed: the window asks
/// for another when it opens.
#[test]
fn gui_the_process_list_outlives_its_keeper() {
    const MENU: &str = "samples/pm_sysmenu_test/pm_sysmenu_test.exe";
    if !can_run(MENU) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let marker = home.path().display().to_string();
    let ended = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            let keeper = std::fs::read_dir("/proc").expect("/proc").flatten().find_map(|e| {
                let pid: i32 = e.file_name().to_str()?.parse().ok()?;
                let line = String::from_utf8_lossy(&std::fs::read(e.path().join("cmdline")).ok()?).into_owned();
                (line.contains("--process-keeper") && line.contains(&marker)).then_some(pid)
            });
            if let Some(pid) = keeper {
                // SAFETY: kill(2) on the keeper of this test's session.
                return unsafe { libc::kill(pid, libc::SIGKILL) } == 0;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    });
    let steps = format!("3500 {KEY}\n 6000 dump {{dump0}}\n 6200 key esc\n 6400 quit");
    let (_, log, pictures) = scripted(home.path(), &sample_path(MENU), &[], &steps, 1);
    end_session(home.path());
    assert!(ended.join().unwrap(), "no keeper to end");
    // The first row, selected, has its grey over the list's white.
    assert!(shows_the_window(&pictures[0]) && gui_pixel(&pictures[0], 370, 268) != gui_pixel(&pictures[0], 370, 480), "no list:\n{log}");
}

/// A package's program and the one it started end together, whichever the
/// user chose; and the package opens nothing.
#[test]
fn gui_the_process_manager_ends_a_package_whole() {
    if !can_run(SAMPLE) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let wap = family_package(home.path(), home.path());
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

/// Its texts are in the session's languages (ADR-0237), and follow them
/// while it is open.
#[test]
fn gui_the_process_manager_speaks_the_sessions_language() {
    const SAYS: &str = "samples/pm_xcountry_test/pm_xcountry_test.exe";
    if !can_run(SAYS) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(home.path().join("warpine/drive_c")).unwrap();
    std::fs::write(home.path().join("warpine/drive_c/CONFIG.SYS"), "SET LANG=en_US\r\nCODEPAGE=437\r\n").unwrap();
    // The program says it 4 s after it began.
    let steps = format!("1500 {KEY}\n 3000 dump {{dump0}}\n 3300 dump {{dump1}}\n 8000 dump {{dump2}}\n 8200 quit");
    let (said, log, pictures) = scripted_env(home.path(), &sample_path(SAYS), &["say", "LANG=ja_JP"], &steps, 3, NO_PINNED_LOCALE);
    end_session(home.path());
    assert!(said.contains("pm_xcountry_test: said") && shows_the_window(&pictures[2]), "{said}\n{log}");
    // The title, left of where the bar is looked at.
    let title = |p: &Picture| (212..228).flat_map(|y| (150..400).map(move |x| (x, y))).map(|(x, y)| gui_pixel(p, x, y)).collect::<Vec<_>>();
    assert_eq!(title(&pictures[0]), title(&pictures[1]));
    assert_ne!(title(&pictures[1]), title(&pictures[2]), "the title is still English");
}

#[test]
fn gui_process_manager_matches_golden() { process_manager_golden("en_US", "process_manager", [380..420, 520..650], 382..640); }

#[test]
fn gui_process_manager_in_japanese_matches_golden() { process_manager_golden("ja_JP", "process_manager_ja", [405..440, 518..630], 366..656); }

/// Opened by the system menu: the list, and the question before a program
/// ends. What differs from run to run is blanked: the program's `numbers`,
/// and Warpine's own processes around the `question` (from 329 down).
fn process_manager_golden(language: &str, golden: &str, numbers: [std::ops::Range<usize>; 2], question: std::ops::Range<usize>) {
    const MENU: &str = "samples/pm_sysmenu_test/pm_sysmenu_test.exe";
    if !can_run(MENU) { return; }
    let home = tempfile::tempdir().expect("tempdir");
    let steps = "1500 click 43 42\n 1900 key up\n 2100 key enter\n 3500 key alt+f\n 4000 dump {dump0}\n 4200 key esc\n 4400 key esc\n 4800 dump {dump1}\n 5000 quit";
    let (_, log, mut pictures) = scripted_env(home.path(), &sample_path(MENU), &[], steps, 2, &[("WARPINE_LANGUAGE", language)]);
    end_session(home.path());
    assert!(!shows_the_window(&pictures[1]), "closed by Esc:\n{log}");
    let (w, h, mut rgb) = pictures.remove(0);
    let [id, use_of] = numbers;
    for (columns, rows) in [(id, 258..277), (use_of, 258..277), (161..question.start, 277..420), (question.end..863, 277..420), (question, 277..329)] {
        for y in rows { for x in columns.clone() { rgb[(y * w + x) * 3..][..3].fill(0xFF); } }
    }
    assert_matches_golden(golden, w, h, &rgb, true);
}
