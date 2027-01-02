// SPDX-License-Identifier: GPL-3.0-or-later
//! What a help window asks the program about the page it shows
//! (ADR-0254), one message after the other, each sent and waited for:
//!
//! - `HM_NOTIFY` to the application's window: the help window or a page
//!   was opened, a push button was pressed, help was asked for. TRUE keeps
//!   Warpine from doing its part (the page's push buttons, the button's
//!   action).
//! - `HM_CONTROL` to the viewer, for each push button of the page's
//!   control area: its own handling adds the button, a program that
//!   subclasses the viewer can keep it out.
//! - `HM_QUERY_DDF_DATA` for each place of a text the program makes
//!   (`:ddf.`): to the communication object (`HM_SET_OBJCOM_WINDOW`), else
//!   to the application's window. Its `HDDF` is then Warpine's.
//! - `HM_TUTORIAL` to the application's window, for the Tutorial choice.
//!
//! A page is shown before the program is asked, and filled as it answers.
//! When it makes the window show another page meanwhile, the questions
//! about the first one end.
//!
//! Behaviour follows the PM Reference and the IPF guide. Unverified,
//! Warpine's own: the order of the questions, and that a page shown over
//! another is `SWAP_PAGE`, the first one `OPEN_PAGE`.

use super::constants::*;
use super::helpmgr::chain_end;
use super::ipf_file::{lines_text, TextKind};
use super::mutex_ext::MutexExt;
use super::pm_helpview::{Shows, ViewPage};
use super::pm_hook::{CallChain, ChainEnd, ChainThen};
use super::pm_types::WindowManager;
use super::we_exec::message_pointer;
use super::{ApiResult, Loader};

// HM_NOTIFY's events (<pmhelp.h>). Warpine's help window has no history
// window and opens no library by itself: OPEN_HISTORY and OPEN_LIBRARY are
// never sent.
const OPEN_COVERPAGE: u16 = 1;
const OPEN_PAGE: u16 = 2;
const SWAP_PAGE: u16 = 3;
const OPEN_TOC: u16 = 4;
const OPEN_INDEX: u16 = 5;
const OPEN_SEARCH_HIT_LIST: u16 = 7;
const HELP_REQUESTED: u16 = 9;
const CONTROL_SELECTED: u16 = 0x0B;

/// The most numbers read of `HM_INVALIDATE_DDF_DATA`'s array; a page has
/// fewer places.
const MAX_INVALIDATED: u32 = 4096;

/// One question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// `HM_NOTIFY`: `event`, about window `hwnd`.
    Opened { event: u16, hwnd: u32 },
    /// `HM_CONTROL`: the page has this push button.
    Control(u16),
    /// `HM_QUERY_DDF_DATA` for the page's place `place`.
    Text { place: usize, res: u16 },
    /// `HM_NOTIFY`: push button `button` was pressed.
    Pressed { res: u16, button: u32 },
    /// `HM_NOTIFY`: help was asked for in the help window.
    HelpRequested,
    /// `HM_TUTORIAL`, its name at `name` in a block of Warpine's.
    Tutorial { name: u32 },
}

/// A question that was sent, as the end of its chain finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub view: u32,
    /// Which showing of a page it is about.
    showing: u32,
    ask: Ask,
    /// For a text: which question it is (`DdfTexts::ask`).
    question: u32,
    /// What the call that shows the page returns.
    ret: u32,
}

impl WindowManager {
    /// Viewer `view` of help window `win` shows `page`, over the one shown
    /// before when `keep`.
    pub(super) fn put_help_page(&mut self, win: u32, view: u32, page: ViewPage, keep: bool) {
        if let Some(v) = self.help_views.get_mut(view) { v.show(page, keep); }
        self.help_page_changed(win, view);
    }

    /// The page of viewer `view` is another or has other text: its plain
    /// text is the viewer's window text (what Print writes).
    pub(super) fn help_page_changed(&mut self, win: u32, view: u32) {
        let Some(v) = self.help_views.get_mut(view) else { return };
        v.selected = None;
        v.width = 0;
        let kind = if v.page.ddf.is_some() { TextKind::Utf8 } else { TextKind::Codepage };
        let text = super::codepage::cp_decode(&lines_text(&v.page.lines, kind), v.page.codepage);
        if let Some(w) = self.get_window_mut(view) { w.text = text; }
        self.caption_help_window(win);
        self.invalidate(view, None, false);
        self.mark_dirty(win);
    }

    /// The questions about the page viewer `view` shows; `is_open` says
    /// whether the help window was shown before.
    fn queue_help_asks(&mut self, win: u32, view: u32, is_open: bool) {
        let Some(v) = self.help_views.get_mut(view) else { return };
        if !is_open { v.asks.push_back(Ask::Opened { event: OPEN_COVERPAGE, hwnd: win }); }
        let event = match v.page.shows {
            Shows::Contents => OPEN_TOC,
            Shows::Index => OPEN_INDEX,
            Shows::Results => OPEN_SEARCH_HIT_LIST,
            Shows::Panel { .. } if is_open => SWAP_PAGE,
            Shows::Panel { .. } => OPEN_PAGE,
        };
        v.asks.push_back(Ask::Opened { event, hwnd: view });
        v.asks.extend(v.page.controls.iter().map(|c| Ask::Control(c.res)));
        let places = v.page.ddf.as_ref().map(|d| d.open_places()).unwrap_or_default();
        v.asks.extend(places.into_iter().map(|(place, res)| Ask::Text { place, res }));
    }
}

impl Loader {
    /// A page was put into viewer `view` of help window `win`: ask the
    /// program about it, then return `ret`.
    pub(super) fn help_page_shown(&self, tid: u32, win: u32, view: u32, is_open: bool, ret: u32) -> ApiResult {
        let showing = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.queue_help_asks(win, view, is_open);
            wm.help_views.get(view).map_or(0, |v| v.showing)
        };
        self.clear_help_controls(win, view);
        self.help_ask_next(tid, view, showing, ret)
    }

    /// Ask the next question about showing `showing` of viewer `view`, or
    /// return `ret` when there is none left.
    fn help_ask_next(&self, tid: u32, view: u32, showing: u32, ret: u32) -> ApiResult {
        loop {
            let ask = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(v) = wm.help_views.get_mut(view).filter(|v| v.showing == showing) else { break };
                let ask = v.asks.pop_front();
                (v.asking, v.asking_thread) = (ask, tid);
                ask
            };
            let Some(ask) = ask else { break };
            if let Some(r) = self.help_ask(tid, Asked { view, showing, ask, question: 0, ret }) { return r; }
        }
        ApiResult::Normal(ret)
    }

    /// Ask `asked`; `None` when there is no window to ask.
    fn help_ask(&self, tid: u32, mut asked: Asked) -> Option<ApiResult> {
        let help = self.shared.window_mgr.lock_or_recover().help_views.get(asked.view)?.instance;
        let application = || self.help_active(help, 0);
        let notify = |event: u16, res: u16| u32::from(res) | u32::from(event) << 16;
        let (to, msg, mp1, mp2) = match asked.ask {
            Ask::Opened { event, hwnd } => (application(), HM_NOTIFY, notify(event, 0), hwnd),
            Ask::Pressed { res, button } => (application(), HM_NOTIFY, notify(CONTROL_SELECTED, res), button),
            Ask::HelpRequested => (application(), HM_NOTIFY, notify(HELP_REQUESTED, 0), asked.view),
            Ask::Control(res) => (asked.view, HM_CONTROL, u32::from(res) << 16, 0),
            Ask::Text { res, .. } => (self.help_communicator(help), HM_QUERY_DDF_DATA, asked.view, u32::from(res)),
            Ask::Tutorial { name } => (application(), HM_TUTORIAL, name, 0),
        };
        if to == 0 { return None; }
        if matches!(asked.ask, Ask::Text { .. }) { asked.question = self.shared.window_mgr.lock_or_recover().help.ddf.ask(tid, help); }
        let steps = self.dde_send_steps(tid, to, msg, mp1, mp2);
        Some(self.start_chain(CallChain::new(tid, steps, false, ChainThen::HelpAsked(asked))))
    }

    /// The window that hears of a page's links (`HM_INFORM`) and makes its
    /// texts: the communication object, else the application's.
    pub(super) fn help_communicator(&self, help: u32) -> u32 {
        let set = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.help.instance(help).map(|i| i.communicator).filter(|&h| h != 0 && wm.is_window(h))
        };
        set.unwrap_or_else(|| self.help_active(help, 0))
    }

    /// A question was answered (the chain's result).
    pub(crate) fn help_asked(&self, chain: &CallChain, asked: Asked) -> ChainEnd {
        let Asked { view, showing, ask, ret, .. } = asked;
        let is_handled = chain.last != 0;
        match ask {
            Ask::Opened { .. } | Ask::Control(_) | Ask::Text { .. } => {
                self.help_take_answer(asked, chain.last);
                chain_end(self.help_ask_next(chain.tid, view, showing, ret))
            }
            Ask::Pressed { .. } | Ask::HelpRequested if is_handled => ChainEnd::Return(ret),
            Ask::Pressed { res, .. } => chain_end(self.help_button_acts(chain.tid, view, res)),
            Ask::HelpRequested => chain_end(self.help_command(chain.tid, view, super::help_controls::Command::Using)),
            Ask::Tutorial { name } => {
                self.shared.mem_mgr.lock_or_recover().free(name);
                ChainEnd::Return(ret)
            }
        }
    }

    /// What `answer` to `asked` does to the page its viewer shows, if that
    /// is still the one asked about.
    fn help_take_answer(&self, asked: Asked, answer: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // The program's text is no longer its own, whatever becomes of it.
        let part = wm.help.ddf.answered(asked.question, answer);
        let Some(v) = wm.help_views.get_mut(asked.view).filter(|v| v.showing == asked.showing) else { return };
        match asked.ask {
            // "IPF will not format the controls and re-size the window."
            Ask::Opened { .. } if answer != 0 => v.asks.retain(|a| !matches!(a, Ask::Control(_))),
            Ask::Text { place, .. } => if let Some(part) = part { wm.change_help_texts(asked.view, |page| page.fill(place, part)); },
            _ => {}
        }
    }

    /// The program left the question `asked` without an answer (an
    /// exception, ADR-0207): what was kept for it goes, and the questions
    /// about the page that would have followed.
    pub(crate) fn help_ask_left(&self, asked: Asked) {
        match asked.ask {
            Ask::Tutorial { name } => { self.shared.mem_mgr.lock_or_recover().free(name); return }
            Ask::Pressed { .. } | Ask::HelpRequested => return,
            Ask::Opened { .. } | Ask::Control(_) | Ask::Text { .. } => {}
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.help.ddf.answered(asked.question, 0);
        if let Some(v) = wm.help_views.get_mut(asked.view).filter(|v| v.showing == asked.showing) {
            v.asks.clear();
            v.asking = None;
        }
    }

    /// Push button `button` of viewer `view` was pressed.
    pub(super) fn help_button_pressed(&self, tid: u32, view: u32, res: u16, button: u32) -> ApiResult {
        self.help_ask_now(tid, view, Ask::Pressed { res, button }).unwrap_or_else(|| self.help_button_acts(tid, view, res))
    }

    /// F1 in the help window.
    pub(super) fn help_on_help(&self, tid: u32, view: u32) -> ApiResult {
        self.help_ask_now(tid, view, Ask::HelpRequested)
            .unwrap_or_else(|| self.help_command(tid, view, super::help_controls::Command::Using))
    }

    fn help_ask_now(&self, tid: u32, view: u32, ask: Ask) -> Option<ApiResult> {
        let showing = self.shared.window_mgr.lock_or_recover().help_views.get(view)?.showing;
        self.help_ask(tid, Asked { view, showing, ask, question: 0, ret: 0 })
    }

    /// The Tutorial choice: `HM_TUTORIAL` with the instance's tutorial.
    pub(super) fn help_tutorial(&self, tid: u32, view: u32) -> ApiResult {
        let name = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.help_views.get(view).and_then(|v| wm.help.instance(v.instance)).map(|i| i.tutorial.clone()).unwrap_or_default()
        };
        let mut bytes = super::codepage::cp_encode(&name, self.process_codepage());
        bytes.push(0);
        let Some(at) = self.shared.mem_mgr.lock_or_recover().alloc_kept(bytes.len() as u32) else { return ApiResult::Normal(0) };
        let written = self.guest_write_bytes(at, &bytes);
        written.and_then(|()| self.help_ask_now(tid, view, Ask::Tutorial { name: at })).unwrap_or_else(|| {
            self.shared.mem_mgr.lock_or_recover().free(at);
            ApiResult::Normal(0)
        })
    }

    /// `HM_INVALIDATE_DDF_DATA` for viewer `view`: what the program made
    /// for the places `mp1` and `mp2` name, all without them, is gone, and
    /// it is asked for anew; 0, or an `HMERR_*` code.
    pub(super) fn help_invalidate_texts(&self, tid: u32, view: u32, mp1: u32, mp2: u32) -> ApiResult {
        let numbers = if mp1 == 0 && mp2 == 0 { None } else {
            let count = mp1.min(MAX_INVALIDATED) as usize;
            let Some(bytes) = self.read_bytes_at(message_pointer(2, mp2), 2 * count) else { return ApiResult::Normal(HMERR_NO_MEMORY) };
            Some(bytes.as_chunks::<2>().0.iter().map(|&w| u16::from_le_bytes(w)).collect::<Vec<_>>())
        };
        let (showing, is_asking) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.change_help_texts(view, |page| page.open(|res| numbers.as_ref().is_none_or(|n| n.contains(&res))));
            let Some(v) = wm.help_views.get_mut(view) else { return ApiResult::Normal(HMERR_PANEL_NOT_FOUND) };
            let places = v.page.ddf.as_ref().map(|d| d.open_places()).unwrap_or_default();
            for (place, res) in places {
                let ask = Ask::Text { place, res };
                if !v.asks.contains(&ask) && v.asking != Some(ask) { v.asks.push_back(ask); }
            }
            (v.showing, v.asking.is_some())
        };
        // Sent while a question is open, its answer goes on with these.
        if is_asking { ApiResult::Normal(0) } else { self.help_ask_next(tid, view, showing, 0) }
    }
}

impl WindowManager {
    /// Change the program's texts in the page of viewer `view` by `f`.
    fn change_help_texts<R>(&mut self, view: u32, f: impl FnOnce(&mut super::help_page::DdfPage) -> R) {
        let Some(v) = self.help_views.get_mut(view) else { return };
        if v.page.with_ddf(f).is_none() { return; }
        let win = self.get_window(view).map_or(0, |w| w.parent);
        self.help_page_changed(win, view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::help_controls::Control;
    use super::super::helpmgr::tests::{instance_with, run};
    use super::super::ipf_file::{Line, Span};
    use super::super::guest_ptr::GuestPtr;
    use std::cell::{Cell, RefCell};

    const TID: u32 = 0;
    const PROC: u32 = 0x4321;
    const AT: u32 = 0x0030_0000;
    /// A button of the library's own.
    const MORE: u16 = 300;

    struct Desk {
        l: Loader,
        help: u32,
        win: u32,
        view: u32,
    }

    /// An application's window with an instance whose help window shows a
    /// page; `page()` is another with places 101 and 102 and two buttons.
    fn desk() -> Desk {
        let l = Loader::new_mock();
        let (tx, _rx) = crate::gui::create_gui_channel();
        let app = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            let app = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(app).unwrap().pfn_wp = PROC;
            app
        };
        let help = instance_with(&l, b"WPHELP.HLP");
        assert_eq!(l.win_associate_help_instance(TID, help, app), 1);
        run(&l, l.dispatch_builtin_control(help, HM_DISPLAY_HELP, 100, 0), &|_, _, _, _| None);
        let (win, view) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let win = wm.help.help_window(help).unwrap();
            (win, wm.help_view_of(win).unwrap())
        };
        Desk { l, help, win, view }
    }

    fn page() -> ViewPage {
        let line = |ddf: Option<u16>, text: &str| Line {
            ddf, spans: if text.is_empty() { vec![] } else { vec![Span { text: text.as_bytes().to_vec(), ..Default::default() }] }, ..Line::default()
        };
        let control = |res: u16, text: &str| Control { res, text: text.into() };
        ViewPage {
            lines: vec![line(Some(101), ""), line(None, "between"), line(Some(102), "")],
            codepage: 850,
            shows: Shows::Panel { toc: 1, number: Some(100) },
            controls: vec![control(CTRL_PREVIOUS_RES, "~Previous"), control(MORE, "~More")],
            ..Default::default()
        }.with_places()
    }
    const CTRL_PREVIOUS_RES: u16 = 1;

    impl Desk {
        fn show(&self, is_open: bool, answer: &dyn Fn(u32, u32, u32, u32) -> Option<u32>) -> u32 {
            self.l.shared.window_mgr.lock_or_recover().put_help_page(self.win, self.view, page(), true);
            run(&self.l, self.l.help_page_shown(TID, self.win, self.view, is_open, 77), answer)
        }

        /// A text of the program's that says `text`.
        fn text(&self, text: &str) -> u32 {
            let hddf = self.l.ddf_initialize(TID, self.help, 0, 0);
            self.l.guest_write_bytes(AT, &[text.as_bytes(), b"\0"].concat()).unwrap();
            assert_eq!(self.l.ddf_text(TID, hddf, GuestPtr::Narrow(AT)), 1);
            hddf
        }

        fn shown(&self) -> String {
            self.l.shared.window_mgr.lock_or_recover().get_window(self.view).unwrap().text.replace("\r\n", "|")
        }

        fn buttons(&self) -> Vec<u16> {
            self.l.shared.window_mgr.lock_or_recover().help_views.get(self.view).unwrap().buttons.iter().map(|&(_, r)| r).collect()
        }

        fn is_idle(&self) -> bool {
            let wm = self.l.shared.window_mgr.lock_or_recover();
            let v = wm.help_views.get(self.view).unwrap();
            wm.help.ddf.asking(TID) == 0 && v.asks.is_empty() && v.asking.is_none()
        }
    }

    #[test]
    fn a_page_asks_in_order_and_shows_the_answers() {
        let d = desk();
        let heard = RefCell::new(Vec::new());
        let texts = Cell::new(0);
        let r = d.show(false, &|to, msg, mp1, mp2| {
            heard.borrow_mut().push((to, msg, mp1, mp2));
            (msg == HM_QUERY_DDF_DATA).then(|| {
                texts.set(texts.get() + 1);
                assert_eq!(d.l.shared.window_mgr.lock_or_recover().help.ddf.asking(TID), d.help, "the desktop knows who asks");
                d.text(&format!("text {}", texts.get()))
            })
        });
        assert_eq!(r, 77);
        let notify = |event: u16| u32::from(event) << 16;
        assert_eq!(*heard.borrow(), [
            (PROC, HM_NOTIFY, notify(OPEN_COVERPAGE), d.win), (PROC, HM_NOTIFY, notify(OPEN_PAGE), d.view),
            (d.view, HM_CONTROL, u32::from(CTRL_PREVIOUS_RES) << 16, 0), (d.view, HM_CONTROL, u32::from(MORE) << 16, 0),
            (PROC, HM_QUERY_DDF_DATA, d.view, 101), (PROC, HM_QUERY_DDF_DATA, d.view, 102),
        ]);
        assert!(d.shown().starts_with("text 1|between|text 2"), "{}", d.shown());
        assert_eq!(d.buttons(), [CTRL_PREVIOUS_RES, MORE]);
        assert!(d.is_idle());
    }

    #[test]
    fn a_handled_notify_keeps_the_buttons_out() {
        let d = desk();
        d.show(true, &|_, msg, mp1, _| {
            assert_ne!(msg, HM_CONTROL);
            (msg == HM_NOTIFY).then(|| { assert_eq!(mp1 >> 16, u32::from(SWAP_PAGE)); 1 })
        });
        assert!(d.buttons().is_empty());
        // A subclass of the page that answers HM_CONTROL itself keeps one out.
        d.show(true, &|_, msg, mp1, _| (msg == HM_CONTROL && mp1 >> 16 == u32::from(MORE)).then_some(0));
        assert_eq!(d.buttons(), [CTRL_PREVIOUS_RES]);
    }

    /// The program shows another page while it is asked about this one.
    #[test]
    fn another_page_ends_the_questions_and_drops_the_answer() {
        let d = desk();
        let (asked, late) = (Cell::new(0), Cell::new(0));
        let r = d.show(true, &|_, msg, _, _| (msg == HM_QUERY_DDF_DATA).then(|| {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                let other = ViewPage { lines: vec![Line { spans: vec![Span { text: b"other".to_vec(), ..Default::default() }], ..Line::default() }], ..Default::default() };
                d.l.shared.window_mgr.lock_or_recover().put_help_page(d.win, d.view, other, true);
                run(&d.l, d.l.help_page_shown(TID, d.win, d.view, true, 0), &|_, _, _, _| None);
            }
            late.set(d.text("late"));
            late.get()
        }));
        assert_eq!((r, asked.get()), (77, 1));
        assert!(d.shown().starts_with("other"), "{}", d.shown());
        assert!(d.is_idle());
        assert!(d.l.shared.window_mgr.lock_or_recover().help.ddf.take(late.get()).is_none(), "the text is gone");
    }

    #[test]
    fn invalidated_places_are_asked_for_again() {
        let d = desk();
        let n = Cell::new(0);
        let count = |_: u32, msg: u32, _: u32, _: u32| (msg == HM_QUERY_DDF_DATA).then(|| { n.set(n.get() + 1); d.text(&format!("{}", n.get())) });
        d.show(true, &count);
        d.l.guest_write::<u16>(AT + 256, 102).unwrap();
        assert_eq!(run(&d.l, d.l.dispatch_builtin_control(d.view, HM_INVALIDATE_DDF_DATA, 1, AT + 256), &count), 0);
        assert!(d.shown().starts_with("1|between|3"), "{}", d.shown());
        assert_eq!(run(&d.l, d.l.dispatch_builtin_control(d.view, HM_INVALIDATE_DDF_DATA, 0, 0), &count), 0);
        assert!(d.shown().starts_with("4|between|5"), "{}", d.shown());
        assert_eq!(run(&d.l, d.l.dispatch_builtin_control(d.view, HM_INVALIDATE_DDF_DATA, 4, 0xFFFF_FF00), &count), HMERR_NO_MEMORY);
        assert_eq!(n.get(), 5);
        // From within a question: the open one goes on with them, once.
        let again = |_: u32, msg: u32, _: u32, res: u32| (msg == HM_QUERY_DDF_DATA).then(|| {
            n.set(n.get() + 1);
            if n.get() == 7 {
                assert_eq!(run(&d.l, d.l.dispatch_builtin_control(d.view, HM_INVALIDATE_DDF_DATA, 1, AT + 512), &|_, _, _, _| panic!("not now")), 0);
            }
            d.text(&format!("{res}"))
        });
        d.l.guest_write::<u16>(AT + 512, 101).unwrap();
        d.show(true, &again);
        assert_eq!(n.get(), 8, "101, 102, and 101 once more");
        assert!(d.shown().starts_with("101|between|102"), "{}", d.shown());
        assert!(d.is_idle());
    }

    #[test]
    fn a_question_left_by_an_exception_ends_them_all() {
        let d = desk();
        d.l.shared.window_mgr.lock_or_recover().put_help_page(d.win, d.view, page(), true);
        let mut r = d.l.help_page_shown(TID, d.win, d.view, true, 0);
        loop {
            let ApiResult::CallChain(mut c) = r else { panic!("{r:?}") };
            let ChainThen::HelpAsked(asked) = c.then else { panic!("{:?}", c.then) };
            if matches!(asked.ask, Ask::Text { .. }) {
                d.l.help_ask_left(asked);
                break;
            }
            c.steps.clear();
            c.returned(0, false);
            r = match d.l.finish_chain(&c) { ChainEnd::Next(c) => ApiResult::CallChain(c), other => panic!("{other:?}") };
        }
        assert!(d.is_idle());
    }

    /// A thread ends in its answer to a page's question: the page goes on
    /// asking when the next one shows it (code review 2027-01-02).
    #[test]
    fn a_thread_that_ends_in_a_question_leaves_none() {
        let d = desk();
        d.l.shared.window_mgr.lock_or_recover().put_help_page(d.win, d.view, page(), true);
        let first = d.l.help_page_shown(TID + 1, d.win, d.view, true, 77);
        assert!(matches!(first, ApiResult::CallChain(_)));
        {
            let mut wm = d.l.shared.window_mgr.lock_or_recover();
            wm.help.ddf.ask(TID + 1, d.help);
            wm.forget_thread(TID);
            assert!(wm.help_views.get(d.view).unwrap().asking.is_some(), "another thread's");
            wm.forget_thread(TID + 1);
            assert_eq!(wm.help.ddf.asking(TID + 1), 0);
        }
        assert!(d.is_idle());
    }

    /// The help window went while the program was asked.
    #[test]
    fn an_answer_for_a_window_that_is_gone_is_dropped() {
        let d = desk();
        let late = Cell::new(0);
        let r = d.show(true, &|_, msg, _, _| (msg == HM_QUERY_DDF_DATA).then(|| {
            late.set(d.text("late"));
            d.l.shared.window_mgr.lock_or_recover().destroy_window(d.win);
            late.get()
        }));
        assert_eq!(r, 77);
        assert!(d.l.shared.window_mgr.lock_or_recover().help.ddf.take(late.get()).is_none(), "the text is gone");
        assert_eq!(d.l.shared.window_mgr.lock_or_recover().help.ddf.asking(TID), 0);
    }

    #[test]
    fn a_pressed_button_is_told_first() {
        let d = desk();
        d.show(true, &|_, _, _, _| None);
        let (button, heard) = (0x77, Cell::new(0));
        for (answer, wants) in [(0, 0), (1, 0)] {
            let r = d.l.help_button_pressed(TID, d.view, MORE, button);
            assert_eq!(run(&d.l, r, &|to, msg, mp1, mp2| {
                assert_eq!((to, msg, mp1, mp2), (PROC, HM_NOTIFY, u32::from(MORE) | u32::from(CONTROL_SELECTED) << 16, button));
                heard.set(heard.get() + 1);
                Some(answer)
            }), wants);
        }
        assert_eq!(heard.get(), 2);
        // Previous goes back, unless the program took the button for itself.
        let shown = d.shown();
        let press = |answer: u32| run(&d.l, d.l.help_button_pressed(TID, d.view, CTRL_PREVIOUS_RES, button), &|_, msg, _, _| (msg == HM_NOTIFY).then_some(answer));
        press(1);
        assert_eq!(d.shown(), shown);
        press(0);
        assert_ne!(d.shown(), shown);
    }

    /// A choice of the program's own menu bar may have the number of a push
    /// button: it is the choice.
    #[test]
    fn a_choice_with_a_buttons_number_is_the_choice() {
        let d = desk();
        d.show(true, &|_, _, _, _| None);
        d.l.shared.window_mgr.lock_or_recover().help_views.get_mut(d.view).unwrap().has_own_bar = true;
        let id = 0x4000;
        assert!(d.l.help_button(d.view, id).is_some());
        for (source, expected) in [(CMDSRC_MENU, HM_ACTIONBAR_COMMAND), (CMDSRC_PUSHBUTTON, HM_NOTIFY)] {
            let heard = RefCell::new(Vec::new());
            run(&d.l, d.l.help_window_message(d.win, WM_COMMAND, id, source).unwrap(), &|_, msg, _, _| { heard.borrow_mut().push(msg); Some(1) });
            assert_eq!(*heard.borrow(), [expected], "{source}");
        }
    }

    /// The user can choose the tutorial, or press a button, while the
    /// program is still asked about the page: that ends no question.
    #[test]
    fn what_the_user_asks_for_meanwhile_ends_no_question() {
        let d = desk();
        let n = Cell::new(0);
        d.show(true, &|_, msg, _, res| (msg == HM_QUERY_DDF_DATA).then(|| {
            n.set(n.get() + 1);
            run(&d.l, d.l.help_tutorial(TID, d.view), &|_, _, _, _| Some(0));
            let pressed = Asked { view: d.view, showing: 0, ask: Ask::Pressed { res: MORE, button: 1 }, question: 0, ret: 0 };
            d.l.help_ask_left(pressed);
            assert_eq!(d.l.shared.window_mgr.lock_or_recover().help.ddf.asking(TID), d.help, "it still asks");
            d.text(&format!("{res}"))
        }));
        assert_eq!(n.get(), 2);
        assert!(d.shown().starts_with("101|between|102"), "{}", d.shown());
        assert!(d.is_idle());
    }

    #[test]
    fn the_tutorial_choice_names_the_instances_tutorial() {
        let d = desk();
        let name = RefCell::new(String::new());
        let ask = || run(&d.l, d.l.help_tutorial(TID, d.view), &|to, msg, mp1, _| {
            assert_eq!((to, msg), (PROC, HM_TUTORIAL));
            *name.borrow_mut() = d.l.read_guest_string(mp1);
            Some(0)
        });
        ask();
        assert_eq!(*name.borrow(), "", "an instance without one");
        {
            let mut wm = d.l.shared.window_mgr.lock_or_recover();
            wm.help.instance_mut(d.help).unwrap().tutorial = "LEARN.EXE".into();
        }
        ask();
        assert_eq!(*name.borrow(), "LEARN.EXE");
    }
}
