// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

const SCREEN: (i32, i32) = (1024, 768);

fn who(pid: u32) -> Identity { Identity { pid, start: u64::from(pid) } }

fn row(pid: u32, parent: u32, name: &str, package: &str) -> Row {
    Row { who: who(pid), parent, kind: Kind::Program, os2pid: pid, threads: 1, memory: 2048, cpu: 0, name: name.into(), package: package.into(), run: 0 }
}

fn of_run(row: Row, run: u64) -> Row { Row { run, ..row } }

fn service(pid: u32, parent: u32) -> Row { Row { kind: Kind::Service, os2pid: 0, ..row(pid, parent, "Desktop server", "") } }

/// A shell with an editor, which started a child, a package of two
/// processes with a program of another kind below, and a service.
fn rows() -> Vec<Row> {
    vec![service(90, 10), row(13, 12, "CHILD.EXE", ""), row(10, 1, "WPSHELL.EXE", ""), of_run(row(21, 20, "PART.EXE", "org.a"), 1), row(12, 10, "EDIT.EXE", ""),
         of_run(row(20, 10, "MAIN.EXE", "org.a"), 1), of_run(row(22, 21, "OTHER.EXE", "org.b"), 2), of_run(row(30, 10, "MAIN.EXE", "org.a"), 3)]
}

fn open() -> Manager {
    let mut m = Manager::default();
    assert!(m.show(SCREEN));
    m.window_mut().unwrap().set_rows(rows(), None, |_| State::Running);
    m
}

fn key(m: &mut Manager, scancode: Scancode, mods: Mod) -> Outcome { key_of(m, scancode, 0, mods) }

fn key_of(m: &mut Manager, scancode: Scancode, keycode: u32, mods: Mod) -> Outcome {
    let event = |down| Input::Key { down, scancode: scancode as i32, keycode, mods: mods.bits(), repeat: false };
    let outcome = m.input(&event(true));
    let up = m.input(&event(false));
    assert_eq!(outcome == Outcome::Passed, up == Outcome::Passed, "what goes down here comes up here");
    outcome
}

fn letter(m: &mut Manager, c: char, mods: Mod) -> Outcome { key_of(m, Scancode::A, c as u32, mods) }

fn button(down: bool, x: i32, y: i32) -> Input { Input::Button { down, button: BUTTON_1, clicks: 1, x, y, touch: false } }

fn click(m: &mut Manager, (x, y): (i32, i32)) -> Outcome {
    let outcome = m.input(&button(true, x, y));
    let up = m.input(&button(false, x, y));
    if outcome == Outcome::Passed { outcome } else { up }
}

fn middle(r: Rect) -> (i32, i32) { ((r.x0 + r.x1) / 2, (r.y0 + r.y1) / 2) }

fn select(m: &mut Manager, pid: u32) {
    let w = m.window_mut().unwrap();
    let i = w.rows.iter().position(|r| r.row.who == who(pid)).unwrap();
    w.select(i);
}

fn selected(m: &Manager) -> u32 { m.window().unwrap().selected.unwrap().pid }

#[test]
fn a_program_is_below_the_one_that_started_it() {
    let m = open();
    let shown: Vec<(u32, usize)> = m.window().unwrap().rows.iter().map(|r| (r.row.who.pid, r.depth)).collect();
    assert_eq!(shown, [(10, 0), (12, 1), (13, 2), (20, 1), (21, 2), (22, 3), (30, 1), (90, 0)]);
    // What a process of Warpine's own started is below none.
    let shown: Vec<_> = arranged(vec![row(1, 0, "FIRST.EXE", ""), service(2, 1), row(3, 2, "X.WAP", "org.x")]).iter().map(|(r, depth)| (r.who.pid, *depth)).collect();
    assert_eq!(shown, [(1, 0), (3, 0), (2, 0)]);
}

#[test]
fn programs_that_started_each_other_are_not_lost() {
    // Process IDs are used again: a starter's may be that of a later child.
    let listed = arranged(vec![row(1, 2, "A.EXE", ""), row(2, 1, "B.EXE", ""), row(3, 3, "C.EXE", "")]);
    assert_eq!(listed.len(), 3);
}

#[test]
fn close_asks_and_force_close_asks_first() {
    let mut m = open();
    select(&mut m, 12);
    assert_eq!(letter(&mut m, 'c', Mod::LALTMOD), Outcome::Ask(who(12)));
    assert_eq!(letter(&mut m, 'f', Mod::LALTMOD), Outcome::Taken);
    // It begins on Cancel, so a key that comes too fast ends nothing.
    assert_eq!(key(&mut m, Scancode::Return, Mod::empty()), Outcome::Taken);
    assert!(m.window().unwrap().question.is_none());
    letter(&mut m, 'f', Mod::LALTMOD);
    assert_eq!(letter(&mut m, 'f', Mod::empty()), Outcome::End(vec![who(12)]), "the child stays");
    letter(&mut m, 'f', Mod::LALTMOD);
    assert_eq!(letter(&mut m, 'w', Mod::empty()), Outcome::End(vec![who(12), who(13)]));
    // Without children there is nothing to choose.
    select(&mut m, 13);
    letter(&mut m, 'f', Mod::LALTMOD);
    assert_eq!(m.window().unwrap().question.as_ref().unwrap().buttons.len(), 2);
}

#[test]
fn a_package_ends_whole_and_alone() {
    let mut m = open();
    select(&mut m, 21);
    letter(&mut m, 'f', Mod::LALTMOD);
    assert!(m.window().unwrap().question.as_ref().unwrap().text.iter().any(|t| t.shown().contains("The 2 processes")));
    // Neither the package it started, nor another run of its own.
    assert_eq!(letter(&mut m, 'f', Mod::empty()), Outcome::End(vec![who(20), who(21)]));
}

#[test]
fn the_shell_has_a_question_of_its_own_and_a_service_none() {
    let mut m = open();
    select(&mut m, 10);
    assert_eq!(letter(&mut m, 'c', Mod::LALTMOD), Outcome::Taken);
    assert!(m.window().unwrap().question.as_ref().unwrap().text.iter().any(|t| t.shown().contains("Workplace Shell")));
    assert_eq!(letter(&mut m, 'c', Mod::empty()), Outcome::AskToEnd(who(10)));
    // Whoever has the Task Bar is it, by whatever name.
    m.window_mut().unwrap().set_rows(rows(), Some(who(12)), |_| State::Running);
    select(&mut m, 12);
    assert_eq!(letter(&mut m, 'c', Mod::LALTMOD), Outcome::Taken);
    key(&mut m, Scancode::Escape, Mod::empty());
    select(&mut m, 90);
    for c in ['c', 'f'] { letter(&mut m, c, Mod::LALTMOD); }
    assert!(m.window().unwrap().question.is_none());
}

#[test]
fn with_what_it_started_leaves_warpines_own() {
    let mut m = open();
    select(&mut m, 10);
    letter(&mut m, 'f', Mod::LALTMOD);
    let Outcome::End(all) = letter(&mut m, 'w', Mod::empty()) else { panic!() };
    assert_eq!(all.len(), 7);
    assert!(!all.contains(&who(90)));
    // Nor what those started, for whichever program.
    let mut with = rows();
    with.push(of_run(row(40, 90, "X.WAP", "org.x"), 4));
    m.window_mut().unwrap().set_rows(with, None, |_| State::Running);
    letter(&mut m, 'f', Mod::LALTMOD);
    assert!(m.window().unwrap().question.as_ref().unwrap().text.iter().any(|t| t.shown().contains("started 6 other")));
    let Outcome::End(all) = letter(&mut m, 'w', Mod::empty()) else { panic!() };
    assert!(!all.contains(&who(40)) && all.len() == 7);
}

/// A button never ends the one that took the ended one's place.
#[test]
fn after_the_one_selected_has_ended_the_user_chooses_again() {
    let without = rows().into_iter().filter(|r| ![12, 13].contains(&r.who.pid)).collect::<Vec<_>>();
    let mut m = open();
    let (area, l) = (m.window().unwrap().area(), m.window().unwrap().layout());
    let (x, y) = middle(l.buttons[0].offset(area.x0, area.y0));
    select(&mut m, 12);
    m.input(&button(true, x, y));
    m.window_mut().unwrap().set_rows(without, None, |_| State::Running);
    assert_eq!(m.input(&button(false, x, y)), Outcome::Taken, "let go after it had ended");
    assert_eq!(click(&mut m, (x, y)), Outcome::Taken, "pressed again");
    assert_eq!(letter(&mut m, 'c', Mod::LALTMOD), Outcome::Taken);
    // The keys go on from its place.
    let then = m.window().unwrap().rows[1].row.who;
    key(&mut m, Scancode::Down, Mod::empty());
    assert_eq!(m.window().unwrap().selected, Some(then));
    assert_eq!(letter(&mut m, 'c', Mod::LALTMOD), Outcome::Ask(then));
}

#[test]
fn a_key_held_down_chooses_once_and_stays_where_it_was_pressed() {
    let mut m = open();
    let event = |s: Scancode, down, repeat| Input::Key { down, scancode: s as i32, keycode: 0, mods: 0, repeat };
    key(&mut m, Scancode::Down, Mod::empty());
    key(&mut m, Scancode::Tab, Mod::empty());
    assert_eq!(m.input(&event(Scancode::Return, true, false)), Outcome::Ask(who(12)));
    assert_eq!(m.input(&event(Scancode::Return, true, true)), Outcome::Taken);
    m.input(&event(Scancode::Return, false, false));
    // The arrows go on.
    m.input(&event(Scancode::Down, true, false));
    m.input(&event(Scancode::Down, true, true));
    assert_eq!(selected(&m), 20);
    m.input(&event(Scancode::Down, false, false));
    // Pressed in a program: that has the rest of it.
    assert_eq!(m.input(&event(Scancode::Return, true, true)), Outcome::Passed);
    assert_eq!(m.input(&event(Scancode::Return, false, false)), Outcome::Passed);
    // A letter held here types nothing where the user clicks meanwhile.
    let text = || Input::Text("m".into());
    m.input(&event(Scancode::M, true, false));
    m.input(&button(true, 1000, 760));
    m.input(&button(false, 1000, 760));
    assert_eq!((m.input(&event(Scancode::M, true, true)), m.input(&text())), (Outcome::Taken, Outcome::Taken));
    m.input(&event(Scancode::M, false, false));
    assert_eq!((m.input(&event(Scancode::M, true, false)), m.input(&text())), (Outcome::Passed, Outcome::Passed));
    m.input(&event(Scancode::M, false, false));
    m.show(SCREEN);
    // Esc closes the window, and nothing below it.
    m.input(&event(Scancode::Escape, true, false));
    assert!(m.window().is_none());
    assert_eq!(m.input(&event(Scancode::Escape, true, true)), Outcome::Taken);
    assert_eq!(m.input(&event(Scancode::Escape, false, false)), Outcome::Taken);
}

/// A program that says the user chose it while another window is typed into
/// must not turn that typing into an answer.
/// The session's language may change while the question is open: its
/// sentences are said as they are drawn, as its buttons are.
#[test]
fn an_open_question_is_told_in_the_language_of_now() {
    let mut m = open();
    select(&mut m, 10);
    letter(&mut m, 'f', Mod::LALTMOD);
    let q = m.window().unwrap().question.clone().unwrap();
    assert!(q.text.len() > 2);
    for locale in ["ja", "zh_TW"] {
        let list = [crate::settings::locale_names::LocaleName::parse(locale).unwrap()];
        for line in &q.text {
            let told = line.told(|t| t.shown_in(&list));
            assert!(!told.is_ascii() && !told.contains('{') && told != line.shown(), "{locale}: {told}");
        }
        assert!(q.text[0].told(|t| t.shown_in(&list)).contains("WPSHELL.EXE"), "{locale}: what is filled in");
    }
}

#[test]
fn a_question_left_open_is_gone_when_the_keys_come_back() {
    let mut m = open();
    letter(&mut m, 'f', Mod::LALTMOD);
    m.window_mut().unwrap().focus = Focus::ForceClose;
    m.input(&button(true, 1000, 760));
    m.input(&button(false, 1000, 760));
    assert!(!m.is_active() && m.window().unwrap().question.is_some());
    assert!(!m.show(SCREEN));
    assert!(m.is_active() && m.window().unwrap().question.is_none());
    assert_eq!(key(&mut m, Scancode::Return, Mod::empty()), Outcome::Taken);
    assert!(m.window().unwrap().question.is_none(), "the list has the focus");
}

#[test]
fn the_keyboard_reaches_everything() {
    let mut m = open();
    assert_eq!(selected(&m), 10);
    key(&mut m, Scancode::Down, Mod::empty());
    assert_eq!(selected(&m), 12);
    key(&mut m, Scancode::End, Mod::empty());
    assert_eq!(selected(&m), 90);
    key(&mut m, Scancode::Home, Mod::empty());
    for pid in [20, 30, 20] { letter(&mut m, 'm', Mod::empty()); assert_eq!(selected(&m), pid); }
    select(&mut m, 12);
    key(&mut m, Scancode::Tab, Mod::empty());
    assert_eq!(key(&mut m, Scancode::Space, Mod::empty()), Outcome::Ask(who(12)));
    key(&mut m, Scancode::Right, Mod::empty());
    key(&mut m, Scancode::Return, Mod::empty());
    key(&mut m, Scancode::Tab, Mod::empty());
    assert_eq!(key(&mut m, Scancode::Return, Mod::empty()), Outcome::End(vec![who(12)]), "past Cancel to the first");
    let at = m.window().unwrap().at;
    key(&mut m, Scancode::F7, Mod::LALTMOD);
    key(&mut m, Scancode::Left, Mod::empty());
    key(&mut m, Scancode::Return, Mod::empty());
    assert_eq!(m.window().unwrap().at, (at.0 - MOVE_STEP, at.1));
    assert_eq!(key(&mut m, Scancode::Escape, Mod::empty()), Outcome::Taken);
    assert!(m.window().is_none());
    assert_eq!(key(&mut m, Scancode::Escape, Mod::empty()), Outcome::Passed);
}

#[test]
fn the_pointer_works_it_and_a_press_outside_goes_past() {
    let mut m = open();
    let (area, l) = (m.window().unwrap().area(), m.window().unwrap().layout());
    let on = |r: Rect| middle(r.offset(area.x0, area.y0));
    click(&mut m, on(l.row(1)));
    assert_eq!(selected(&m), 12);
    assert_eq!(click(&mut m, on(l.buttons[0])), Outcome::Ask(who(12)));
    // Let go elsewhere, it is not pressed.
    let (x, y) = on(l.buttons[0]);
    m.input(&button(true, x, y));
    assert_eq!(m.input(&button(false, 0, 0)), Outcome::Taken);
    // A finger the host takes away presses nothing either.
    m.input(&button(true, x, y));
    assert_eq!(m.input(&Input::Button { down: false, button: BUTTON_1, clicks: crate::gui::desktop_events::CANCELLED, x, y, touch: true }), Outcome::Taken);
    click(&mut m, on(l.buttons[1]));
    let asked = m.window().unwrap().question_area().unwrap();
    let buttons = draw::question_buttons(m.window().unwrap().question.as_ref().unwrap(), asked);
    // Meanwhile the window under it does nothing.
    click(&mut m, middle(draw::close_box(area)));
    assert!(m.window().unwrap().question.is_some());
    // Its own close button cancels it.
    click(&mut m, middle(draw::close_box(asked)));
    assert!(m.window().unwrap().question.is_none());
    click(&mut m, on(l.buttons[1]));
    assert_eq!(click(&mut m, middle(buttons[0])), Outcome::End(vec![who(12)]));
    // Dragged by its title, and kept on the desktop.
    m.input(&button(true, area.x0 + 100, area.y0 + 5));
    m.input(&Input::Motion { x: -500, y: 9, dx: 0, dy: 0, buttons: 1, touch: false });
    m.input(&button(false, -500, 9));
    assert_eq!(m.window().unwrap().at, (0, 4));
    // Outside: the program's, the release too, and the keys from then on.
    assert_eq!(m.input(&button(true, 1000, 760)), Outcome::Passed);
    assert_eq!(m.input(&Input::Motion { x: 10, y: 10, dx: 0, dy: 0, buttons: 1, touch: false }), Outcome::Passed, "a program's drag");
    assert_eq!(m.input(&button(false, 10, 10)), Outcome::Passed);
    assert_eq!(key(&mut m, Scancode::Return, Mod::empty()), Outcome::Passed);
    assert!(m.window().is_some() && !m.is_active());
    let box_ = middle(draw::close_box(m.window().unwrap().area()));
    click(&mut m, box_);
    assert!(m.window().is_none());
}

#[test]
fn the_list_changes_under_the_selection() {
    let mut m = open();
    select(&mut m, 13);
    letter(&mut m, 'f', Mod::LALTMOD);
    let w = m.window_mut().unwrap();
    w.set_rows(rows().into_iter().filter(|r| r.who.pid != 13).collect(), None, |_| State::Running);
    assert!(w.question.is_none(), "what it was about has ended");
    assert_eq!(w.selected, None);
    // Another process of the same number is another.
    select(&mut m, 12);
    let again = rows().into_iter().map(|r| if r.who.pid == 12 { Row { who: Identity { pid: 12, start: 999 }, ..r } } else { r }).collect();
    m.window_mut().unwrap().set_rows(again, None, |_| State::Running);
    assert_eq!(m.window().unwrap().selected, None);
    m.window_mut().unwrap().set_rows(Vec::new(), None, |_| State::Running);
    assert_eq!(letter(&mut m, 'f', Mod::LALTMOD), Outcome::Taken);
    assert!(m.window().unwrap().question.is_none());
}

#[test]
fn a_long_list_scrolls_with_the_selection() {
    let mut m = Manager::default();
    m.show((640, 480));
    let w = m.window_mut().unwrap();
    w.set_rows((1..=60).map(|i| row(i, 0, "A.EXE", "")).collect(), None, |_| State::Running);
    assert!(w.area().x1 <= 640 && w.area().y1 <= 480);
    let visible = w.layout().visible;
    key(&mut m, Scancode::End, Mod::empty());
    assert_eq!(m.window().unwrap().top, 60 - visible);
    let (x, y) = middle(m.window().unwrap().area());
    m.input(&Input::Wheel { x, y, steps: 1000, h_steps: 0, touch: false });
    assert_eq!(m.window().unwrap().top, 0);
    let bar = m.window().unwrap().bar().unwrap();
    let area = m.window().unwrap().area();
    click(&mut m, (area.x0 + bar.x + 3, area.y0 + bar.y + bar.h - 3));
    assert_eq!(m.window().unwrap().top, 1);
}

#[test]
fn only_its_own_key_opens_it() {
    let esc = Scancode::Escape as i32;
    assert!(is_key(esc, (Mod::LCTRLMOD | Mod::RSHIFTMOD).bits()));
    for mods in [Mod::LCTRLMOD, Mod::LSHIFTMOD, Mod::LCTRLMOD | Mod::LSHIFTMOD | Mod::LALTMOD] { assert!(!is_key(esc, mods.bits())); }
}
