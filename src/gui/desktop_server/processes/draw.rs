// SPDX-License-Identifier: GPL-3.0-or-later

//! How the process manager looks (ADR-0231): a dialog frame like any PM
//! program's, in the session's colours and at its scale. The controls are
//! drawn here after the built-in ones, which draw into a program's windows
//! only. The arrangement is Warpine's choice (unverified).

use super::{Focus, Held, Question, Shown, State, Window};
use crate::gui::canvas::Canvas;
use crate::gui::damage::Rect;
use crate::gui::desktop_server::overlays::Picture;
use crate::gui::font::{self, FontSpec};
use crate::gui::popup_menu::{selection_parts, MenuColors};
use crate::gui::sdl_renderer::draw_window_frame;
use crate::gui::vio_view::ScrollBar;
use crate::loader::vio_frame::VIO_SCROLLBAR_W;
use crate::desktop::proto::SHADOW_WHOLE;
use crate::keeper::proto::Kind;
use crate::loader::constants::{title_bar_height_for, CHROME_BORDER_W, CHROME_BTN_MARGIN, CHROME_BTN_W, SYSCLR_BUTTONDARK,
                               SYSCLR_BUTTONDEFAULT, SYSCLR_BUTTONLIGHT, SYSCLR_BUTTONMIDDLE, SYSCLR_DIALOGBACKGROUND, SYSCLR_ENTRYFIELD,
                               SYSCLR_MENUDISABLEDTEXT, SYSCLR_WINDOWTEXT};
use crate::loader::pm_dialog::mnemonic_label;
use crate::loader::pm_syscolor::SysColorTable;
use crate::texts::{self, Text};

/// The rows it shows where the desktop has room for them, and at least.
const ROWS: i32 = 14;
const FEWEST_ROWS: i32 = 3;
/// The space around the list and the buttons, within a cell of the list and
/// beside a button's text, and how much a row's program is moved to the
/// right below the one that started it, to a limit.
const MARGIN: i32 = 10;
const CELL_MARGIN: i32 = 6;
const BUTTON_MARGIN: i32 = 14;
const INDENT: i32 = 14;
const MAX_INDENTS: usize = 6;
/// A push button's focus outline is this far inside it.
const FOCUS_INSET: i32 = 4;

/// The columns: heading, the widest a cell is expected to be (of the state,
/// one of [`STATES`]), and whether its cells are numbers, which are flush
/// right.
const COLUMNS: [(Text, &str, bool); 7] = [
    (texts::PROCESSES_PROGRAM, "PM_PROCESSES_TEST.EXE + some", false), (texts::PROCESSES_ID, "00000", true), (texts::PROCESSES_STATE, "", false),
    (texts::PROCESSES_MEMORY, "0000.0 MB", true), (texts::PROCESSES_CPU, "0000 %", true), (texts::PROCESSES_THREADS, "000", true),
    (texts::PROCESSES_PACKAGE, "org.warpine.bopomofo", false),
];
const STATE_COLUMN: usize = 2;
const STATES: [Text; 3] = [texts::PROCESSES_RUNNING, texts::PROCESSES_NOT_ANSWERING, texts::PROCESSES_ENDING];

/// Where everything is, from the window's own top left corner.
pub struct Layout {
    pub size: (i32, i32),
    /// The list's border, with its headings above it.
    list: Rect,
    columns: [(i32, i32); COLUMNS.len()],
    row_h: i32,
    /// The rows that show at once.
    pub visible: usize,
    /// *Close* and *Force close*.
    pub buttons: [Rect; 2],
}

pub fn title_h() -> i32 { title_bar_height_for(FontSpec::system_bold().px) }

/// The close button of a window at `area`: down to its lower edge, as a
/// frame's is.
pub fn close_box(area: Rect) -> Rect { Rect::at(area.x1 - CHROME_BTN_MARGIN - CHROME_BTN_W, area.y0, CHROME_BTN_W, title_h()) }

const LABELS: [Text; 2] = [texts::CLOSE, texts::PROCESSES_FORCE_CLOSE];

fn text_h() -> i32 { font::metrics(FontSpec::system()).line_height }
fn button_h() -> i32 { text_h() + 10 }
fn button_w(label: Text) -> i32 { font::text_width(&mnemonic_label(label.shown()).0, FontSpec::system()) + 2 * BUTTON_MARGIN }

/// The letter that presses a button.
pub fn mnemonic(label: &str) -> Option<char> {
    let (shown, at) = mnemonic_label(label);
    shown.chars().nth(at?).map(|c| c.to_ascii_lowercase())
}

impl Layout {
    pub fn new(screen: (i32, i32)) -> Layout {
        let face = FontSpec::system();
        let row_h = text_h() + 2;
        let edge = CHROME_BORDER_W + MARGIN;
        let mut x = 1;
        let state = STATES.map(|s| font::text_width(s.shown(), face)).into_iter().max().unwrap_or(0);
        let mut i = 0;
        let mut columns = COLUMNS.map(|(heading, widest, _)| {
            let widest = if i == STATE_COLUMN { state } else { font::text_width(widest, face) };
            i += 1;
            let w = font::text_width(heading.shown(), face).max(widest) + 2 * CELL_MARGIN;
            x += w;
            (x - w, w)
        });
        // On a narrow desktop the last columns are cut.
        let cx = (x + 1 + VIO_SCROLLBAR_W + 2 * edge).min(screen.0);
        let list_w = cx - 2 * edge;
        for (at, w) in &mut columns { *w = (*w).min(list_w - 1 - VIO_SCROLLBAR_W - *at).max(0); }
        let around = title_h() + MARGIN + row_h + 2 + MARGIN + button_h() + edge;
        let rows = ((screen.1 - around) / row_h).clamp(FEWEST_ROWS, ROWS);
        let list = Rect::at(edge, title_h() + MARGIN + row_h, list_w, rows * row_h + 2);
        let mut at = edge;
        let buttons = LABELS.map(|label| {
            let r = Rect::at(at, list.y1 + MARGIN, button_w(label), button_h());
            at = r.x1 + MARGIN;
            r
        });
        Layout { size: (cx, list.y1 + MARGIN + button_h() + edge), list, columns, row_h, visible: rows as usize, buttons }
    }

    /// Row `k` of those that show.
    pub fn row(&self, k: usize) -> Rect {
        Rect::at(self.list.x0 + 1, self.list.y0 + 1 + k as i32 * self.row_h, self.list.width() - 2 - VIO_SCROLLBAR_W, self.row_h)
    }

    /// The scroll bar for `rows` rows with `top` the first that shows, if
    /// there are more than do.
    pub fn scroll_bar(&self, rows: usize, top: usize) -> Option<ScrollBar> {
        (rows > self.visible).then(|| ScrollBar {
            x: self.list.x1 - 1 - VIO_SCROLLBAR_W, y: self.list.y0 + 1, w: VIO_SCROLLBAR_W, h: self.list.height() - 2, vertical: true,
            total: rows as i32, visible: self.visible as i32, pos: top as i32,
        })
    }
}

/// The question's size, and its buttons when it lies at `area`.
pub fn question_size(q: &Question, screen: (i32, i32)) -> (i32, i32) {
    let text = q.text.iter().map(|t| font::text_width(&t.shown(), FontSpec::system())).max().unwrap_or(0);
    let buttons = q.buttons.iter().map(|&(label, _)| button_w(label) + MARGIN).sum::<i32>() - MARGIN;
    let edge = 2 * (CHROME_BORDER_W + MARGIN);
    ((text.max(buttons) + edge).min(screen.0), title_h() + 3 * MARGIN + q.text.len() as i32 * text_h() + button_h() + CHROME_BORDER_W)
}

pub fn question_buttons(q: &Question, area: Rect) -> Vec<Rect> {
    let mut x = area.x0 + CHROME_BORDER_W + MARGIN;
    let y = area.y1 - CHROME_BORDER_W - MARGIN - button_h();
    q.buttons.iter().map(|&(label, _)| {
        let r = Rect::at(x, y, button_w(label), button_h());
        x = r.x1 + MARGIN;
        r
    }).collect()
}

/// The texts of a row, a column each.
fn cells(shown: &Shown) -> [String; COLUMNS.len()] {
    let row = &shown.row;
    let program = row.kind == Kind::Program;
    let number = |n: u32| if program { n.to_string() } else { String::new() };
    let state = match shown.state { State::Running => STATES[0], State::NotAnswering => STATES[1], State::Ending => STATES[2] };
    let name = Text::named(&row.name, &texts::SERVICES).filter(|_| !program).map_or(row.name.as_str(), |t| t.shown());
    [name.into(), number(row.os2pid), state.shown().into(), format!("{:.1} MB", row.memory as f64 / 1024.0), format!("{} %", row.cpu.saturating_add(5) / 10),
     number(row.threads), row.package.clone()]
}

/// The system colours the controls are drawn in.
struct Colors { face: u32, text: u32, field: u32, disabled: u32, dark: u32, light: u32, middle: u32, default: u32, menu: MenuColors }

impl Colors {
    fn of(table: &SysColorTable) -> Colors {
        let get = |clr| table.get(clr).unwrap_or(0);
        Colors {
            face: get(SYSCLR_DIALOGBACKGROUND), text: get(SYSCLR_WINDOWTEXT), field: get(SYSCLR_ENTRYFIELD), disabled: get(SYSCLR_MENUDISABLEDTEXT),
            dark: get(SYSCLR_BUTTONDARK), light: get(SYSCLR_BUTTONLIGHT), middle: get(SYSCLR_BUTTONMIDDLE), default: get(SYSCLR_BUTTONDEFAULT),
            menu: MenuColors::of(table),
        }
    }
}

fn outline(cv: &mut Canvas, r: Rect, top_left: u32, bottom_right: u32) {
    cv.fill_rect(r.x0, r.y1 - 1, r.x1, r.y1, bottom_right);
    cv.fill_rect(r.x1 - 1, r.y0, r.x1, r.y1, bottom_right);
    cv.fill_rect(r.x0, r.y0, r.x1, r.y0 + 1, top_left);
    cv.fill_rect(r.x0, r.y0, r.x0 + 1, r.y1, top_left);
}

/// `r` with an edge of `n` less.
fn within(r: Rect, n: i32) -> Rect { Rect::new(r.x0 + n, r.y0 + n, r.x1 - n, r.y1 - n) }

#[derive(Clone, Copy)]
struct Look { enabled: bool, focused: bool, pressed: bool }

/// A push button as `warp3_push_button` draws one; that with the focus is
/// the default one.
fn push_button(cv: &mut Canvas, c: &Colors, r: Rect, label: &str, look: Look) {
    let face = FontSpec::system();
    cv.fill(r, r, c.middle);
    let mut ring = r;
    if look.focused { outline(cv, ring, c.default, c.default); ring = within(ring, 1); }
    outline(cv, ring, c.dark, c.dark);
    if look.pressed { outline(cv, within(ring, 1), c.dark, c.middle); } else { outline(cv, within(ring, 1), c.light, c.dark); }
    for (x, y) in [(r.x0, r.y0), (r.x1 - 1, r.y0), (r.x0, r.y1 - 1), (r.x1 - 1, r.y1 - 1)] { cv.pel(x, y, c.face); }
    let (shown, mark) = mnemonic_label(label);
    let shift = i32::from(look.pressed);
    let (x, y) = (r.x0 + (r.width() - font::text_width(&shown, face)) / 2 + shift, r.y0 + (r.height() - text_h()) / 2 + shift);
    let color = if look.enabled { c.text } else { c.disabled };
    cv.text(x, y, &shown, color, face);
    if let Some(at) = mark {
        let before: String = shown.chars().take(at).collect();
        let through: String = shown.chars().take(at + 1).collect();
        let under = y + font::metrics(face).ascent + 1;
        cv.fill_rect(x + font::text_width(&before, face), under, x + font::text_width(&through, face), under + 1, color);
    }
    if look.focused { outline(cv, within(r, FOCUS_INSET), c.text, c.text); }
}

/// `text` in the cell at `(x, w)` of `r`.
fn cell(cv: &mut Canvas, r: Rect, (x, w): (i32, i32), text: &str, right: bool, color: u32) {
    let face = FontSpec::system();
    let text = font::fit_text(text, (w - 2 * CELL_MARGIN).max(0), face);
    let x = if right { x + w - CELL_MARGIN - font::text_width(text, face) } else { x + CELL_MARGIN };
    cv.text(r.x0 + x, r.y0 + (r.height() - text_h()) / 2, text, color, face);
}

impl Window {
    fn draw(&self, cv: &mut Canvas, table: &SysColorTable) {
        let (c, l) = (Colors::of(table), self.layout());
        let all = Rect::at(0, 0, l.size.0, l.size.1);
        cv.fill(all, all, c.face);
        let headings = Rect::at(l.list.x0, l.list.y0 - l.row_h, l.list.width(), l.row_h);
        for ((heading, _, right), at) in COLUMNS.iter().zip(l.columns) { cell(cv, headings, at, heading.shown(), *right, c.text); }
        outline(cv, l.list, c.dark, c.light);
        let field = within(l.list, 1);
        cv.fill(field, field, c.field);
        for (k, shown) in self.rows.iter().skip(self.top).take(l.visible).enumerate() {
            let r = l.row(k);
            let service = shown.row.kind == Kind::Service;
            let mut color = if service { c.disabled } else { c.text };
            if Some(shown.row.who) == self.selected {
                for (part, color) in selection_parts(r, &c.menu) { cv.fill(part, r, color); }
                if !service { color = c.menu.hilite_text; }
                if self.active && self.question.is_none() && self.focus == Focus::List { outline(cv, r, c.text, c.text); }
            }
            for (i, (text, (x, w))) in cells(shown).iter().zip(l.columns).enumerate() {
                let indent = if i == 0 { INDENT * shown.depth.min(MAX_INDENTS) as i32 } else { 0 };
                cell(cv, r, (x + indent, w - indent), text, COLUMNS[i].2, color);
            }
        }
        if let Some(note) = self.note {
            cell(cv, l.row(0), (0, field.width()), note.shown(), false, c.text);
        }
        if let Some(bar) = self.bar() { bar.draw(cv); }
        for (k, (r, label)) in l.buttons.iter().zip(LABELS).enumerate() {
            let focused = self.active && self.question.is_none() && self.focus == [Focus::Close, Focus::ForceClose][k];
            push_button(cv, &c, *r, label.shown(), Look { enabled: self.can_end(), focused, pressed: self.question.is_none() && self.held == Held::Button(k, true) });
        }
        draw_window_frame(cv, l.size, texts::PROCESSES_TITLE.shown(), self.active && self.question.is_none(), table);
    }

    fn draw_question(&self, q: &Question, area: Rect, cv: &mut Canvas, table: &SysColorTable) {
        let c = Colors::of(table);
        let all = Rect::at(0, 0, area.width(), area.height());
        cv.fill(all, all, c.face);
        for (i, line) in q.text.iter().enumerate() {
            let y = title_h() + MARGIN + i as i32 * text_h();
            cv.text(CHROME_BORDER_W + MARGIN, y, font::fit_text(&line.shown(), all.width() - 2 * (CHROME_BORDER_W + MARGIN), FontSpec::system()), c.text, FontSpec::system());
        }
        for (k, (r, (label, _))) in question_buttons(q, all).into_iter().zip(&q.buttons).enumerate() {
            push_button(cv, &c, r, label.shown(), Look { enabled: true, focused: self.active && k == q.focus, pressed: self.held == Held::Button(k, true) });
        }
        draw_window_frame(cv, (all.x1, all.y1), texts::PROCESSES_TITLE.shown(), self.active, table);
    }

    /// The window as it is now, and its question over it, numbered from `id`.
    pub fn pictures(&self, id: u32, table: &SysColorTable) -> Vec<Picture> {
        let window = Picture::new(id, self.area(), SHADOW_WHOLE, |cv| self.draw(cv, table));
        let question = self.question.as_ref().zip(self.question_area())
            .and_then(|(q, area)| Picture::new(id + 1, area, SHADOW_WHOLE, |cv| self.draw_question(q, area, cv, table)));
        window.into_iter().chain(question).collect()
    }
}
