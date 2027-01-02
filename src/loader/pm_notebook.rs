// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `WC_NOTEBOOK`: pages with major and minor tabs, a status line and page
//! buttons (IBM *PM Programming Reference*, "Notebook Controls"; messages,
//! styles and structures from `<pmstddlg.h>` `INCL_WINSTDBOOK`).
//!
//! A notebook keeps an ordered list of pages ([`NotebookState`]). Each page
//! has an id (`BKM_INSERTPAGE` returns it), a style (`BKA_MAJOR` /
//! `BKA_MINOR` give it a tab, `BKA_STATUSTEXTON` shows its status line,
//! `BKA_AUTOPAGESIZE` makes the notebook size its window), application data,
//! a page window (`BKM_SETPAGEWINDOWHWND`; usually a dialog loaded with the
//! notebook as parent, embedded in it — ADR-0042), a tab text and a status
//! text. One page is the top page: its window is shown in the page area,
//! the others' are hidden.
//!
//! Layout ([`Layout`]): major tabs along the side `BKS_MAJORTAB*` names
//! (right by default), minor tabs — those of the top page's major section
//! — along the bottom (top / bottom major tabs: along the right), the status
//! line and two page buttons (previous / next) under the page;
//! `BKS_TABBEDDIALOG` (Warp 4) puts the major tabs in a row on top, or at
//! the bottom, and has no minor tabs, status line or page buttons, unless
//! its pages need them. Tabs that do not fit their
//! band scroll: two arrows at the band's end move it by one tab, and
//! turning to a page brings its tab into view. Notebook buttons
//! (`BKM_SETNOTEBOOKBUTTONS`, Warp 4, with `BKS_BUTTONAREA`) are push buttons of kind
//! `BS_NOTEBOOKBUTTON` in a row along the notebook's bottom, common to all
//! pages; their `WM_COMMAND` goes to the top page's window (their owner
//! follows the top page), else to the notebook's owner. A tab shows its bitmap
//! (`BKM_SETTABBITMAP`, stretched to the tab) instead of its text, on its
//! colour (`BKM_SETTABCOLOR`); one without either is the owner's to draw
//! (`WM_DRAWITEM`). `BKS_ROUNDEDTABS` / `BKS_POLYGONTABS` cut
//! the tabs' outer corners round or straight; `BKS_SPIRALBIND` draws loops
//! along the page's bound edge; `BKS_BACKPAGES*` puts the back pages at
//! that corner (and the binding on the other side); a notebook button
//! shows its `hImage` left of its text. Sizes, colours and these shapes
//! are Warpine's own (TODO(unverified): what PM's look like).
//!
//! Page windows: `BKM_SETPAGEWINDOWHWND`, or `BKM_SETPAGEINFO` with
//! `BFA_PAGEFROMDLGRES` (a dialog resource) / `BFA_PAGEFROMDLGTEMPLATE` (a
//! `DLGTEMPLATE` in memory), loaded with the notebook as parent and owner
//! at once (`bLoadDlg` TRUE) or when the page is first turned to.
//!
//! Notifications: `WM_CONTROL` to the owner with `BKN_PAGESELECTEDPENDING`
//! and `BKN_PAGESELECTED` (a `PAGESELECTNOTIFY`) and `BKN_PAGEDELETED` (a
//! `DELETENOTIFY`) are sent through the owner-call queue (`pm_owner.rs`) —
//! the owner reads the structure before the call that turned or deleted
//! the page returns —, `BKN_NEWPAGESIZE` whenever the page area is another
//! rectangle than before, whatever moved it, and `BKN_HELP`. A turn asks
//! `BKN_PAGESELECTEDPENDING` first; an owner that sets `ulPageIdNew` to 0
//! keeps the current page, and `BKN_PAGESELECTED` follows only a turn made.
//! The keyboard moves a selection cursor ([`Cursor`]) over the major tabs,
//! the minor tabs and the page buttons; Enter or Space turns to its tab, and
//! so does a tab's mnemonic. Keys the notebook does not use go to its owner,
//! so Tab moves from the last of these in a dialog into the top page
//! (`WindowManager::next_tab_stop`), as Enter reaches the dialog's default
//! button while the cursor's page is the top one.
//!
//! Unverified (no source): whether inserting the first page or deleting
//! the top page selects a page with a notification (Warpine selects
//! silently), `BKM_QUERYPAGECOUNT(BKA_END)` without "the notebook's back
//! cover" its page counts (Warpine answers the pages, as programs use it),
//! whether `BKN_PAGESELECTEDPENDING` is also sent for
//! `BKM_TURNTOPAGE` (it is here, which still returns TRUE when the owner
//! refuses), the owner of a loaded page dialog (the notebook here), where
//! the buttons' `WM_COMMAND` goes, a tab bitmap
//! replacing the text, and the arrows scrolling without turning a page.

use super::constants::*;
use super::pm_structs::wide_offset;
use super::we_exec::message_pointer;
use super::pm_dialog::mnemonic_label;
use super::pm_minmax::pack_size;
use super::pm_owner::{OwnerCall, OwnerCallKind};
use super::pm_types::{default_color, WindowManager};
use super::{ApiResult, Loader, MutexExt, Painter};

pub const CLASS_NOTEBOOK: &str = "WC_NOTEBOOK";

pub const BKM_CALCPAGERECT: u32 = 0x0353;
pub const BKM_DELETEPAGE: u32 = 0x0354;
pub const BKM_INSERTPAGE: u32 = 0x0355;
pub const BKM_INVALIDATETABS: u32 = 0x0356;
pub const BKM_TURNTOPAGE: u32 = 0x0357;
pub const BKM_QUERYPAGECOUNT: u32 = 0x0358;
pub const BKM_QUERYPAGEID: u32 = 0x0359;
pub const BKM_QUERYPAGEDATA: u32 = 0x035a;
pub const BKM_QUERYPAGEWINDOWHWND: u32 = 0x035b;
pub const BKM_QUERYTABBITMAP: u32 = 0x035c;
pub const BKM_QUERYTABTEXT: u32 = 0x035d;
pub const BKM_SETDIMENSIONS: u32 = 0x035e;
pub const BKM_SETPAGEDATA: u32 = 0x035f;
pub const BKM_SETPAGEWINDOWHWND: u32 = 0x0360;
pub const BKM_SETSTATUSLINETEXT: u32 = 0x0361;
pub const BKM_SETTABBITMAP: u32 = 0x0362;
pub const BKM_SETTABTEXT: u32 = 0x0363;
pub const BKM_SETNOTEBOOKCOLORS: u32 = 0x0364;
pub const BKM_QUERYPAGESTYLE: u32 = 0x0365;
pub const BKM_QUERYSTATUSLINETEXT: u32 = 0x0366;
pub const BKM_SETPAGEINFO: u32 = 0x0367;
pub const BKM_QUERYPAGEINFO: u32 = 0x0368;
pub const BKM_SETTABCOLOR: u32 = 0x0374;
pub const BKM_SETNOTEBOOKBUTTONS: u32 = 0x0375;

pub const BKN_PAGESELECTED: u32 = 130;
pub const BKN_NEWPAGESIZE: u32 = 131;
pub const BKN_HELP: u32 = 132;
pub const BKN_PAGEDELETED: u32 = 133;
pub const BKN_PAGESELECTEDPENDING: u32 = 134;

pub const BKA_ALL: u32 = 1;
pub const BKA_SINGLE: u32 = 2;
pub const BKA_TAB: u32 = 4;
pub const BKA_LAST: u16 = 0x0002;
pub const BKA_FIRST: u16 = 0x0004;
pub const BKA_NEXT: u16 = 0x0008;
pub const BKA_PREV: u16 = 0x0010;
pub const BKA_TOP: u16 = 0x0020;
pub const BKA_MAJORTAB: u32 = 0x0001;
pub const BKA_MINORTAB: u32 = 0x0002;
pub const BKA_PAGEBUTTON: u32 = 0x0100;
pub const BKA_STATUSTEXTON: u16 = 0x0001;
pub const BKA_MAJOR: u16 = 0x0040;
pub const BKA_MINOR: u16 = 0x0080;
pub const BKA_AUTOPAGESIZE: u16 = 0x0100;
/// The bits that give a page a tab.
const BKA_TABS: u16 = BKA_MAJOR | BKA_MINOR;
/// `BKM_SETTABCOLOR`: every tab in one of [`AUTO_COLORS`].
pub const BKA_AUTOCOLOR: u32 = u32::MAX;
/// A notebook button's id is less than this.
pub const BKA_MAXBUTTONID: u32 = 7999;

pub const BKS_MAJORTABRIGHT: u32 = 0x0000_0010;
pub const BKS_MAJORTABLEFT: u32 = 0x0000_0020;
pub const BKS_MAJORTABTOP: u32 = 0x0000_0040;
pub const BKS_MAJORTABBOTTOM: u32 = 0x0000_0080;
pub const BKS_STATUSTEXTRIGHT: u32 = 0x0000_1000;
pub const BKS_STATUSTEXTCENTER: u32 = 0x0000_2000;
pub const BKS_TABTEXTRIGHT: u32 = 0x0000_4000;
pub const BKS_TABTEXTCENTER: u32 = 0x0000_8000;
pub const BKS_TABBEDDIALOG: u32 = 0x0000_0800;
pub const BKS_BACKPAGESBR: u32 = 0x0000_0001;
pub const BKS_BACKPAGESBL: u32 = 0x0000_0002;
pub const BKS_BACKPAGESTR: u32 = 0x0000_0004;
pub const BKS_BACKPAGESTL: u32 = 0x0000_0008;
pub const BKS_ROUNDEDTABS: u32 = 0x0000_0100;
pub const BKS_POLYGONTABS: u32 = 0x0000_0200;
/// With `BKS_TABBEDDIALOG`, the same bit: room for notebook buttons.
pub const BKS_BUTTONAREA: u32 = 0x0000_0200;
pub const BKS_SPIRALBIND: u32 = 0x0000_0400;

/// `BKA_*COLOR[INDEX]` attributes of `BKM_SETNOTEBOOKCOLORS`, in pairs
/// (index, RGB) for: page background, major tab background, minor tab
/// background, major tab text, minor tab text.
const BKA_BACKGROUNDPAGECOLORINDEX: u32 = 0x0001;
const BKA_FOREGROUNDMINORCOLOR: u32 = 0x000A;
const NOTEBOOK_COLORS: usize = 5;
/// `BKA_AUTOCOLOR`'s tab colours (the PM Reference, `BKM_SETTABCOLOR`).
const AUTO_COLORS: [u32; 10] = [0x0055_DBFF, 0x0080_DBAA, 0x0080_92FF, 0x00D5_B6AA, 0x00FF_FFAA,
                                0x00AA_92AA, 0x00FF_9255, 0x00FF_DB55, 0x00FF_B6AA, 0x00FF_DBAA];

/// `BOOKERR_INVALID_PARAMETERS`.
pub const BOOKERR_INVALID_PARAMETERS: u32 = u32::MAX;

/// `BOOKPAGEINFO.fl` flags (Warp 4).
const BFA_PAGEDATA: u32 = 0x0000_0001;
const BFA_PAGEFROMHWND: u32 = 0x0000_0002;
const BFA_PAGEFROMDLGTEMPLATE: u32 = 0x0000_0004;
const BFA_PAGEFROMDLGRES: u32 = 0x0000_0008;
const BFA_STATUSLINE: u32 = 0x0000_0010;
const BFA_MAJORTABBITMAP: u32 = 0x0000_0020;
const BFA_MINORTABBITMAP: u32 = 0x0000_0040;
const BFA_MAJORTABTEXT: u32 = 0x0000_0080;
const BFA_MINORTABTEXT: u32 = 0x0000_0100;
/// `BOOKPAGEINFO` field offsets in a 32-bit program (ULONGs / pointers,
/// 4 bytes each); a WE program's lie after its 8-byte pointers
/// ([`BPI_PTRS`], `Loader::bpi`).
const BPI_FL: u32 = 4;
const BPI_PAGEDATA: u32 = 12;
const BPI_LOADDLG: u32 = 8;
const BPI_HWNDPAGE: u32 = 16;
const BPI_PFNDLGPROC: u32 = 20;
const BPI_IDDLG: u32 = 24;
const BPI_HMODDLG: u32 = 28;
const BPI_CREATEPARAMS: u32 = 32;
const BPI_PDLGT: u32 = 36;
const BPI_CBSTATUSLINE: u32 = 40;
const BPI_PSZSTATUSLINE: u32 = 44;
const BPI_HBMMAJORTAB: u32 = 48;
const BPI_HBMMINORTAB: u32 = 52;
const BPI_CBMAJORTAB: u32 = 56;
const BPI_PSZMAJORTAB: u32 = 60;
const BPI_CBMINORTAB: u32 = 64;
const BPI_PSZMINORTAB: u32 = 68;
/// `BOOKPAGEINFO`'s pointer-sized words: `ulPageData` (a `ULONG_PTR`,
/// ADR-0214), `pfnPageDlgProc`, `pPageDlgCreateParams`, `pdlgtPage`,
/// `pszStatusLine`, `pszMajorTab`, `pszMinorTab`, `pBidiInfo`.
const BPI_PTRS: &[usize] = &[3, 5, 8, 9, 11, 15, 17, 18];
/// `NOTEBOOKBUTTON`: `pszText`, `idButton`, `hImage`, `flStyle`.
const NOTEBOOK_BUTTON_BYTES: u32 = 16;
/// Its pointer word, `pszText`.
const NOTEBOOK_BUTTON_PTRS: &[usize] = &[0];
/// At most this many notebook buttons.
pub const MAX_NOTEBOOK_BUTTONS: usize = 32;

/// At most this many pages.
pub const MAX_PAGES: usize = 4096;
/// The first page id handed out.
const FIRST_PAGE_ID: u32 = 0x100;

/// Warpine's sizes, in pels.
const MARGIN: i32 = 4;
const BACK_PAGES: i32 = 6;
/// How far a rounded or polygon tab's outer corners reach in.
const TAB_CORNER: i32 = 5;
/// The spiral binding: a loop every this many pels, so wide.
const SPIRAL_STEP: i32 = 10;
const SPIRAL_W: i32 = 8;
const DEFAULT_MAJOR_TAB: (i32, i32) = (80, 22);
const DEFAULT_MINOR_TAB: (i32, i32) = (60, 20);
const DEFAULT_PAGE_BUTTON: (i32, i32) = (21, 21);
const TAB_TEXT_PAD: i32 = 6;
const MAX_DIMENSION: i32 = 1024;
/// The least a tab shown measures: "the minimum width and height for
/// display is 7 pels".
const MIN_TAB: i32 = 7;
/// How far from a tab's edges its content stays.
const TAB_INSET: i32 = 2;
/// A tab scroll arrow's short side, and the notebook buttons' height,
/// least width and text padding.
const ARROW: i32 = 16;
const BUTTON_H: i32 = 24;
const BUTTON_MIN_W: i32 = 60;
const BUTTON_PAD: i32 = 12;

/// Colours (RGB).
const PAGE_COLOR: u32 = 0x00F0_F0F0;
const TAB_COLOR: u32 = 0x00C8_C8C8;
const EDGE_COLOR: u32 = 0x0080_8080;
const LIGHT_COLOR: u32 = 0x00FF_FFFF;
const TEXT_COLOR: u32 = 0x0000_0000;
const FOCUS_COLOR: u32 = 0x0000_0080;

/// One page.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Page {
    pub id: u32,
    pub style: u16,
    pub data: u64,
    pub hwnd: u32,
    pub tab_text: String,
    pub status: String,
    pub bitmap: u32,
    /// `BKM_SETTABCOLOR` (RGB); `None` = the notebook's tab colour.
    pub tab_color: Option<u32>,
    /// A page dialog to load when the page is first turned to.
    pub dialog: Option<PageDialog>,
}

/// A page dialog `BKM_SETPAGEINFO` names: its procedure, creation
/// parameters and where its template is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageDialog {
    pub proc_addr: u32,
    pub params: u32,
    pub source: DialogSource,
}

/// Where a page dialog's template is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogSource {
    /// Dialog resource `id` of module `hmod`.
    Resource { hmod: u32, id: u32 },
    /// A `DLGTEMPLATE` in guest memory.
    Template(u32),
}

/// A notebook button: its window and text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookButton {
    pub hwnd: u32,
    pub text: String,
    /// `NOTEBOOKBUTTON.hImage`: a bitmap drawn on the button (0: none).
    pub image: u32,
}

/// Where the back pages show: towards the right (else the left) and the
/// bottom (else the top) of the page (`BKS_BACKPAGES*`; bottom right by
/// default).
pub fn back_pages(style: u32) -> (bool, bool) {
    if style & BKS_BACKPAGESBR != 0 { (true, true) }
    else if style & BKS_BACKPAGESTL != 0 { (false, false) }
    else if style & BKS_BACKPAGESTR != 0 { (true, false) }
    else if style & BKS_BACKPAGESBL != 0 { (false, true) }
    else { (true, true) }
}

/// How far a tab's outer corners are cut at `k` pels from its outer edge:
/// a quarter circle (`BKS_ROUNDEDTABS`), a diagonal (`BKS_POLYGONTABS`),
/// nothing (square tabs, the default).
pub fn tab_corner_cut(style: u32, k: i32) -> i32 {
    if k >= TAB_CORNER { return 0; }
    if style & BKS_POLYGONTABS != 0 {
        TAB_CORNER - k
    } else if style & BKS_ROUNDEDTABS != 0 {
        let r = TAB_CORNER as f32;
        let dy = r - k as f32 - 0.5;
        (r - (r * r - dy * dy).max(0.0).sqrt()).round() as i32
    } else {
        0
    }
}

impl Page {
    fn major(&self) -> bool { self.style & BKA_MAJOR != 0 }
    fn minor(&self) -> bool { self.style & BKA_MINOR != 0 && !self.major() }
    fn has_tab(&self) -> bool { self.style & BKA_TABS != 0 }
    fn has_status(&self) -> bool { self.style & BKA_STATUSTEXTON != 0 }
    /// The owner draws the tab's content.
    fn owner_drawn(&self) -> bool { self.has_tab() && self.bitmap == 0 && self.tab_text.is_empty() }
}

/// Where the selection cursor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    /// On the tab of a page (one that shows no tab: on the top page's).
    Tab(u32),
    /// On a page button: the one to the next page, or to the previous.
    Button { forward: bool },
}

/// A notebook's pages and settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookState {
    pub pages: Vec<Page>,
    next_id: u32,
    /// The top page's id (0: no pages).
    pub top: u32,
    pub major_tab: Option<(i32, i32)>,
    pub minor_tab: Option<(i32, i32)>,
    pub page_button: (i32, i32),
    /// `BKM_SETNOTEBOOKCOLORS`, by attribute pair (RGB).
    pub colors: [Option<u32>; NOTEBOOK_COLORS],
    /// `BKA_AUTOCOLOR`: a tab without a colour of its own takes one of
    /// [`AUTO_COLORS`].
    pub auto_colors: bool,
    pub cursor: Cursor,
    /// The size the page windows were last laid out for.
    pub laid_out: (i32, i32),
    /// The page area then: another one is told (`BKN_NEWPAGESIZE`).
    pub page_area: Rect,
    /// The first major / minor tab shown when they do not all fit.
    pub major_first: usize,
    pub minor_first: usize,
    /// `BKM_SETNOTEBOOKBUTTONS`.
    pub buttons: Vec<NotebookButton>,
    /// The pages of the page list last shown (pm_pagelist.rs).
    pub listed: Vec<u32>,
}

impl Default for NotebookState {
    fn default() -> Self {
        NotebookState {
            pages: Vec::new(), next_id: FIRST_PAGE_ID, top: 0, major_tab: None, minor_tab: None,
            page_button: DEFAULT_PAGE_BUTTON, colors: [None; NOTEBOOK_COLORS], auto_colors: false,
            cursor: Cursor::Tab(0), laid_out: (0, 0), page_area: (0, 0, 0, 0),
            major_first: 0, minor_first: 0, buttons: Vec::new(), listed: Vec::new(),
        }
    }
}

impl NotebookState {
    pub fn index(&self, id: u32) -> Option<usize> {
        (id != 0).then(|| self.pages.iter().position(|p| p.id == id)).flatten()
    }

    pub fn page(&self, id: u32) -> Option<&Page> {
        self.index(id).map(|i| &self.pages[i])
    }

    pub fn page_mut(&mut self, id: u32) -> Option<&mut Page> {
        self.index(id).map(|i| &mut self.pages[i])
    }

    /// `BKM_INSERTPAGE`: a new page with `style` at `order` (`BKA_FIRST`,
    /// `BKA_LAST`, or `BKA_NEXT` / `BKA_PREV` of page `reference`); its id,
    /// or `None` (a bad order or reference, too many pages). The first page
    /// becomes the top page.
    pub fn insert(&mut self, reference: u32, style: u16, order: u16) -> Option<u32> {
        if self.pages.len() >= MAX_PAGES {
            return None;
        }
        let at = match order {
            BKA_FIRST => 0,
            BKA_LAST => self.pages.len(),
            BKA_NEXT => self.index(reference)? + 1,
            BKA_PREV => self.index(reference)?,
            _ => return None,
        };
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1)?;
        self.pages.insert(at, Page { id, style, ..Page::default() });
        if self.top == 0 {
            self.top = id;
        }
        Some(id)
    }

    /// The pages `BKM_DELETEPAGE` removes for page `id` and `how`
    /// (`BKA_SINGLE`, `BKA_TAB`: the page, which has a tab, and the
    /// following ones up to the next tab of its level or above,
    /// `BKA_ALL`), in order.
    pub fn deletion(&self, id: u32, how: u32) -> Option<Vec<usize>> {
        if how & BKA_ALL != 0 {
            return Some((0..self.pages.len()).collect());
        }
        let i = self.index(id)?;
        // BKA_SINGLE (also when no flag is given) wins over BKA_TAB.
        if how & BKA_SINGLE != 0 || how & BKA_TAB == 0 {
            return Some(vec![i]);
        }
        let p = &self.pages[i];
        if !p.has_tab() { return None; }
        let ends = |q: &Page| if p.major() { q.major() } else { q.major() || q.minor() };
        let end = self.pages[i + 1..].iter().position(ends).map_or(self.pages.len(), |n| i + 1 + n);
        Some((i..end).collect())
    }

    /// Remove pages `which` (indexes, ascending); a removed top page is
    /// replaced by the page after it (else before it). Returns the pages.
    pub fn remove(&mut self, which: &[usize]) -> Vec<Page> {
        let top_at = self.index(self.top);
        let mut removed = Vec::with_capacity(which.len());
        for &i in which.iter().rev() {
            if i < self.pages.len() {
                removed.push(self.pages.remove(i));
            }
        }
        removed.reverse();
        if self.index(self.top).is_none() {
            let at = top_at.map_or(0, |t| t.saturating_sub(which.iter().filter(|&&i| i < t).count()));
            self.top = self.pages.get(at).or(self.pages.last()).map_or(0, |p| p.id);
        }
        removed
    }

    /// `BKM_QUERYPAGEID`: the page `order` of `reference`, optionally only
    /// pages with `filter` (`BKA_MAJOR` / `BKA_MINOR`) style; `Ok(0)` when
    /// there is none, `Err` for a bad reference or order. The search for a
    /// minor tab ends at a major one.
    pub fn query_id(&self, reference: u32, order: u16, filter: u16) -> Result<u32, ()> {
        let filter = filter & BKA_TABS;
        fn first_of<'a>(pages: impl Iterator<Item = &'a Page>, filter: u16) -> u32 {
            for p in pages {
                if filter == 0 || p.style & filter != 0 { return p.id; }
                if filter == BKA_MINOR && p.major() { break; }
            }
            0
        }
        let at = || self.index(reference).ok_or(());
        Ok(match order {
            BKA_FIRST => first_of(self.pages.iter(), filter),
            BKA_LAST => first_of(self.pages.iter().rev(), filter),
            BKA_TOP => self.top,
            BKA_NEXT => first_of(self.pages[at()? + 1..].iter(), filter),
            BKA_PREV => first_of(self.pages[..at()?].iter().rev(), filter),
            _ => return Err(()),
        })
    }

    /// `BKM_QUERYPAGECOUNT`: the pages from `first` (0: the first page) on,
    /// up to the next one with a major tab (`end` `BKA_MAJOR`) or a minor
    /// one (`BKA_MINOR`), which is not counted, else to the last; `None`
    /// for a bad id.
    pub fn count(&self, first: u32, end: u16) -> Option<u32> {
        let at = if first == 0 { 0 } else { self.index(first)? };
        let stop = end & BKA_TABS;
        let Some((_, rest)) = self.pages[at..].split_first() else { return Some(0) };
        Some(1 + rest.iter().take_while(|p| p.style & stop == 0).count() as u32)
    }

    /// The index of the major page whose section holds the page at `i`.
    fn section_start(&self, i: usize) -> Option<usize> {
        (0..=i).rev().find(|&j| self.pages[j].major())
    }

    /// The major-tab pages, and the minor-tab pages of the top page's section.
    pub fn tabs(&self) -> (Vec<usize>, Vec<usize>) {
        let majors = (0..self.pages.len()).filter(|&i| self.pages[i].major()).collect();
        let minors = match self.index(self.top) {
            Some(t) => {
                let start = self.section_start(t).map_or(0, |s| s + 1);
                let end = self.pages[start..].iter().position(Page::major).map_or(self.pages.len(), |n| start + n);
                (start..end).filter(|&i| self.pages[i].minor()).collect()
            }
            None => Vec::new(),
        };
        (majors, minors)
    }

    /// The tab of the top page's section that is current (drawn attached).
    pub fn current_tabs(&self) -> (Option<usize>, Option<usize>) {
        let Some(t) = self.index(self.top) else { return (None, None) };
        let major = self.section_start(t);
        let minor = (major.map_or(0, |m| m + 1)..=t).rev().find(|&j| self.pages[j].minor());
        (major, minor)
    }

    /// Page `id` is on top now. The selection cursor goes to its tab, but
    /// stays on a page button.
    fn turned_to(&mut self, id: u32) {
        self.top = id;
        if matches!(self.cursor, Cursor::Tab(_)) { self.cursor = Cursor::Tab(id); }
    }

    /// The page whose tab the selection cursor is on, of the tabs shown
    /// (`minors`: the minor ones too); none while it is on a page button.
    pub fn cursor_tab(&self, minors: bool) -> Option<usize> {
        let Cursor::Tab(id) = self.cursor else { return None };
        let (major, minor) = self.current_tabs();
        let (all_major, all_minor) = self.tabs();
        self.index(id).filter(|i| all_major.contains(i) || (minors && all_minor.contains(i)))
            .or(major).or(minor.filter(|_| minors))
    }

    /// The page whose tab, of those `minors` says are shown, has mnemonic
    /// `ch`: the first one after the top page.
    fn mnemonic_page(&self, ch: char, minors: bool) -> Option<u32> {
        let after = self.index(self.top).map_or(0, |t| t + 1).min(self.pages.len());
        let (before, rest) = self.pages.split_at(after);
        rest.iter().chain(before).find(|p| {
            (p.major() || (minors && p.minor()))
                && super::pm_dialog::mnemonic(&p.tab_text).is_some_and(|m| m.to_lowercase().eq(ch.to_lowercase()))
        }).map(|p| p.id)
    }
}

/// A rectangle `(x, y, cx, cy)`.
pub type Rect = (i32, i32, i32, i32);

/// How many tabs of `size` pels fit in `room` pels when `n` do not: room
/// is left for the scroll arrows (`arrows` pels), and one tab always
/// shows. `None` when all `n` fit.
pub fn tabs_fitting(n: usize, size: i32, room: i32, arrows: i32) -> Option<usize> {
    if size <= 0 || n as i64 * size as i64 <= room as i64 {
        return None;
    }
    Some(((room - arrows).max(0) / size).max(1) as usize)
}

/// The range of `n` tabs shown from `first` when `fit` of them fit
/// (`None`: all), kept inside `0..n`.
pub fn shown_tabs(first: usize, n: usize, fit: Option<usize>) -> std::ops::Range<usize> {
    match fit {
        None => 0..n,
        Some(v) => {
            let v = v.min(n);
            let f = first.min(n - v);
            f..f + v
        }
    }
}

/// The first tab to show so that tab `pos` is in view, moving the shown
/// range from `first` as little as possible.
pub fn reveal_tab(first: usize, pos: usize, fit: Option<usize>) -> usize {
    match fit {
        None => 0,
        Some(_) if pos < first => pos,
        Some(v) if pos >= first + v => pos + 1 - v,
        Some(_) => first,
    }
}

/// One band of tabs: the tabs shown with their rectangles, the scroll
/// arrows (previous, next) when not all fit, the first tab shown and how
/// many fit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TabBand {
    pub tabs: Vec<(usize, Rect)>,
    pub arrows: Option<(Rect, Rect)>,
    pub first: usize,
    pub fit: Option<usize>,
    /// A column (arrows up / down) rather than a row (left / right).
    pub vertical: bool,
    /// A row whose tabs go from the right to the left.
    pub reversed: bool,
}

impl TabBand {
    /// The row within `left..right` with its tabs going the other way.
    fn reversed(mut self, left: i32, right: i32) -> TabBand {
        let mirror = |r: Rect| (left + right - r.0 - r.2, r.1, r.2, r.3);
        for (_, r) in &mut self.tabs { *r = mirror(*r); }
        self.arrows = self.arrows.map(|(prev, next)| (mirror(prev), mirror(next)));
        self.reversed = true;
        self
    }
}

/// Where a notebook's parts lie, in its own coordinates (bottom-left 0, 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub page: Rect,
    pub major: TabBand,
    pub minor: TabBand,
    pub status: Option<Rect>,
    pub prev_button: Option<Rect>,
    pub next_button: Option<Rect>,
    /// The notebook buttons, in the order of `NotebookState::buttons`.
    pub buttons: Vec<Rect>,
}

/// Which side the major tabs are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side { Right, Left, Top, Bottom }

/// The side the major tabs are on: the one the style names, else that of
/// the back pages. A tabbed dialog has them on top or at the bottom.
fn major_side(style: u32) -> Side {
    if style & BKS_TABBEDDIALOG != 0 {
        return if style & (BKS_MAJORTABTOP | BKS_MAJORTABBOTTOM) == BKS_MAJORTABBOTTOM { Side::Bottom } else { Side::Top };
    }
    if style & BKS_MAJORTABTOP != 0 { Side::Top }
    else if style & BKS_MAJORTABRIGHT != 0 { Side::Right }
    else if style & BKS_MAJORTABLEFT != 0 { Side::Left }
    else if style & BKS_MAJORTABBOTTOM != 0 { Side::Bottom }
    else {
        match back_pages(style) {
            (true, _) => Side::Right,
            (false, false) => Side::Left,
            (false, true) => Side::Bottom,
        }
    }
}

/// Whether a tabbed dialog's tabs go from the right to the left: the back
/// pages' style of its side says so.
fn tabs_reversed(style: u32) -> bool {
    style & BKS_TABBEDDIALOG != 0
        && style & if major_side(style) == Side::Bottom { BKS_BACKPAGESBL } else { BKS_BACKPAGESTL } != 0
}

/// A column of tabs `size` going down from `top` at `x`, the arrows under
/// it, within `bottom..top`.
fn tab_column(idx: &[usize], first: usize, size: (i32, i32), x: i32, bottom: i32, top: i32) -> TabBand {
    let fit = tabs_fitting(idx.len(), size.1, top - bottom, ARROW);
    let shown = shown_tabs(first, idx.len(), fit);
    let tabs = idx[shown.clone()].iter().enumerate()
        .map(|(n, &i)| (i, (x, top - (n as i32 + 1) * size.1, size.0, size.1))).collect();
    let half = size.0 / 2;
    let arrows = fit.map(|_| ((x, bottom, half, ARROW), (x + half, bottom, size.0 - half, ARROW)));
    TabBand { tabs, arrows, first: shown.start, fit, vertical: true, reversed: false }
}

/// A row of tabs `size` going right from `left` at `y`, the arrows at its
/// right end, within `left..right`.
fn tab_row(idx: &[usize], first: usize, size: (i32, i32), y: i32, left: i32, right: i32) -> TabBand {
    let fit = tabs_fitting(idx.len(), size.0, right - left, 2 * ARROW);
    let shown = shown_tabs(first, idx.len(), fit);
    let tabs = idx[shown.clone()].iter().enumerate()
        .map(|(n, &i)| (i, (left + n as i32 * size.0, y, size.0, size.1))).collect();
    let arrows = fit.map(|_| ((right - 2 * ARROW, y, ARROW, size.1), (right - ARROW, y, ARROW, size.1)));
    TabBand { tabs, arrows, first: shown.start, fit, vertical: false, reversed: false }
}

/// The status line and the page buttons (previous, next) along the bottom
/// `b` of a page from `l` to `r`, and the height they take: none when the
/// buttons are not shown and no page has a status line. The status line's
/// place stands for both.
fn page_foot(s: &NotebookState, l: i32, r: i32, b: i32) -> (Option<Rect>, Option<(Rect, Rect)>, i32) {
    let (bw, bh) = s.page_button;
    let any_status = s.pages.iter().any(Page::has_status);
    if bw == 0 && !any_status { return (None, None, 0); }
    let row = if any_status { bh.max(DEFAULT_PAGE_BUTTON.1) } else { bh };
    let buttons = (bw != 0).then(|| ((r - MARGIN - 2 * bw - 2, b + MARGIN, bw, bh), (r - MARGIN - bw, b + MARGIN, bw, bh)));
    let taken = if bw != 0 { 2 * bw + 2 + MARGIN } else { 0 };
    (Some((l + MARGIN, b + MARGIN, (r - l - 2 * MARGIN - taken).max(0), row)), buttons, row + 2 * MARGIN)
}

impl Layout {
    /// The layout of notebook state `s` with `style` at size `cx` × `cy`;
    /// `text_w` measures a tab or button text.
    pub fn new(s: &NotebookState, style: u32, cx: i32, cy: i32, text_w: &dyn Fn(&str) -> i32) -> Layout {
        let (mut majors, mut minors) = s.tabs();
        // A size of 0: "the tabs are not to be displayed".
        if s.major_tab == Some((0, 0)) { majors.clear(); }
        if s.minor_tab == Some((0, 0)) { minors.clear(); }
        let tabbed = style & BKS_TABBEDDIALOG != 0;
        let side = major_side(style);
        let widest = |idx: &[usize], min: i32| idx.iter()
            .map(|&i| text_w(&mnemonic_label(&s.pages[i].tab_text).0) + 2 * TAB_TEXT_PAD).max().unwrap_or(0).max(min);
        let major = s.major_tab.unwrap_or((widest(&majors, DEFAULT_MAJOR_TAB.0), DEFAULT_MAJOR_TAB.1));
        let minor = s.minor_tab.unwrap_or((widest(&minors, DEFAULT_MINOR_TAB.0), DEFAULT_MINOR_TAB.1));
        let (mut l, mut b, mut r, mut t) = (MARGIN, MARGIN, cx - MARGIN, cy - MARGIN);
        // Notebook buttons: a row along the bottom, below everything.
        let mut buttons = Vec::with_capacity(s.buttons.len());
        if !s.buttons.is_empty() || (tabbed && style & BKS_BUTTONAREA != 0) {
            let mut x = l;
            for button in &s.buttons {
                let w = (text_w(&button.text) + 2 * BUTTON_PAD).max(BUTTON_MIN_W);
                buttons.push((x, b, w, BUTTON_H));
                x += w + MARGIN;
            }
            b += BUTTON_H + MARGIN;
        }
        // Major tabs: a band along their side, one tab per major page.
        let mut major_band = TabBand::default();
        if !majors.is_empty() {
            match side {
                Side::Right | Side::Left => {
                    let x = if side == Side::Right { r - major.0 } else { l };
                    major_band = tab_column(&majors, s.major_first, major, x, b, t);
                    if side == Side::Right { r -= major.0 } else { l += major.0 }
                }
                Side::Top | Side::Bottom => {
                    let y = if side == Side::Top { t - major.1 } else { b };
                    major_band = tab_row(&majors, s.major_first, major, y, l, r);
                    if tabs_reversed(style) { major_band = major_band.reversed(l, r); }
                    if side == Side::Top { t -= major.1 } else { b += major.1 }
                }
            }
        }
        if tabbed {
            // No minor tabs: pages without a tab of their own (or with a
            // status line) are reached by the page buttons at the page's
            // bottom right, beside the status line ("Page 1 of 3"), as in
            // Warp 4's Settings notebooks (Warpine's reading, unverified).
            let (status, page_buttons, foot) =
                if s.pages.iter().any(|p| p.minor() || p.has_status()) { page_foot(s, l, r, b) } else { (None, None, 0) };
            // The sheet's outline runs below the foot, or below the page.
            let below = foot.max(1);
            let page = (l + 1, b + below, (r - l - 2).max(0), (t - b - below - 1).max(0));
            return Layout { page, major: major_band, minor: TabBand::default(), status,
                            prev_button: page_buttons.map(|p| p.0), next_button: page_buttons.map(|p| p.1), buttons };
        }
        // Minor tabs of the current section: along the bottom (the right
        // for top / bottom major tabs).
        let mut minor_band = TabBand::default();
        if !minors.is_empty() {
            if matches!(side, Side::Right | Side::Left) {
                minor_band = tab_row(&minors, s.minor_first, minor, b, l, r);
                b += minor.1;
            } else {
                minor_band = tab_column(&minors, s.minor_first, minor, r - minor.0, b, t);
                r -= minor.0;
            }
        }
        // Back pages: a few edges on the outer sides of the page.
        let (right, bottom) = back_pages(style);
        if right { r -= BACK_PAGES } else { l += BACK_PAGES }
        if bottom { b += BACK_PAGES } else { t -= BACK_PAGES }
        // Status line and page buttons along the page's bottom.
        let (status, page_buttons, foot) = page_foot(s, l, r, b);
        let below = foot.max(1);
        let page = (l + 1, b + below, (r - l - 2).max(0), (t - b - below - 1).max(0));
        Layout { page, major: major_band, minor: minor_band, status,
                 prev_button: page_buttons.map(|p| p.0), next_button: page_buttons.map(|p| p.1), buttons }
    }

    /// The tab of page `i`, when it is shown.
    fn tab(&self, i: usize) -> Option<Rect> {
        self.major.tabs.iter().chain(&self.minor.tabs).find(|(at, _)| *at == i).map(|&(_, r)| r)
    }

    /// The sheet the page window lies on, whose outline stays outside it:
    /// below the status line, or just below the page without one.
    pub fn sheet(&self) -> Rect {
        let (x, y, cx, cy) = self.page;
        let below = self.status.map_or(1, |(_, _, _, h)| h + 2 * MARGIN);
        (x - 1, y - below, cx + 2, cy + below + 1)
    }

    /// What is under point `(x, y)`.
    pub fn hit(&self, (x, y): (i32, i32)) -> Option<Hit> {
        let inside = |(rx, ry, rcx, rcy): Rect| x >= rx && x < rx + rcx && y >= ry && y < ry + rcy;
        if let Some(&(i, _)) = self.major.tabs.iter().chain(&self.minor.tabs).find(|(_, rc)| inside(*rc)) {
            return Some(Hit::Tab(i));
        }
        for (band, major) in [(&self.major, true), (&self.minor, false)] {
            if let Some((prev, next)) = band.arrows {
                if inside(prev) { return Some(Hit::Scroll { major, forward: false }); }
                if inside(next) { return Some(Hit::Scroll { major, forward: true }); }
            }
        }
        if self.prev_button.is_some_and(inside) { return Some(Hit::Prev); }
        if self.next_button.is_some_and(inside) { return Some(Hit::Next); }
        None
    }
}

/// What a click on a notebook hit: a tab (its page index), the previous /
/// next page button, or a tab scroll arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit { Tab(usize), Prev, Next, Scroll { major: bool, forward: bool } }

impl WindowManager {
    /// Give a new `WC_NOTEBOOK` window its state.
    pub fn build_notebook(&mut self, hwnd: u32) {
        if let Some(w) = self.get_window_mut(hwnd)
            && w.class_name == CLASS_NOTEBOOK && w.notebook.is_none() {
            let mut s = NotebookState::default();
            // An empty notebook has no text to measure.
            (s.laid_out, s.page_area) = ((w.cx, w.cy), Layout::new(&s, w.style, w.cx, w.cy, &|_| 0).page);
            w.notebook = Some(Box::new(s));
        }
    }

    /// Whether `page` may be a page window of notebook `book`: a window, but
    /// not the notebook or one it lies in.
    fn page_window_ok(&self, book: u32, page: u32) -> bool {
        self.is_window(page) && !self.is_same_or_descendant(book, page)
    }

    /// Hide page windows `gone` of notebook `book`, but those a page of it
    /// still shows. Whether the focus was in one, and the notebook is to
    /// take it.
    #[must_use]
    fn hide_page_windows(&mut self, book: u32, gone: impl IntoIterator<Item = u32>) -> bool {
        let mut hidden = Vec::new();
        for h in gone {
            let used = self.get_window(book).and_then(|w| w.notebook.as_ref()).is_some_and(|n| n.pages.iter().any(|p| p.hwnd == h));
            if !used && let Some(w) = self.get_window_mut(h) {
                w.visible = false;
                hidden.push(h);
            }
        }
        self.focus_leaves(book, &hidden)
    }

    /// Whether the focus is in one of `hidden`, page windows of notebook
    /// `book` no longer shown, and the notebook can have it.
    fn focus_leaves(&self, book: u32, hidden: &[u32]) -> bool {
        !hidden.is_empty() && self.inside_one_of(self.focus_hwnd(), hidden) && self.can_take_focus(book)
    }

    /// Whether `hwnd` or a window it lies in is one of `windows`.
    fn inside_one_of(&self, hwnd: u32, windows: &[u32]) -> bool {
        windows.iter().any(|&w| self.is_same_or_descendant(hwnd, w))
    }

    /// The notebook `hwnd` lies in a page window of.
    fn notebook_of_page(&self, hwnd: u32) -> Option<u32> {
        let mut at = hwnd;
        for _ in 0..self.windows().count() {
            let w = self.get_window(at)?;
            if w.parent == at || w.parent == 0 { return None; }
            if let Some(n) = self.get_window(w.parent).and_then(|p| p.notebook.as_ref())
                && n.pages.iter().any(|p| p.hwnd == at) { return Some(w.parent); }
            at = w.parent;
        }
        None
    }
}

impl Loader {
    fn notebook_info(&self, hwnd: u32) -> Option<(u32, i32, i32, NotebookState)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        Some((w.style, w.cx, w.cy, (**w.notebook.as_ref()?).clone()))
    }

    fn update_notebook<R>(&self, hwnd: u32, f: impl FnOnce(&mut NotebookState) -> R) -> Option<R> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.get_window_mut(hwnd)?.notebook.as_deref_mut().map(f)
    }

    fn notebook_layout(&self, hwnd: u32, s: &NotebookState, style: u32, cx: i32, cy: i32) -> Layout {
        let font = Painter::new(self, 0, hwnd).font();
        Layout::new(s, style, cx, cy, &|t| crate::gui::font::text_width(t, font))
    }

    /// What changes where a notebook's parts lie ends here: show the top
    /// page's window (sized to the page when it asks for it;
    /// a page dialog not loaded yet is loaded first), hide the other pages'
    /// windows, bring the current tabs into view, place the notebook
    /// buttons (owned by the top page's window; not shown for a page with
    /// notebook buttons of its own), tell the owner of another page area,
    /// and redraw the notebook. A page turned away has no focus: the
    /// notebook takes it.
    fn notebook_place_pages(&self, hwnd: u32) {
        self.notebook_load_top_dialog(hwnd);
        let Some((style, cx, cy, s)) = self.notebook_info(hwnd) else { return };
        let lay = self.notebook_layout(hwnd, &s, style, cx, cy);
        let (majors, minors) = s.tabs();
        let (cur_major, cur_minor) = s.current_tabs();
        let pos = |idx: &[usize], cur: Option<usize>| cur.and_then(|c| idx.iter().position(|&i| i == c));
        let major_first = pos(&majors, cur_major).map_or(lay.major.first, |p| reveal_tab(lay.major.first, p, lay.major.fit));
        let minor_first = pos(&minors, cur_minor).map_or(lay.minor.first, |p| reveal_tab(lay.minor.first, p, lay.minor.fit));
        let top_hwnd = s.page(s.top).map_or(0, |p| p.hwnd);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let mut away = Vec::new();
        for p in s.pages.iter().filter(|p| p.hwnd != 0) {
            let top = p.id == s.top;
            let Some(w) = wm.get_window_mut(p.hwnd) else { continue };
            let was = (w.cx, w.cy);
            if top && p.style & BKA_AUTOPAGESIZE != 0 {
                (w.x, w.y, w.cx, w.cy) = lay.page;
            }
            let now = (w.cx, w.cy);
            // (Two pages may show the same window.)
            w.visible = p.hwnd == top_hwnd;
            if !w.visible { away.push(p.hwnd); }
            if now != was { wm.post_msg(p.hwnd, WM_SIZE, pack_size(was), pack_size(now)); }
            if top {
                wm.invalidate_window_only(p.hwnd);
            }
        }
        let own_buttons = top_hwnd != 0 && wm.builtin_control_descendants(top_hwnd).iter().any(|&h| {
            wm.get_window(h).is_some_and(|w| w.class_name == "WC_BUTTON" && w.style & BS_PRIMARYSTYLES == BS_NOTEBOOKBUTTON)
        });
        let button_owner = if top_hwnd != 0 && wm.get_window(top_hwnd).is_some() { top_hwnd } else { wm.notify_target(hwnd) };
        for (button, &rect) in s.buttons.iter().zip(&lay.buttons) {
            if let Some(w) = wm.get_window_mut(button.hwnd) {
                (w.x, w.y, w.cx, w.cy) = rect;
                w.owner = button_owner;
                w.visible = !own_buttons;
            }
        }
        let mut moved = false;
        if let Some(n) = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()) {
            n.laid_out = (cx, cy);
            n.major_first = major_first;
            n.minor_first = minor_first;
            moved = std::mem::replace(&mut n.page_area, lay.page) != lay.page;
        }
        if moved { wm.notify_owner(hwnd, BKN_NEWPAGESIZE, hwnd); }
        let takes_focus = wm.focus_leaves(hwnd, &away);
        drop(wm);
        if takes_focus { self.set_focus_window(hwnd); }
        self.repaint_control(hwnd);
    }

    /// Load the top page's dialog when `BKM_SETPAGEINFO` left it for later.
    fn notebook_load_top_dialog(&self, hwnd: u32) {
        let Some((top, dialog)) = self.update_notebook(hwnd, |s| {
            let top = s.top;
            s.page_mut(top).and_then(|p| p.dialog.take()).map(|d| (top, d))
        }).flatten() else { return };
        let dlg = self.notebook_load_dialog(hwnd, dialog);
        self.notebook_give_page(hwnd, top, dlg);
    }

    /// The dialog `dlg` just loaded becomes page `id`'s window; it goes
    /// again when the page went while it was loaded. Whether the page has
    /// it. The window the page had is hidden.
    fn notebook_give_page(&self, hwnd: u32, id: u32, dlg: u32) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let had = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()).and_then(|s| s.page_mut(id))
            .map(|p| std::mem::replace(&mut p.hwnd, dlg));
        let takes_focus = match had {
            Some(had) => wm.hide_page_windows(hwnd, [had]),
            None => {
                if dlg != 0 { wm.destroy_window(dlg); }
                false
            }
        };
        drop(wm);
        if takes_focus { self.set_focus_window(hwnd); }
        had.is_some()
    }

    /// Load page dialog `d` with notebook `hwnd` as parent and owner; its
    /// window (0 when the template cannot be read).
    fn notebook_load_dialog(&self, hwnd: u32, d: PageDialog) -> u32 {
        // The notebook's thread: a page turned to after its owner answered
        // is loaded outside any call.
        let vcpu = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(hwnd).and_then(|w| wm.queue_thread(w.hmq)).unwrap_or(0)
        };
        match d.source {
            DialogSource::Resource { hmod, id } => self.load_dialog(vcpu, hwnd, hwnd, d.proc_addr, hmod, id, self.we_raise(d.params)),
            DialogSource::Template(addr) => self.load_dialog_template(vcpu, hwnd, hwnd, d.proc_addr, addr, self.we_raise(d.params)),
        }
    }

    /// Turn to page `id`: ask the owner `BKN_PAGESELECTEDPENDING` first (an
    /// owner call); the turn itself follows its answer
    /// ([`Self::notebook_turn_answered`]). FALSE for a page that does not exist.
    fn notebook_turn(&self, hwnd: u32, id: u32) -> bool {
        let Some((_, _, _, s)) = self.notebook_info(hwnd) else { return false };
        if s.index(id).is_none() { return false; }
        if s.top != id {
            self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
                control: hwnd, kind: OwnerCallKind::NotebookPending { cur: s.top, new: id },
            });
        }
        true
    }

    /// The owner answered `BKN_PAGESELECTEDPENDING` for a turn from page
    /// `cur` to `new` with `block` (its `PAGESELECTNOTIFY` as it left it;
    /// empty when it was not asked): `ulPageIdNew` 0 keeps the page,
    /// anything else turns to `new` and sends `BKN_PAGESELECTED`.
    pub(super) fn notebook_turn_answered(&self, hwnd: u32, cur: u32, new: u32, block: &[u32]) {
        if block.get(2) == Some(&0) {
            return;
        }
        let Some(turned) = self.update_notebook(hwnd, |s| {
            (s.top == cur && s.index(new).is_some()).then(|| s.turned_to(new)).is_some()
        }) else { return };
        if !turned { return; }
        self.notebook_place_pages(hwnd);
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::NotebookSelected { cur, new },
        });
    }

    /// Read the text at `ptr` (a `PSZ`; 0 = empty) in the notebook's codepage.
    /// The offset of `BOOKPAGEINFO` field `off` (its 32-bit offset) at the
    /// program's width.
    fn bpi(&self, off: u32) -> u64 {
        u64::from(wide_offset(off, BPI_PTRS, self.is_we()))
    }

    /// Answer a `BOOKTEXT` query at `pbt` with `text`.
    fn notebook_text_out(&self, hwnd: u32, text: &str, pbt: u32) -> u32 {
        let cp = self.window_codepage(hwnd);
        let bytes = super::codepage::cp_encode(text, cp);
        if pbt == 0 { return bytes.len() as u32; }
        // The BOOKTEXT at the program's width.
        self.text_query_out((&bytes, cp), 2, pbt).unwrap_or(BOOKERR_INVALID_PARAMETERS)
    }

    /// A message for notebook `hwnd`; `None` when it is not a notebook.
    pub(super) fn notebook_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        // The pointer passing over: nothing to look at the pages for.
        if msg == WM_MOUSEMOVE { return None; }
        let (style, cx, cy, s) = self.notebook_info(hwnd)?;
        let ok = |b: bool| ApiResult::Normal(b as u32);
        let err = ApiResult::Normal(BOOKERR_INVALID_PARAMETERS);
        // Input goes to an open page list, not here.
        if !s.listed.is_empty() && (msg == WM_BUTTON1DOWN || msg == WM_CHAR && mp1 & KC_KEYUP == 0) { self.page_list_closed(hwnd); }
        Some(match msg {
            WM_BUTTON1DOWN => {
                if style & WS_DISABLED != 0 { return Some(ok(false)); }
                self.set_focus_window(hwnd);
                let lay = self.notebook_layout(hwnd, &s, style, cx, cy);
                let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
                let target = match lay.hit(at) {
                    Some(Hit::Tab(i)) => s.pages.get(i).map(|p| p.id),
                    Some(Hit::Prev) => s.index(s.top).and_then(|t| t.checked_sub(1)).map(|i| s.pages[i].id),
                    Some(Hit::Next) => s.index(s.top).and_then(|t| s.pages.get(t + 1)).map(|p| p.id),
                    Some(Hit::Scroll { major, forward }) => {
                        let band = if major { &lay.major } else { &lay.minor };
                        let first = if forward { band.first + 1 } else { band.first.saturating_sub(1) };
                        self.update_notebook(hwnd, |n| if major { n.major_first = first } else { n.minor_first = first });
                        self.repaint_control(hwnd);
                        None
                    }
                    None => None,
                };
                if let Some(id) = target {
                    self.update_notebook(hwnd, |n| if matches!(n.cursor, Cursor::Button { .. }) { n.cursor = Cursor::Tab(0) });
                    self.notebook_turn(hwnd, id);
                }
                ok(true)
            }
            // On a tab or the border of a new notebook: the page list.
            WM_BUTTON2CLICK if style & BKS_TABBEDDIALOG != 0 && style & WS_DISABLED == 0 => {
                let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
                let (x, y, w, h) = self.notebook_layout(hwnd, &s, style, cx, cy).page;
                let on_page = (x..x + w).contains(&at.0) && (y..y + h).contains(&at.1);
                ok(!on_page && self.show_page_list(hwnd, &s, at))
            }
            WM_SYSCOMMAND if let Some(id) = self.listed_page(hwnd, mp1 & 0xFFFF) => ok(self.notebook_turn(hwnd, id)),
            WM_SIZE => {
                self.notebook_place_pages(hwnd);
                ApiResult::Normal(0)
            }
            // Another font: other tabs.
            super::pm_presparam::WM_PRESPARAMCHANGED => {
                self.notebook_place_pages(hwnd);
                ApiResult::Normal(0)
            }
            WM_HELP => {
                let at = s.cursor_tab(style & BKS_TABBEDDIALOG == 0).map_or(s.top, |i| s.pages[i].id);
                self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, BKN_HELP, at);
                ok(true)
            }
            WM_CHAR => {
                // Keys the notebook does not use (Tab, Enter, Esc...) go to its owner.
                let used = self.notebook_char(hwnd, style, &s, mp1, mp2);
                if !used {
                    let owner = self.shared.window_mgr.lock_or_recover().notify_target(hwnd);
                    if owner != 0 && owner != hwnd {
                        self.post_control_message(owner, WM_CHAR, mp1, mp2);
                    }
                }
                ok(used)
            }
            // mp1 = reference page, mp2 = MPFROM2SHORT(style, order).
            BKM_INSERTPAGE => {
                let id = self.update_notebook(hwnd, |s| s.insert(mp1, mp2 as u16, (mp2 >> 16) as u16)).flatten();
                if id.is_some() { self.notebook_place_pages(hwnd); }
                ApiResult::Normal(id.unwrap_or(0))
            }
            // mp1 = page, mp2 = BKA_SINGLE / BKA_TAB / BKA_ALL.
            BKM_DELETEPAGE => {
                let takes_focus = {
                    // Chosen and removed at once: the pages are the program's
                    // other threads' too.
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let removed = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut())
                        .and_then(|s| s.deletion(mp1, mp2 & 0xFFFF).map(|which| s.remove(&which)));
                    let Some(removed) = removed else { return Some(ok(false)) };
                    let takes_focus = wm.hide_page_windows(hwnd, removed.iter().map(|p| p.hwnd));
                    for p in &removed {
                        wm.queue_owner_call(OwnerCall {
                            control: hwnd,
                            kind: OwnerCallKind::NotebookDeleted { page: p.hwnd, data: p.data, bitmap: p.bitmap },
                        });
                    }
                    takes_focus
                };
                if takes_focus { self.set_focus_window(hwnd); }
                self.notebook_place_pages(hwnd);
                ok(true)
            }
            BKM_TURNTOPAGE => ok(self.notebook_turn(hwnd, mp1)),
            // mp2 = MPFROM2SHORT(order, style filter).
            BKM_QUERYPAGEID => s.query_id(mp1, mp2 as u16, (mp2 >> 16) as u16).map_or(err, ApiResult::Normal),
            BKM_QUERYPAGECOUNT => s.count(mp1, mp2 as u16).map_or(err, ApiResult::Normal),
            BKM_QUERYPAGESTYLE => s.page(mp1).map_or(err, |p| ApiResult::Normal(p.style as u32)),
            // The program's value, a WE program's pointer-sized and whole
            // both ways (ADR-0214).
            BKM_QUERYPAGEDATA => s.page(mp1).map_or(err, |p| {
                super::we_exec::note_whole_result(p.data);
                ApiResult::Normal(p.data as u32)
            }),
            BKM_SETPAGEDATA => {
                let data = super::we_exec::message_value(2, mp2);
                ok(self.update_notebook(hwnd, |s| s.page_mut(mp1).map(|p| p.data = data)).flatten().is_some())
            }
            BKM_QUERYPAGEWINDOWHWND => s.page(mp1).map_or(err, |p| ApiResult::Normal(p.hwnd)),
            BKM_SETPAGEWINDOWHWND => {
                let taken = mp2 == 0 || self.shared.window_mgr.lock_or_recover().page_window_ok(hwnd, mp2);
                let set = taken && s.index(mp1).is_some() && self.notebook_set_page_window(hwnd, mp1, mp2);
                if set { self.notebook_place_pages(hwnd); }
                ok(set)
            }
            // A tab's text and bitmap: only of a page with a tab.
            BKM_SETTABTEXT => {
                let Some(text) = self.part_text(hwnd, message_pointer(2, mp2)) else { return Some(ok(false)) };
                let set = self.update_notebook(hwnd, |s| s.page_mut(mp1).filter(|p| p.has_tab()).map(|p| p.tab_text = text))
                    .flatten().is_some();
                if set { self.notebook_place_pages(hwnd); }
                ok(set)
            }
            BKM_QUERYTABTEXT => s.page(mp1).map_or(err, |p| ApiResult::Normal(self.notebook_text_out(hwnd, &p.tab_text, mp2))),
            BKM_SETSTATUSLINETEXT => {
                let Some(text) = self.part_text(hwnd, message_pointer(2, mp2)) else { return Some(ok(false)) };
                let set = self.update_notebook(hwnd, |s| s.page_mut(mp1).filter(|p| p.has_status()).map(|p| p.status = text))
                    .flatten().is_some();
                if set { self.repaint_control(hwnd); }
                ok(set)
            }
            BKM_QUERYSTATUSLINETEXT => s.page(mp1).map_or(err, |p| ApiResult::Normal(self.notebook_text_out(hwnd, &p.status, mp2))),
            BKM_SETTABBITMAP => {
                let set = self.update_notebook(hwnd, |s| s.page_mut(mp1).filter(|p| p.has_tab()).map(|p| p.bitmap = mp2))
                    .flatten().is_some();
                if set { self.repaint_control(hwnd); }
                ok(set)
            }
            BKM_QUERYTABBITMAP => s.page(mp1).map_or(err, |p| ApiResult::Normal(p.bitmap)),
            // mp1 = MPFROM2SHORT(width, height), mp2 = BKA_MAJORTAB / BKA_MINORTAB / BKA_PAGEBUTTON.
            BKM_SETDIMENSIONS => {
                let size = ((mp1 & 0xFFFF) as i32, (mp1 >> 16) as i32);
                // Both 0: not shown.
                let least = if mp2 & 0xFFFF == BKA_PAGEBUTTON { 1 } else { MIN_TAB };
                let fits = |v: i32| (least..=MAX_DIMENSION).contains(&v);
                if size != (0, 0) && !(fits(size.0) && fits(size.1)) {
                    return Some(ok(false));
                }
                let set = self.update_notebook(hwnd, |s| match mp2 & 0xFFFF {
                    BKA_MAJORTAB => { s.major_tab = Some(size); true }
                    BKA_MINORTAB => { s.minor_tab = Some(size); true }
                    BKA_PAGEBUTTON => { s.page_button = size; true }
                    _ => false,
                }).unwrap_or(false);
                if set { self.notebook_place_pages(hwnd); }
                ok(set)
            }
            // mp1 = PRECTL, mp2 = TRUE: notebook → page rectangle, FALSE: page → notebook.
            BKM_CALCPAGERECT => {
                let Some(r) = self.read_rectl_at(super::we_exec::message_pointer(1, mp1)) else { return Some(ok(false)) };
                let lay = self.notebook_layout(hwnd, &s, style, cx, cy);
                let (px, py, pcx, pcy) = lay.page;
                let (dl, db, dr, dt) = (px, py, cx - px - pcx, cy - py - pcy);
                // Any numbers may be in the program's rectangle: one that
                // has no answer is refused.
                let moved = |v: i32, by: i32| if mp2 != 0 { v.checked_add(by) } else { v.checked_sub(by) };
                let (Some(x_left), Some(y_bottom), Some(x_right), Some(y_top)) =
                    (moved(r.x_left, dl), moved(r.y_bottom, db), moved(r.x_right, -dr), moved(r.y_top, -dt)) else {
                    return Some(ok(false));
                };
                let out = super::pm_rect::Rectl { x_left, y_bottom, x_right, y_top };
                ok(self.write_rectl_at(super::we_exec::message_pointer(1, mp1), out))
            }
            // mp1 = colour, mp2 = BKA_* attribute (index or RGB form).
            BKM_SETNOTEBOOKCOLORS => {
                if !(BKA_BACKGROUNDPAGECOLORINDEX..=BKA_FOREGROUNDMINORCOLOR).contains(&mp2) {
                    return Some(ok(false));
                }
                let slot = ((mp2 - 1) / 2) as usize;
                let rgb = if mp2 % 2 == 1 { default_color(mp1) } else { mp1 & 0x00FF_FFFF };
                self.update_notebook(hwnd, |s| s.colors[slot] = Some(rgb));
                self.repaint_control(hwnd);
                ok(true)
            }
            BKM_INVALIDATETABS => ok(self.repaint_control(hwnd)),
            BKM_SETPAGEINFO => ok(self.notebook_set_page_info(hwnd, mp1, mp2)),
            BKM_QUERYPAGEINFO => ok(self.notebook_query_page_info(hwnd, &s, mp1, mp2)),
            // mp1 = page (0: every page), mp2 = RGB colour or BKA_AUTOCOLOR
            // (every page, whatever mp1 is). A tabbed dialog's only.
            BKM_SETTABCOLOR if style & BKS_TABBEDDIALOG == 0 => ok(false),
            BKM_SETTABCOLOR => {
                let color = (mp2 != BKA_AUTOCOLOR).then_some(mp2 & 0x00FF_FFFF);
                let set = self.update_notebook(hwnd, |s| {
                    if mp1 != 0 && color.is_some() { return s.page_mut(mp1).map(|p| p.tab_color = color); }
                    s.auto_colors = color.is_none();
                    s.pages.iter_mut().for_each(|p| p.tab_color = color);
                    Some(())
                }).flatten().is_some();
                if set { self.repaint_control(hwnd); }
                ok(set)
            }
            // mp1 = number of buttons, mp2 = PNOTEBOOKBUTTON array.
            BKM_SETNOTEBOOKBUTTONS => ok(self.notebook_set_buttons(hwnd, mp1, mp2)),
            _ => return None,
        })
    }

    /// Page `id` shows window `new` (0: none) from now on; the one it had is
    /// hidden. Whether there is such a page.
    fn notebook_set_page_window(&self, hwnd: u32, id: u32, new: u32) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(had) = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()).and_then(|s| s.page_mut(id))
            .map(|p| { p.dialog = None; std::mem::replace(&mut p.hwnd, new) }) else { return false };
        let takes_focus = wm.hide_page_windows(hwnd, [had]);
        drop(wm);
        if takes_focus { self.set_focus_window(hwnd); }
        true
    }

    /// `BKM_SETPAGEINFO` (mp1 = page, mp2 = `PBOOKPAGEINFO`): the fields
    /// `fl` names, all or none: a text or bitmap for a tab or status line
    /// the page does not have is refused, as by the message for it alone, and
    /// so is a page window that cannot be one; a page dialog (`BFA_PAGEFROMDLGRES` /
    /// `BFA_PAGEFROMDLGTEMPLATE`) is loaded now or kept for the first turn
    /// to the page, as `bLoadDlg` says. The structure is read at the
    /// program's width, where the program has it; its strings and
    /// its dialog template too.
    fn notebook_set_page_info(&self, hwnd: u32, id: u32, pbpi: u32) -> bool {
        let at = message_pointer(2, pbpi);
        let rd = |o: u32| self.u32_at(at, self.bpi(o));
        // A pointer member, as the word Warpine keeps.
        let ptr = |o: u32| self.ptr_word_at(at, self.bpi(o));
        let (Some(fl), false) = (rd(BPI_FL), at.is_null()) else { return false };
        const TAB: u32 = BFA_MAJORTABBITMAP | BFA_MINORTABBITMAP | BFA_MAJORTABTEXT | BFA_MINORTABTEXT;
        if !self.notebook_info(hwnd).and_then(|(_, _, _, s)| {
            s.page(id).map(|p| (fl & TAB == 0 || p.has_tab()) && (fl & BFA_STATUSLINE == 0 || p.has_status()))
        }).unwrap_or(false) {
            return false;
        }
        let field = |flag: u32, o: u32| if fl & flag != 0 { rd(o) } else { None };
        // A string is read now: followed without a stand-in.
        // The outer None: one that cannot be read or is too long.
        let text = |flag: u32, o: u32| if fl & flag == 0 { Some(None) } else {
            self.ptr_at(at, self.bpi(o)).and_then(|p| self.part_text(hwnd, p)).map(Some)
        };
        // The page's data is the program's value, pointer-sized (ADR-0214).
        let data = if fl & BFA_PAGEDATA == 0 { None } else if self.is_we() {
            at.checked_add(self.bpi(BPI_PAGEDATA)).and_then(|p| self.read_at::<u64>(p))
        } else {
            rd(BPI_PAGEDATA).map(u64::from)
        };
        let page = field(BFA_PAGEFROMHWND, BPI_HWNDPAGE);
        let (Some(status), Some(major), Some(minor)) = (text(BFA_STATUSLINE, BPI_PSZSTATUSLINE), text(BFA_MAJORTABTEXT, BPI_PSZMAJORTAB),
            text(BFA_MINORTABTEXT, BPI_PSZMINORTAB)) else { return false };
        let tab = major.or(minor);
        let bitmap = field(BFA_MAJORTABBITMAP, BPI_HBMMAJORTAB).or_else(|| field(BFA_MINORTABBITMAP, BPI_HBMMINORTAB));
        let source = if fl & BFA_PAGEFROMDLGRES != 0 {
            Some(DialogSource::Resource { hmod: rd(BPI_HMODDLG).unwrap_or(0), id: rd(BPI_IDDLG).unwrap_or(0) })
        } else if fl & BFA_PAGEFROMDLGTEMPLATE != 0 {
            ptr(BPI_PDLGT).filter(|&a| a != 0).map(DialogSource::Template)
        } else {
            None
        };
        let dialog = source.map(|source| PageDialog {
            proc_addr: ptr(BPI_PFNDLGPROC).unwrap_or(0), params: ptr(BPI_CREATEPARAMS).unwrap_or(0), source,
        });
        if let Some(h) = page && h != 0 && !self.shared.window_mgr.lock_or_recover().page_window_ok(hwnd, h) { return false; }
        // bLoadDlg TRUE: the dialog now; FALSE: when the page is turned to.
        let (dialog, loaded) = match dialog {
            Some(d) if rd(BPI_LOADDLG).unwrap_or(0) != 0 => {
                // In place of one still waiting for the page's first turn. One
                // that cannot be loaded changes nothing.
                let waiting = self.update_notebook(hwnd, |s| s.page_mut(id).and_then(|p| p.dialog.take())).flatten();
                let dlg = self.notebook_load_dialog(hwnd, d);
                if dlg == 0 {
                    self.update_notebook(hwnd, |s| if let Some(p) = s.page_mut(id) && p.dialog.is_none() { p.dialog = waiting; });
                    return false;
                }
                (None, Some(dlg))
            }
            other => (other, None),
        };
        if let Some(dlg) = loaded && !self.notebook_give_page(hwnd, id, dlg) { return false; }
        if let Some(h) = page.filter(|_| loaded.is_none()) { self.notebook_set_page_window(hwnd, id, h); }
        let set = self.update_notebook(hwnd, |s| s.page_mut(id).map(|p| {
            if dialog.is_some() { p.dialog = dialog; }
            if let Some(v) = data { p.data = v; }
            if let Some(v) = status { p.status = v; }
            if let Some(v) = tab { p.tab_text = v; }
            if let Some(v) = bitmap { p.bitmap = v; }
        })).flatten().is_some();
        if set { self.notebook_place_pages(hwnd); }
        set
    }

    /// `BKM_SETNOTEBOOKBUTTONS` (`count` `NOTEBOOKBUTTON`s at `array`):
    /// replace the notebook buttons by push buttons of kind
    /// `BS_NOTEBOOKBUTTON` with these texts, ids and styles. FALSE for more
    /// than `MAX_NOTEBOOK_BUTTONS`, an unreadable array, an id that is not
    /// below `BKA_MAXBUTTONID`, or a notebook without a button area (a
    /// tabbed dialog's style). `hImage` is drawn on the button (`paint_button`).
    fn notebook_set_buttons(&self, hwnd: u32, count: u32, array: u32) -> bool {
        const NEEDED: u32 = BKS_TABBEDDIALOG | BKS_BUTTONAREA;
        if self.notebook_info(hwnd).is_none_or(|(style, ..)| style & NEEDED != NEEDED) { return false; }
        let array = message_pointer(2, array);
        if count as usize > MAX_NOTEBOOK_BUTTONS || (count != 0 && array.is_null()) {
            return false;
        }
        // Each at the program's width: a WE program's `pszText` is 8 bytes.
        let we = self.is_we();
        let off = |o: u32| u64::from(wide_offset(o, NOTEBOOK_BUTTON_PTRS, we));
        let mut specs = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Some(at) = array.checked_add(u64::from(i) * off(NOTEBOOK_BUTTON_BYTES)) else { return false };
            let (Some(text), Some(id), Some(image), Some(style)) =
                (self.ptr_at(at, 0), self.u32_at(at, off(4)), self.u32_at(at, off(8)), self.u32_at(at, off(12)))
                else { return false };
            if id >= BKA_MAXBUTTONID {
                return false;
            }
            let Some(text) = self.part_text(hwnd, text) else { return false };
            specs.push((text, id, image, style));
        }
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(hmq) = wm.get_window(hwnd).filter(|w| w.notebook.is_some()).map(|w| w.hmq) else { return false };
            let old = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut())
                .map(|n| std::mem::take(&mut n.buttons)).unwrap_or_default();
            for b in old {
                wm.destroy_window(b.hwnd);
            }
            let mut buttons = Vec::with_capacity(specs.len());
            for (text, id, image, style) in specs {
                let b = wm.create_window("WC_BUTTON".into(), hwnd, hmq);
                if let Some(w) = wm.get_window_mut(b) {
                    w.text = text.clone();
                    w.id = id;
                    w.style = WS_VISIBLE | BS_NOTEBOOKBUTTON | (style & !BS_PRIMARYSTYLES);
                    w.visible = true;
                }
                buttons.push(NotebookButton { hwnd: b, text, image });
            }
            if let Some(n) = wm.get_window_mut(hwnd).and_then(|w| w.notebook.as_deref_mut()) {
                n.buttons = buttons;
            }
        }
        self.notebook_place_pages(hwnd);
        true
    }

    /// `BKM_QUERYPAGEINFO`: fill the fields `fl` names (texts as far as
    /// their `cb*` buffers allow).
    fn notebook_query_page_info(&self, hwnd: u32, s: &NotebookState, id: u32, pbpi: u32) -> bool {
        let Some(p) = s.page(id) else { return false };
        let at = message_pointer(2, pbpi);
        let Some(fl) = (!at.is_null()).then(|| self.u32_at(at, self.bpi(BPI_FL))).flatten() else { return false };
        // The words asked for, all checked before any is written (ADR-0193
        // rule 6): the message is FALSE when one cannot take its value.
        let words: Vec<(u32, u32)> = [
            (BFA_PAGEFROMHWND, BPI_HWNDPAGE, p.hwnd),
            (BFA_MAJORTABBITMAP, BPI_HBMMAJORTAB, p.bitmap), (BFA_MINORTABBITMAP, BPI_HBMMINORTAB, p.bitmap),
        ].into_iter().filter(|&(bit, _, _)| fl & bit != 0).map(|(_, o, v)| (o, v)).collect();
        if !words.iter().all(|&(o, _)| at.checked_add(self.bpi(o)).is_some_and(|p| self.output_ok_at(p, 4))) { return false; }
        // ulPageData is pointer-sized (ADR-0214): 8 bytes in a WE program.
        let data_bytes = if self.is_we() { 8 } else { 4 };
        let data_at = at.checked_add(self.bpi(BPI_PAGEDATA));
        if fl & BFA_PAGEDATA != 0 && !data_at.is_some_and(|p| self.output_ok_at(p, data_bytes)) { return false; }
        let wr = |o: u32, v: u32| {
            // Writable, as checked above.
            let _ = self.put_u32_at(at, self.bpi(o), v);
        };
        let text_into = |cb: u32, psz: u32, text: &str| {
            let (Some(len), Some(buf)) = (self.u32_at(at, self.bpi(cb)), self.ptr_at(at, self.bpi(psz))) else { return };
            if len == 0 || buf.is_null() { return; }
            let cp = self.window_codepage(hwnd);
            let bytes = super::codepage::cp_encode(text, cp);
            // Best effort: a text whose buffer cannot take it is left out,
            // as before (the words above decide the message's answer).
            let _ = self.write_text_out(buf, len as usize, &bytes, cp);
        };
        if let (true, Some(place)) = (fl & BFA_PAGEDATA != 0, data_at) {
            // Writable, as checked above.
            let _ = self.write_bytes_at(place, &p.data.to_le_bytes()[..data_bytes]);
        }
        if fl & BFA_PAGEFROMHWND != 0 { wr(BPI_HWNDPAGE, p.hwnd); }
        if fl & BFA_STATUSLINE != 0 { text_into(BPI_CBSTATUSLINE, BPI_PSZSTATUSLINE, &p.status); }
        if fl & BFA_MAJORTABTEXT != 0 { text_into(BPI_CBMAJORTAB, BPI_PSZMAJORTAB, &p.tab_text); }
        if fl & BFA_MINORTABTEXT != 0 { text_into(BPI_CBMINORTAB, BPI_PSZMINORTAB, &p.tab_text); }
        if fl & BFA_MAJORTABBITMAP != 0 { wr(BPI_HBMMAJORTAB, p.bitmap); }
        if fl & BFA_MINORTABBITMAP != 0 { wr(BPI_HBMMINORTAB, p.bitmap); }
        true
    }

    /// Keys for a notebook (`WM_CHAR (in Notebook Controls)`): whether it
    /// used the key. PageUp and PageDown, also with Alt, turn to the
    /// previous and next page, also while a page has the focus and passes
    /// them on, as it does Alt+Up, which gives the notebook the focus. With the
    /// focus: Home and End turn to the first and last page, Alt+Down goes
    /// into the page, and the selection cursor moves ([`Self::notebook_tab`],
    /// [`Self::notebook_arrow`]) and chooses ([`Self::notebook_choose`]). A
    /// tab's mnemonic turns to its page.
    fn notebook_char(&self, hwnd: u32, style: u32, s: &NotebookState, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        if fs & KC_KEYUP != 0 || style & WS_DISABLED != 0 {
            return false;
        }
        let vk = if fs & KC_VIRTUALKEY != 0 { mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let alt = fs & KC_ALT != 0;
        let focused = self.shared.window_mgr.lock_or_recover().focus_hwnd() == hwnd;
        if !focused && alt && vk == VK_UP {
            let takes = self.shared.window_mgr.lock_or_recover().can_take_focus(hwnd);
            if takes { self.set_focus_window(hwnd); }
            return takes;
        }
        let Some(t) = s.index(s.top) else { return false };
        let page = match vk {
            VK_PAGEUP => Some(t.checked_sub(1)),
            VK_PAGEDOWN => Some(Some(t + 1).filter(|&n| n < s.pages.len())),
            VK_HOME if focused => Some(Some(0)),
            VK_END if focused => Some(s.pages.len().checked_sub(1)),
            _ => None,
        };
        if let Some(target) = page {
            self.set_notebook_cursor(hwnd, Cursor::Tab(0));
            if let Some(i) = target { self.notebook_turn(hwnd, s.pages[i].id); }
            return true;
        }
        if !focused { return false; }
        let minors = style & BKS_TABBEDDIALOG == 0;
        match vk {
            VK_DOWN if alt => return self.notebook_enter_page(s),
            VK_TAB | VK_BACKTAB => return self.notebook_tab(hwnd, s, vk == VK_BACKTAB || fs & KC_SHIFT != 0),
            VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN if !alt => { self.notebook_arrow(hwnd, minors, s, vk); return true; }
            VK_SPACE | VK_NEWLINE | VK_ENTER if !alt => return self.notebook_choose(hwnd, minors, s, vk == VK_SPACE),
            _ => {}
        }
        if fs & (KC_CHAR | KC_CTRL) != KC_CHAR { return false; }
        let Some((super::pm_edit::EditKey::Char(ch), _)) =
            super::pm_edit::key_from_wm_char(mp1 & !KC_ALT, mp2, self.window_codepage(hwnd)) else { return false };
        match s.mnemonic_page(ch, minors) {
            Some(id) => { self.set_notebook_cursor(hwnd, Cursor::Tab(0)); self.notebook_turn(hwnd, id) }
            None => false,
        }
    }

    /// Alt+Up in window `hwnd`, which lies in a page of a notebook, gives the
    /// notebook the focus: for the default procedures, whose owner need not
    /// be the notebook. Whether it did.
    pub(super) fn page_key_to_notebook(&self, hwnd: u32, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        if fs & (KC_KEYUP | KC_VIRTUALKEY | KC_ALT) != KC_VIRTUALKEY | KC_ALT || mp2 >> WM_CHAR_VKEY_SHIFT != VK_UP { return false; }
        let book = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.notebook_of_page(hwnd).filter(|&n| wm.can_take_focus(n))
        };
        if let Some(n) = book { self.set_focus_window(n); }
        book.is_some()
    }

    /// The selection cursor goes to `cursor`.
    fn set_notebook_cursor(&self, hwnd: u32, cursor: Cursor) {
        let moved = self.update_notebook(hwnd, |n| std::mem::replace(&mut n.cursor, cursor) != cursor);
        if moved == Some(true) { self.repaint_control(hwnd); }
    }

    /// Alt+Down: the focus goes into the top page.
    fn notebook_enter_page(&self, s: &NotebookState) -> bool {
        let into = {
            let wm = self.shared.window_mgr.lock_or_recover();
            s.page(s.top).map(|p| p.hwnd).filter(|&h| h != 0 && wm.is_window(h))
                .map(|h| wm.initial_dialog_focus(h, None).unwrap_or(h))
        };
        if let Some(h) = into { self.set_focus_window(h); }
        into.is_some()
    }

    /// Tab or Shift+Tab: the selection cursor goes on from the major tabs to
    /// the minor ones and the page buttons, or back; FALSE past the ends,
    /// where the cursor returns to the current tab for the next time.
    fn notebook_tab(&self, hwnd: u32, s: &NotebookState, backward: bool) -> bool {
        let Some((style, cx, cy, _)) = self.notebook_info(hwnd) else { return false };
        let lay = self.notebook_layout(hwnd, s, style, cx, cy);
        let (major, minor) = s.current_tabs();
        let (_, minors) = s.tabs();
        let mut stops = Vec::with_capacity(3);
        if !lay.major.tabs.is_empty() { stops.push(Cursor::Tab(major.map_or(0, |i| s.pages[i].id))); }
        if !lay.minor.tabs.is_empty()
            && let Some(i) = minor.or(minors.first().copied()) { stops.push(Cursor::Tab(s.pages[i].id)); }
        if lay.next_button.is_some() { stops.push(Cursor::Button { forward: true }); }
        let at = stops.iter().position(|stop| match (s.cursor, *stop) {
            (Cursor::Button { .. }, stop) => matches!(stop, Cursor::Button { .. }),
            (Cursor::Tab(_), Cursor::Tab(id)) => {
                let cursor = s.cursor_tab(style & BKS_TABBEDDIALOG == 0).map(|i| s.pages[i].major());
                cursor == s.page(id).map(Page::major)
            }
            _ => false,
        }).unwrap_or(0);
        let next = if backward { at.checked_sub(1) } else { Some(at + 1) }.and_then(|n| stops.get(n)).copied();
        self.set_notebook_cursor(hwnd, next.unwrap_or(Cursor::Tab(0)));
        next.is_some()
    }

    /// An arrow key: the selection cursor goes to the next or previous tab of
    /// its level, or to the other page button; it stays at the ends.
    fn notebook_arrow(&self, hwnd: u32, minors: bool, s: &NotebookState, vk: u32) {
        let Some((style, cx, cy, _)) = self.notebook_info(hwnd) else { return };
        let lay = self.notebook_layout(hwnd, s, style, cx, cy);
        let forward = match vk {
            VK_DOWN => true,
            VK_RIGHT => !lay.major.reversed,
            VK_LEFT => lay.major.reversed,
            _ => false,
        };
        let Some(at) = s.cursor_tab(minors) else { return self.set_notebook_cursor(hwnd, Cursor::Button { forward }) };
        let (all_major, all_minor) = s.tabs();
        let major = s.pages[at].major();
        let (tabs, band) = if major { (all_major, &lay.major) } else { (all_minor, &lay.minor) };
        let Some(pos) = tabs.iter().position(|&i| i == at) else { return };
        let to = if forward { (pos + 1).min(tabs.len() - 1) } else { pos.saturating_sub(1) };
        let first = reveal_tab(band.first, to, band.fit);
        self.update_notebook(hwnd, |n| {
            n.cursor = Cursor::Tab(s.pages[tabs[to]].id);
            if major { n.major_first = first } else { n.minor_first = first }
        });
        self.repaint_control(hwnd);
    }

    /// Enter or Space: turn to the page of the selection cursor's tab, or as
    /// its page button does. Enter with the cursor on the top page is not
    /// used: it is the default button's in a dialog.
    fn notebook_choose(&self, hwnd: u32, minors: bool, s: &NotebookState, space: bool) -> bool {
        let target = match s.cursor {
            Cursor::Button { forward } => {
                let t = s.index(s.top);
                if forward { t.map(|t| t + 1) } else { t.and_then(|t| t.checked_sub(1)) }
            }
            Cursor::Tab(_) => match s.cursor_tab(minors) {
                Some(i) if s.pages[i].id != s.top => Some(i),
                _ => return space,
            },
        };
        if let Some(p) = target.and_then(|i| s.pages.get(i)) { self.notebook_turn(hwnd, p.id); }
        true
    }

    /// The place of page `page`'s tab content (right and top exclusive) and
    /// the page's style, for its owner to draw; none when the tab is not
    /// shown or has a text or bitmap.
    pub(super) fn notebook_tab_to_draw(&self, hwnd: u32, page: u32) -> Option<((i32, i32, i32, i32), u16)> {
        let (style, cx, cy, s) = self.notebook_info(hwnd)?;
        let i = s.index(page).filter(|&i| s.pages[i].owner_drawn())?;
        let (x, y, w, h) = self.notebook_layout(hwnd, &s, style, cx, cy).tab(i)?;
        let at = (x + TAB_INSET, y + TAB_INSET, x + w - TAB_INSET, y + h - TAB_INSET);
        (at.0 < at.2 && at.1 < at.3).then_some((at, s.pages[i].style))
    }

    /// Paint notebook `hwnd` at `(x, y, cx, cy)` in its frame's surface;
    /// the top page's window paints itself over the page area afterwards.
    pub(super) fn paint_notebook(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32)) {
        let Some((style, _, _, s)) = self.notebook_info(hwnd) else { return };
        if s.laid_out != (cx, cy) {
            // Resized without a WM_SIZE.
            self.update_notebook(hwnd, |n| n.laid_out = (cx, cy));
            self.notebook_place_pages(hwnd);
            return;
        }
        let tabbed = style & BKS_TABBEDDIALOG != 0;
        // How tabs and texts look: an old notebook's styles.
        let look = if tabbed { 0 } else { style };
        let (border, status_color, cursor_color) = {
            use super::pm_presparam::{PP_BORDERCOLOR, PP_FOREGROUNDCOLOR, PP_HILITEBACKGROUNDCOLOR};
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.pres_color(hwnd, PP_BORDERCOLOR, false), wm.pres_color_or(hwnd, PP_FOREGROUNDCOLOR, TEXT_COLOR),
             wm.pres_color_or(hwnd, PP_HILITEBACKGROUNDCOLOR, FOCUS_COLOR))
        };
        let lay = self.notebook_layout(hwnd, &s, style, cx, cy);
        let face = p.bg.unwrap_or_else(|| p.face_color());
        let page_bg = s.colors[0].unwrap_or(PAGE_COLOR);
        let at = |(rx, ry, rcx, rcy): (i32, i32, i32, i32)| (x + rx, y + ry, x + rx + rcx - 1, y + ry + rcy - 1);
        let outline = |r: (i32, i32, i32, i32), light: u32, dark: u32| {
            let (l, b, rr, t) = at(r);
            let (light, dark) = (border.unwrap_or(light), border.unwrap_or(dark));
            p.fill((l, t, rr, t), light);
            p.fill((l, b, l, t), light);
            p.fill((l, b, rr, b), dark);
            p.fill((rr, b, rr, t), dark);
        };
        self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), face, false);
        // Back pages: stacked edges towards their corner (BKS_BACKPAGES*).
        if style & BKS_TABBEDDIALOG == 0 {
            let (px, py, pcx, pcy) = lay.page;
            let (right, bottom) = back_pages(style);
            let (sx, sy) = (if right { 1 } else { -1 }, if bottom { -1 } else { 1 });
            for k in (1..=BACK_PAGES / 2).rev() {
                let d = 2 * k;
                outline((px + sx * d, py + sy * d - lay.status.map_or(0, |st| st.3 + 2 * MARGIN), pcx,
                         pcy + lay.status.map_or(0, |st| st.3 + 2 * MARGIN)), LIGHT_COLOR, EDGE_COLOR);
            }
        }
        // The page (with the status line area below it).
        let sheet = lay.sheet();
        let (sl, sb, sr, st) = at(sheet);
        p.fill((sl, sb, sr, st), page_bg);
        outline(sheet, LIGHT_COLOR, EDGE_COLOR);
        // A spiral binding: loops along the page's edge away from the back
        // pages (BKS_SPIRALBIND; BKS_SOLIDBIND is the plain edge).
        if style & BKS_SPIRALBIND != 0 && style & BKS_TABBEDDIALOG == 0 {
            let (right, _) = back_pages(style);
            let bx = if right { sl } else { sr };
            let mut yy = sb + SPIRAL_STEP / 2;
            while yy + 3 <= st {
                let (x0, x1) = (bx - SPIRAL_W / 2, bx + SPIRAL_W / 2);
                p.fill((x0 + 1, yy + 2, x1 - 1, yy + 2), EDGE_COLOR);
                p.fill((x0 + 1, yy, x1 - 1, yy), EDGE_COLOR);
                p.fill((x0, yy + 1, x0, yy + 1), EDGE_COLOR);
                p.fill((x1, yy + 1, x1, yy + 1), EDGE_COLOR);
                p.fill((x0 + 1, yy + 1, x1 - 1, yy + 1), LIGHT_COLOR);
                yy += SPIRAL_STEP;
            }
        }
        let (cur_major, cur_minor) = s.current_tabs();
        let tab_text = |i: usize, r: (i32, i32, i32, i32), color: u32| {
            let (l, b, rr, t) = at(r);
            // A tab bitmap stands for the text, stretched to the tab.
            let bitmap = s.pages[i].bitmap;
            if bitmap != 0 && self.paint_bitmap_handle(p, (l + 2, b + 2, rr - l - 3, t - b - 3), bitmap, true) {
                return;
            }
            let (text, mark) = mnemonic_label(&s.pages[i].tab_text);
            let text = crate::gui::font::fit_text(&text, r.2 - 2 * TAB_INSET, p.font());
            let w = crate::gui::font::text_width(text, p.font());
            let tx = if look & BKS_TABTEXTCENTER != 0 { l + (rr - l + 1 - w) / 2 }
                     else if look & BKS_TABTEXTRIGHT != 0 { rr - TAB_TEXT_PAD - w }
                     else { l + TAB_TEXT_PAD };
            let ty = b + (r.3 - 16) / 2;
            p.text(tx, ty, text, color);
            if let Some((start, ch)) = mark.and_then(|m| text.char_indices().nth(m)) {
                let x = tx + crate::gui::font::text_width(&text[..start], p.font());
                let w = crate::gui::font::text_width(&text[start..start + ch.len_utf8()], p.font());
                let y = ty + super::MNEMONIC_UNDERLINE_Y;
                p.fill((x, y, x + w - 1, y), color);
            }
        };
        // Tabs: the current one in the page's colour, the others in their
        // own (BKM_SETTABCOLOR) or the notebook's.
        let major_outer = major_side(style);
        let minor_outer = if matches!(major_outer, Side::Right | Side::Left) { Side::Bottom } else { Side::Right };
        let majors = s.tabs().0;
        let auto = |i: usize| s.auto_colors.then(|| majors.iter().position(|&m| m == i)).flatten()
            .map(|n| AUTO_COLORS[n % AUTO_COLORS.len()]);
        let mut owners = Vec::new();
        for (band, current, bg, fg, outer) in [(&lay.major, cur_major, s.colors[1], s.colors[3], major_outer),
                                               (&lay.minor, cur_minor, s.colors[2], s.colors[4], minor_outer)] {
            for &(i, r) in &band.tabs {
                let (l, b, rr, t) = at(r);
                let own = s.pages[i].tab_color.or_else(|| auto(i)).or(bg).unwrap_or(TAB_COLOR);
                if s.pages[i].owner_drawn() { owners.push(OwnerCallKind::NotebookTab { page: s.pages[i].id }); }
                p.fill((l, b, rr, t), if Some(i) == current { page_bg } else { own });
                outline(r, LIGHT_COLOR, EDGE_COLOR);
                // Rounded or polygon tabs: the outer corners cut away.
                for k in 0..TAB_CORNER {
                    let c = tab_corner_cut(look, k);
                    if c == 0 { continue; }
                    let cut = |(x0, y0, x1, y1): (i32, i32, i32, i32), edge: (i32, i32)| {
                        p.fill((x0, y0, x1, y1), face);
                        p.fill((edge.0, edge.1, edge.0, edge.1), EDGE_COLOR);
                    };
                    match outer {
                        Side::Right | Side::Left => {
                            let x = if outer == Side::Right { rr - k } else { l + k };
                            cut((x, t - c + 1, x, t), (x, t - c));
                            cut((x, b, x, b + c - 1), (x, b + c));
                        }
                        Side::Top | Side::Bottom => {
                            let y = if outer == Side::Top { t - k } else { b + k };
                            cut((l, y, l + c - 1, y), (l + c, y));
                            cut((rr - c + 1, y, rr, y), (rr - c, y));
                        }
                    }
                }
                tab_text(i, r, fg.unwrap_or(TEXT_COLOR));
            }
            // Scroll arrows when not all tabs fit.
            if let Some((prev, next)) = band.arrows {
                let labels = if band.vertical { ["^", "v"] } else if band.reversed { [">", "<"] } else { ["<", ">"] };
                for (r, label) in [(prev, labels[0]), (next, labels[1])] {
                    let (l, b, rr, t) = at(r);
                    p.fill((l, b, rr, t), face);
                    outline(r, LIGHT_COLOR, EDGE_COLOR);
                    let w = crate::gui::font::text_width(label, p.font());
                    p.text(l + (rr - l + 1 - w) / 2, b + (r.3 - 16) / 2, label, TEXT_COLOR);
                }
            }
        }
        // Status line and page buttons.
        if let (Some(st), Some(top)) = (lay.status, s.page(s.top))
            && top.has_status() {
            let (l, b, rr, _) = at(st);
            // "Only the text that fits in the status area is displayed."
            let text = crate::gui::font::fit_text(&top.status, st.2, p.font());
            let w = crate::gui::font::text_width(text, p.font());
            let tx = if look & BKS_STATUSTEXTCENTER != 0 { l + (rr - l + 1 - w) / 2 }
                     else if look & BKS_STATUSTEXTRIGHT != 0 { rr - w } else { l };
            p.text(tx, b + (st.3 - 16) / 2, text, status_color);
        }
        for (button, label) in [(lay.prev_button, "<"), (lay.next_button, ">")] {
            let Some(r) = button else { continue };
            let (l, b, rr, t) = at(r);
            p.fill((l, b, rr, t), face);
            outline(r, LIGHT_COLOR, EDGE_COLOR);
            let w = crate::gui::font::text_width(label, p.font());
            p.text(l + (rr - l + 1 - w) / 2, b + (r.3 - 16) / 2, label, TEXT_COLOR);
        }
        // The selection cursor: a line in its tab or page button.
        let focused = self.shared.window_mgr.lock_or_recover().focus_hwnd() == hwnd;
        let cursor = match s.cursor {
            Cursor::Button { forward } => if forward { lay.next_button } else { lay.prev_button },
            Cursor::Tab(_) => s.cursor_tab(!tabbed).and_then(|i| lay.tab(i)),
        };
        if focused && let Some(r) = cursor {
            let (l, b, rr, _) = at(r);
            p.fill((l + 2, b + 2, rr - 2, b + 2), cursor_color);
        }
        // The top page's window paints over the page again.
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // Tabs without text and bitmap: the owner draws them.
        if !owners.is_empty() {
            wm.queue_owner_draws(hwnd, |k| matches!(k, OwnerCallKind::NotebookTab { .. }), owners);
        }
        if let Some(top) = s.page(s.top) && top.hwnd != 0 && wm.get_window(top.hwnd).is_some_and(|w| w.visible) {
            wm.invalidate_window_only(top.hwnd);
        }
        // So do the notebook buttons.
        for b in &s.buttons {
            if wm.get_window(b.hwnd).is_some() {
                wm.invalidate_window_only(b.hwnd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(styles: &[u16]) -> NotebookState {
        let mut s = NotebookState::default();
        for &st in styles {
            s.insert(0, st, BKA_LAST).unwrap();
        }
        s
    }

    fn ids(s: &NotebookState) -> Vec<u32> {
        s.pages.iter().map(|p| p.id).collect()
    }

    #[test]
    fn pages_insert_in_order_and_the_first_is_on_top() {
        let mut s = NotebookState::default();
        let a = s.insert(0, BKA_MAJOR, BKA_LAST).unwrap();
        let c = s.insert(0, 0, BKA_LAST).unwrap();
        let b = s.insert(a, BKA_MINOR, BKA_NEXT).unwrap();
        let z = s.insert(0, BKA_MAJOR, BKA_FIRST).unwrap();
        let y = s.insert(a, 0, BKA_PREV).unwrap();
        assert_eq!(ids(&s), vec![z, y, a, b, c]);
        assert_eq!(s.top, a, "the first page inserted");
        assert_eq!(s.insert(0xDEAD, 0, BKA_NEXT), None, "a bad reference");
        assert_eq!(s.insert(a, 0, 0x4000), None, "a bad order");
        assert!(a >= FIRST_PAGE_ID && ids(&s).iter().all(|&i| i != 0));
    }

    #[test]
    fn page_queries() {
        let s = book(&[BKA_MAJOR, BKA_MINOR, 0, BKA_MAJOR, 0]);
        let p = ids(&s);
        assert_eq!(s.query_id(0, BKA_FIRST, 0), Ok(p[0]));
        assert_eq!(s.query_id(0, BKA_LAST, 0), Ok(p[4]));
        assert_eq!(s.query_id(p[1], BKA_NEXT, 0), Ok(p[2]));
        assert_eq!(s.query_id(p[1], BKA_NEXT, BKA_MAJOR), Ok(p[3]));
        assert_eq!(s.query_id(p[3], BKA_PREV, BKA_MINOR), Ok(p[1]));
        assert_eq!(s.query_id(p[4], BKA_PREV, BKA_MINOR), Ok(0), "none before the major tab");
        assert_eq!(s.query_id(p[1], BKA_NEXT, BKA_MINOR), Ok(0));
        assert_eq!(s.query_id(0, BKA_FIRST, BKA_MINOR), Ok(0));
        assert_eq!(s.query_id(p[4], BKA_NEXT, 0), Ok(0));
        assert_eq!(s.query_id(0, BKA_TOP, 0), Ok(p[0]));
        assert_eq!(s.query_id(0xBAD, BKA_NEXT, 0), Err(()));
        assert_eq!(s.count(0, 0), Some(5));
        assert_eq!((s.count(0, 0x0200), s.count(p[2], 0x0200)), (Some(5), Some(3)));
        assert_eq!((s.count(0, BKA_MAJOR), s.count(p[1], BKA_MAJOR), s.count(p[3], BKA_MAJOR)), (Some(3), Some(2), Some(2)));
        assert_eq!(s.count(0, BKA_MINOR), Some(1), "the page asked about, up to the minor one");
        assert_eq!(s.count(0xBAD, 0), None);
        assert_eq!(NotebookState::default().count(0, 0x0200), Some(0));
    }

    #[test]
    fn deleting_a_tab_takes_its_section() {
        let s = book(&[BKA_MAJOR, BKA_MINOR, 0, BKA_MINOR, 0, BKA_MAJOR, 0]);
        let p = ids(&s);
        assert_eq!(s.deletion(p[0], BKA_TAB), Some(vec![0, 1, 2, 3, 4]), "a major tab: up to the next major");
        assert_eq!(s.deletion(p[1], BKA_TAB), Some(vec![1, 2]), "a minor tab: up to the next tab");
        assert_eq!(s.deletion(p[2], BKA_SINGLE), Some(vec![2]));
        assert_eq!(s.deletion(p[2], BKA_TAB), None, "a page without a tab");
        assert_eq!(s.deletion(0, BKA_ALL).map(|v| v.len()), Some(7));
        assert_eq!(s.deletion(0xBAD, BKA_SINGLE), None);
    }

    #[test]
    fn removing_the_top_page_moves_the_top_on() {
        let mut s = book(&[BKA_MAJOR, 0, 0, 0]);
        let p = ids(&s);
        s.top = p[1];
        let gone = s.remove(&[1, 2]);
        assert_eq!(gone.iter().map(|g| g.id).collect::<Vec<_>>(), vec![p[1], p[2]]);
        assert_eq!(s.top, p[3], "the page after the removed ones");
        s.remove(&[1]);
        assert_eq!(s.top, p[0], "else the one before");
        s.remove(&[0]);
        assert_eq!(s.top, 0, "no pages, no top page");
    }

    #[test]
    fn tabs_of_the_top_section() {
        let mut s = book(&[BKA_MAJOR, BKA_MINOR, 0, BKA_MINOR, BKA_MAJOR, BKA_MINOR]);
        let p = ids(&s);
        s.top = p[2];
        assert_eq!(s.tabs(), (vec![0, 4], vec![1, 3]));
        assert_eq!(s.current_tabs(), (Some(0), Some(1)));
        s.top = p[5];
        assert_eq!(s.tabs(), (vec![0, 4], vec![5]));
        assert_eq!(s.current_tabs(), (Some(4), Some(5)));
    }

    #[test]
    fn back_pages_take_their_corner_and_room() {
        assert_eq!(back_pages(0), (true, true), "bottom right by default");
        assert_eq!(back_pages(BKS_BACKPAGESBL), (false, true));
        assert_eq!(back_pages(BKS_BACKPAGESTR), (true, false));
        assert_eq!(back_pages(BKS_BACKPAGESTL), (false, false));
        let s = book(&[BKA_MAJOR, BKA_MAJOR]);
        let w = |t: &str| 8 * t.len() as i32;
        let br = Layout::new(&s, BKS_MAJORTABRIGHT, 400, 300, &w).page;
        let tl = Layout::new(&s, BKS_BACKPAGESTL | BKS_MAJORTABRIGHT, 400, 300, &w).page;
        assert_eq!(tl.0, br.0 + BACK_PAGES, "room on the left");
        assert_eq!(tl.2, br.2, "the same width");
        assert_eq!(tl.1 + tl.3, br.1 + br.3 - BACK_PAGES, "room on the top");
    }

    #[test]
    fn rounded_and_polygon_tabs_cut_their_outer_corners() {
        assert!((0..TAB_CORNER).all(|k| tab_corner_cut(0, k) == 0), "square by default");
        let poly: Vec<i32> = (0..=TAB_CORNER).map(|k| tab_corner_cut(BKS_POLYGONTABS, k)).collect();
        assert_eq!(poly, vec![5, 4, 3, 2, 1, 0], "a diagonal");
        let round: Vec<i32> = (0..=TAB_CORNER).map(|k| tab_corner_cut(BKS_ROUNDEDTABS, k)).collect();
        assert!(round[0] > 0 && round.windows(2).all(|w| w[0] >= w[1]) && round[TAB_CORNER as usize] == 0,
                "an arc: {round:?}");
        assert!(round[1] < poly[1], "rounder than the diagonal near the edge");
    }

    #[test]
    fn layout_places_tabs_page_and_buttons() {
        let mut s = book(&[BKA_MAJOR | BKA_STATUSTEXTON, BKA_MINOR, BKA_MAJOR]);
        s.top = s.pages[1].id;
        let w = |t: &str| 8 * t.len() as i32;
        let lay = Layout::new(&s, 0, 400, 300, &w);
        // Major tabs down the right, minor tabs along the bottom.
        assert_eq!(lay.major.tabs.len(), 2);
        assert!(lay.major.arrows.is_none() && lay.minor.arrows.is_none(), "everything fits");
        let (mx, my, mcx, mcy) = lay.major.tabs[0].1;
        assert_eq!((mx + mcx, my + mcy), (400 - MARGIN, 300 - MARGIN));
        assert_eq!(lay.major.tabs[1].1.1, my - mcy, "stacked downwards");
        assert_eq!(lay.minor.tabs.len(), 1);
        assert_eq!(lay.minor.tabs[0].1.1, MARGIN);
        let (px, py, pcx, pcy) = lay.page;
        assert!(px + pcx <= mx && py > lay.minor.tabs[0].1.1 + lay.minor.tabs[0].1.3 && py + pcy <= 300);
        assert!(lay.next_button.unwrap().0 > lay.prev_button.unwrap().0);
        assert_eq!(lay.hit((mx + 1, my + 1)), Some(Hit::Tab(0)));
        let (bx, by, _, _) = lay.next_button.unwrap();
        assert_eq!(lay.hit((bx + 1, by + 1)), Some(Hit::Next));
        assert_eq!(lay.hit((px + 5, py + 5)), None);
        // A tabbed dialog: tabs in a row on top, no minor tabs; its minor
        // page is reached by the page buttons below the page, beside the
        // status line.
        let lay = Layout::new(&s, BKS_TABBEDDIALOG, 400, 300, &w);
        assert!(lay.minor.tabs.is_empty());
        let ((nx, ny, _, _), st) = (lay.next_button.unwrap(), lay.status.unwrap());
        assert!(nx > lay.prev_button.unwrap().0 && ny == st.1 && ny < lay.page.1);
        assert_eq!(lay.hit((nx + 1, ny + 1)), Some(Hit::Next));
        let (t0, t1) = (lay.major.tabs[0].1, lay.major.tabs[1].1);
        assert_eq!((t0.1, t1.1), (t1.1, 300 - MARGIN - t0.3));
        assert_eq!(t1.0, t0.0 + t0.2);
        assert_eq!(lay.page.1 + lay.page.3, t0.1 - 1);
        // Major pages alone, no status line: no page buttons.
        let majors = book(&[BKA_MAJOR, BKA_MAJOR]);
        let lay = Layout::new(&majors, BKS_TABBEDDIALOG, 400, 300, &w);
        assert!(lay.next_button.is_none() && lay.status.is_none());
        assert_eq!(lay.page.1, MARGIN + 1);
        // The page window leaves the sheet's outline free on every side.
        for (s, style) in [(&s, 0), (&s, BKS_TABBEDDIALOG), (&majors, BKS_TABBEDDIALOG), (&majors, 0)] {
            let lay = Layout::new(s, style, 400, 300, &w);
            let ((px, py, pcx, pcy), (sx, sy, scx, scy)) = (lay.page, lay.sheet());
            assert!(sx < px && sy < py && sx + scx > px + pcx && sy + scy > py + pcy, "{:?} in {:?}", lay.page, lay.sheet());
            assert!(sy >= MARGIN, "inside the notebook");
        }
    }

    #[test]
    fn tabs_that_do_not_fit_scroll() {
        assert_eq!(tabs_fitting(3, 20, 100, 16), None, "all fit");
        assert_eq!(tabs_fitting(10, 20, 100, 16), Some(4), "room less the arrows");
        assert_eq!(tabs_fitting(10, 200, 100, 16), Some(1), "at least one");
        assert_eq!(shown_tabs(0, 10, None), 0..10);
        assert_eq!(shown_tabs(3, 10, Some(4)), 3..7);
        assert_eq!(shown_tabs(9, 10, Some(4)), 6..10, "kept inside the tabs");
        assert_eq!(reveal_tab(3, 8, Some(4)), 5, "a tab after the range");
        assert_eq!(reveal_tab(3, 1, Some(4)), 1, "a tab before it");
        assert_eq!(reveal_tab(3, 5, Some(4)), 3, "a tab in view");
        assert_eq!(reveal_tab(3, 5, None), 0);
    }

    #[test]
    fn layout_scrolls_a_long_band_and_places_buttons() {
        let mut s = book(&[BKA_MAJOR; 12]);
        s.major_first = 2;
        s.buttons = vec![NotebookButton { hwnd: 1, text: "OK".into(), image: 0 },
                         NotebookButton { hwnd: 2, text: "Cancel".into(), image: 0 }];
        let w = |t: &str| 8 * t.len() as i32;
        let lay = Layout::new(&s, 0, 400, 200, &w);
        // Buttons: a row along the bottom, below the tabs and the page.
        assert_eq!(lay.buttons.len(), 2);
        assert_eq!(lay.buttons[0], (MARGIN, MARGIN, BUTTON_MIN_W, BUTTON_H));
        assert_eq!(lay.buttons[1].0, MARGIN + BUTTON_MIN_W + MARGIN);
        let above = MARGIN + BUTTON_H + MARGIN;
        // Major tabs on the right: 12 × 22 pels do not fit in 200.
        let fit = lay.major.fit.expect("arrows");
        assert_eq!(fit, ((200 - MARGIN - above - ARROW) / DEFAULT_MAJOR_TAB.1) as usize);
        assert_eq!(lay.major.tabs.len(), fit);
        assert_eq!(lay.major.first, 2);
        assert_eq!(lay.major.tabs[0].0, 2, "the band starts at the third tab");
        let (prev, next) = lay.major.arrows.unwrap();
        assert_eq!(prev.1, above, "arrows at the band's foot");
        assert!(lay.major.vertical);
        assert_eq!(lay.hit((prev.0 + 1, prev.1 + 1)), Some(Hit::Scroll { major: true, forward: false }));
        assert_eq!(lay.hit((next.0 + 1, next.1 + 1)), Some(Hit::Scroll { major: true, forward: true }));
        assert!(lay.major.tabs.iter().all(|(_, r)| r.1 >= prev.1 + ARROW), "tabs above the arrows");
        assert!(lay.page.1 > above, "the page above the buttons");
        // A tabbed dialog: a row, arrows at its right end.
        let lay = Layout::new(&s, BKS_TABBEDDIALOG, 300, 200, &w);
        let (prev, next) = lay.major.arrows.unwrap();
        assert!(!lay.major.vertical);
        assert_eq!((next.0 + next.2, prev.0 + ARROW), (300 - MARGIN, next.0));
        assert!(lay.major.tabs.iter().all(|(_, r)| r.0 + r.2 <= prev.0));
    }

    struct Fx {
        loader: Loader,
        hmq: u32,
        client: u32,
        nb: u32,
    }

    /// What the tests look at of a window.
    struct Win {
        class_name: String, parent: u32, owner: u32, pfn_wp: u32, text: String, visible: bool,
        x: i32, y: i32, cx: i32, cy: i32, id: u32, style: u32,
    }

    /// Scratch guest memory.
    const BUF: u32 = 0x3000;

    /// A 380 × 250 notebook of `style` in a client whose procedure is at
    /// 0x5000 (so owner calls are made).
    fn fixture(style: u32) -> Fx {
        let loader = Loader::new_mock();
        let (hmq, client, nb) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for h in [frame, client] {
                let w = wm.get_window_mut(h).unwrap();
                (w.cx, w.cy, w.visible) = (400, 300, true);
            }
            wm.get_window_mut(client).unwrap().pfn_wp = 0x5000;
            let nb = wm.create_window(CLASS_NOTEBOOK.into(), client, hmq);
            let w = wm.get_window_mut(nb).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.id, w.owner, w.visible) =
                (8, 8, 380, 250, WS_VISIBLE | style, 1, client, true);
            wm.build_notebook(nb);
            (hmq, client, nb)
        };
        Fx { loader, hmq, client, nb }
    }

    /// How an old notebook's texts and tabs stand, by its styles; one with
    /// `BKS_TABBEDDIALOG` takes no notice of them.
    #[test]
    fn old_styles_place_the_texts_and_shape_the_book() {
        use crate::gui::surface::DrawOp;
        const BKS_STATUSTEXTLEFT: u32 = 0;
        const BKS_TABTEXTLEFT: u32 = 0;
        const BKS_SQUARETABS: u32 = 0;
        const BKS_SOLIDBIND: u32 = 0;
        let show = |style: u32| {
            let fx = fixture(style | BKS_MAJORTABRIGHT);
            let page = fx.insert(BKA_MAJOR | BKA_STATUSTEXTON);
            fx.send(BKM_SETDIMENSIONS, 100 | 24 << 16, BKA_MAJORTAB);
            fx.loader.guest_write_bytes(0x3000, b"Tab\0Line\0").unwrap();
            assert_eq!(fx.send(BKM_SETTABTEXT, page, 0x3000), 1);
            assert_eq!(fx.send(BKM_SETSTATUSLINETEXT, page, 0x3004), 1);
            // Asked for with a BOOKTEXT.
            fx.loader.guest_write::<u32>(0x3040, 0x3060).unwrap();
            fx.loader.guest_write::<u32>(0x3044, 16).unwrap();
            assert_eq!(fx.send(BKM_QUERYSTATUSLINETEXT, page, 0x3040), 4);
            assert_eq!(fx.loader.guest_read_bytes(0x3060, 5).unwrap(), b"Line\0");
            assert_eq!(fx.send(BKM_INVALIDATETABS, 0, 0), 1);
            let texts = fx.loader.painted_texts(fx.nb);
            let x = |t: &str| texts.iter().find(|p| p.2 == t).unwrap().0;
            let boxes = fx.loader.painted(fx.nb).iter().filter(|o| matches!(o, DrawOp::Box { .. })).count();
            (x("Tab"), x("Line"), boxes)
        };
        let plain = show(BKS_TABTEXTLEFT | BKS_STATUSTEXTLEFT | BKS_SQUARETABS | BKS_SOLIDBIND);
        assert_eq!(plain, show(0));
        let (middle, right) = (show(BKS_TABTEXTCENTER | BKS_STATUSTEXTCENTER), show(BKS_TABTEXTRIGHT | BKS_STATUSTEXTRIGHT));
        assert!((plain.0 + right.0 - 2 * middle.0).abs() <= 1 && plain.0 < middle.0, "{plain:?} {middle:?} {right:?}");
        assert!((plain.1 + right.1 - 2 * middle.1).abs() <= 1 && plain.1 < middle.1, "{plain:?} {middle:?} {right:?}");
        for style in [BKS_ROUNDEDTABS, BKS_POLYGONTABS, BKS_SPIRALBIND] {
            let other = show(style);
            assert_eq!((other.0, other.1), (plain.0, plain.1));
            assert!(other.2 > plain.2, "{style:#x}: corners cut, or loops");
        }
        let new = show(BKS_TABBEDDIALOG);
        assert_eq!(show(BKS_TABBEDDIALOG | BKS_TABTEXTRIGHT | BKS_STATUSTEXTRIGHT), new);
    }

    /// `BKM_SETNOTEBOOKCOLORS`: a colour or its index, for each part.
    #[test]
    fn the_program_sets_the_books_colours() {
        use crate::gui::surface::DrawOp;
        const INDEX_RED: u32 = 2;
        let fx = fixture(BKS_MAJORTABRIGHT);
        fx.insert(BKA_MAJOR);
        fx.insert(BKA_MAJOR);
        let filled = |c: u32| fx.loader.painted(fx.nb).iter().any(|o| matches!(o, DrawOp::Box { color, fill: true, .. } if *color == c));
        assert!(!filled(0x0012_3456) && !filled(default_color(INDEX_RED)));
        const BKA_BACKGROUNDPAGECOLOR: u32 = 2;
        const BKA_BACKGROUNDMAJORCOLORINDEX: u32 = 3;
        assert_eq!(fx.send(BKM_SETNOTEBOOKCOLORS, 0x0012_3456, BKA_BACKGROUNDPAGECOLOR), 1);
        assert_eq!(fx.send(BKM_SETNOTEBOOKCOLORS, INDEX_RED, BKA_BACKGROUNDMAJORCOLORINDEX), 1);
        assert!(filled(0x0012_3456) && filled(default_color(INDEX_RED)));
        for part in [0, BKA_FOREGROUNDMINORCOLOR + 1] { assert_eq!(fx.send(BKM_SETNOTEBOOKCOLORS, 0, part), 0); }
    }

    impl Fx {
        fn send(&self, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(self.nb, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        fn insert(&self, style: u16) -> u32 {
            self.send(BKM_INSERTPAGE, 0, (BKA_LAST as u32) << 16 | style as u32)
        }
        fn top(&self) -> u32 { self.send(BKM_QUERYPAGEID, 0, BKA_TOP as u32) }
        fn state(&self) -> NotebookState { self.loader.notebook_info(self.nb).unwrap().3 }
        fn calls(&self) -> Vec<OwnerCallKind> {
            std::mem::take(&mut self.loader.shared.window_mgr.lock_or_recover().owner_calls)
                .into_iter().map(|c| c.kind).collect()
        }
        /// Make the waiting owner calls, answering each with `answer`
        /// (the `PAGESELECTNOTIFY` as the owner leaves it); what was asked.
        fn answer(&self, answer: impl Fn(&[u32]) -> Vec<u32>) -> Vec<OwnerCallKind> {
            let mut asked = Vec::new();
            loop {
                let call = self.loader.shared.window_mgr.lock_or_recover().next_owner_call(self.hmq);
                let Some(call) = call else { break };
                let block = match self.loader.owner_call_setup(&call) {
                    super::super::pm_owner::OwnerSetup::Call { block, .. } => answer(&block),
                    super::super::pm_owner::OwnerSetup::Skip => Vec::new(),
                };
                asked.push(call.kind);
                self.loader.owner_call_finish(&call, 0, 0, &block);
            }
            asked
        }
        fn window(&self, h: u32) -> Win {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(h).unwrap();
            Win { class_name: w.class_name.clone(), parent: w.parent, owner: w.owner, pfn_wp: w.pfn_wp,
                  text: w.text.clone(), visible: w.visible, x: w.x, y: w.y, cx: w.cx, cy: w.cy, id: w.id, style: w.style }
        }
        fn posted(&self) -> Vec<(u32, u32, u32, u32)> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let q = mq.lock_or_recover();
            q.messages.iter().map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
        }
    }

    #[test]
    fn a_turn_asks_the_owner_first_and_may_be_refused() {
        let fx = fixture(0);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        fx.tab_text(a, "One");
        fx.tab_text(b, "Two");
        fx.calls();
        assert_eq!(fx.send(BKM_TURNTOPAGE, b, 0), 1);
        assert_eq!(fx.top(), a, "not turned before the owner answers");
        // The owner refuses: ulPageIdNew = 0.
        let asked = fx.answer(|blk| { assert_eq!(blk, [fx.nb, a, b]); vec![blk[0], blk[1], 0] });
        assert_eq!(asked, vec![OwnerCallKind::NotebookPending { cur: a, new: b }]);
        assert_eq!(fx.top(), a, "refused");
        // The owner agrees: the page turns, BKN_PAGESELECTED follows.
        fx.send(BKM_TURNTOPAGE, b, 0);
        let asked = fx.answer(|blk| blk.to_vec());
        assert_eq!(asked, vec![OwnerCallKind::NotebookPending { cur: a, new: b },
                               OwnerCallKind::NotebookSelected { cur: a, new: b }]);
        assert_eq!(fx.top(), b);
        // Turning to the top page asks nothing; a bad page fails.
        assert_eq!(fx.send(BKM_TURNTOPAGE, b, 0), 1);
        assert!(fx.calls().is_empty());
        assert_eq!(fx.send(BKM_TURNTOPAGE, 0xBAD, 0), 0);
        // An owner that is not asked (no procedure): the turn is made.
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(fx.client).unwrap().pfn_wp = 0;
        fx.send(BKM_TURNTOPAGE, a, 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.top(), a);
    }

    /// Button 2 on a tab or the border lists the pages, and a choice turns
    /// to one as its tab would.
    #[test]
    fn button_2_lists_the_pages_of_a_new_notebook() {
        let click = |fx: &Fx, x: i32, y: i32| fx.send(WM_BUTTON2CLICK, (x as u32 & 0xFFFF) | (y as u32) << 16, 0);
        let old = fixture(0);
        old.insert(BKA_MAJOR);
        let fx = fixture(BKS_TABBEDDIALOG);
        let (tx, rx) = crate::gui::message::create_gui_channel();
        for f in [&old, &fx] { f.loader.shared.window_mgr.lock_or_recover().gui_tx = Some(tx.clone()); }
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        fx.tab_text(a, "One");
        fx.tab_text(b, "Two");
        while rx.try_recv().is_ok() {}
        let popup = || std::iter::from_fn(|| rx.try_recv().ok()).find_map(|m| match m {
            crate::gui::GUIMessage::PopupMenu(r) => Some(r), _ => None });
        assert!(click(&old, 1, 1) == 0 && popup().is_none(), "an old notebook has none");
        let s = fx.state();
        let lay = fx.loader.notebook_layout(fx.nb, &s, BKS_TABBEDDIALOG, 380, 250);
        assert!(click(&fx, lay.page.0 + 5, lay.page.1 + 5) == 0 && popup().is_none(), "not on the page");
        let (_, (tx0, ty, ..)) = lay.major.tabs[1];
        assert_eq!(click(&fx, tx0 + 2, ty + 2), 1);
        let list = popup().expect("the page list");
        assert_eq!(list.owner, fx.nb);
        assert_eq!(list.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        fx.calls();
        assert_eq!(fx.send(WM_SYSCOMMAND, u32::from(list.items[1].id), 0), 1);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.top(), b);
        assert_eq!(fx.send(WM_SYSCOMMAND, 1, 0), 0, "no list is open");
        assert_eq!(fx.top(), b);
        // A command that is none of the list's goes on, and a list closed
        // without a choice takes none later.
        click(&fx, tx0 + 2, ty + 2);
        assert!(fx.loader.notebook_message(fx.nb, WM_SYSCOMMAND, SC_CLOSE, 0).is_none());
        assert!(!fx.state().listed.is_empty());
        fx.send(WM_BUTTON1DOWN, 1, 0);
        assert!(fx.state().listed.is_empty());
    }

    #[test]
    fn a_turn_that_is_out_of_date_is_dropped() {
        let fx = fixture(0);
        let (a, b, c) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        fx.calls();
        fx.loader.notebook_turn_answered(fx.nb, b, c, &[]);
        assert_eq!(fx.top(), a, "the top page is no longer the turn's from page");
        fx.send(BKM_DELETEPAGE, b, BKA_SINGLE);
        fx.calls();
        fx.loader.notebook_turn_answered(fx.nb, a, b, &[]);
        assert_eq!(fx.top(), a, "the page went away meanwhile");
    }

    #[test]
    fn tab_colours_and_bitmaps() {
        let fx = fixture(BKS_TABBEDDIALOG);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        let colors = || { let s = fx.state(); (s.auto_colors, s.pages.iter().map(|p| p.tab_color).collect::<Vec<_>>()) };
        assert_eq!(fx.send(BKM_SETTABCOLOR, a, 0x0012_3456), 1);
        assert_eq!(colors(), (false, vec![Some(0x12_3456), None]));
        assert_eq!(fx.send(BKM_SETTABCOLOR, 0, 0x0065_4321), 1);
        assert_eq!(colors(), (false, vec![Some(0x65_4321); 2]), "page 0: every page");
        assert_eq!(fx.send(BKM_SETTABCOLOR, a, BKA_AUTOCOLOR), 1);
        assert_eq!(colors(), (true, vec![None; 2]), "BKA_AUTOCOLOR: every tab");
        assert_eq!(fx.send(BKM_SETTABCOLOR, b, 0x0012_3456), 1);
        assert_eq!(colors(), (true, vec![None, Some(0x12_3456)]), "one tab apart");
        assert_eq!(fx.send(BKM_SETTABCOLOR, 0xBAD, 0), 0);
        let old = fixture(0);
        let page = old.insert(BKA_MAJOR);
        assert_eq!(old.send(BKM_SETTABCOLOR, page, 0), 0, "a tabbed dialog's only");
        assert_eq!(fx.send(BKM_SETTABBITMAP, a, 0x77), 1);
        assert_eq!(fx.send(BKM_QUERYTABBITMAP, a, 0), 0x77);
    }

    #[test]
    fn notebook_buttons_are_push_buttons_owned_by_the_top_page() {
        let fx = fixture(BKS_TABBEDDIALOG | BKS_BUTTONAREA);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        let (pa, pb) = {
            let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
            (wm.create_window(WindowManager::DIALOG_CLASS.into(), fx.nb, fx.hmq),
             wm.create_window(WindowManager::DIALOG_CLASS.into(), fx.nb, fx.hmq))
        };
        fx.send(BKM_SETPAGEWINDOWHWND, a, pa);
        fx.send(BKM_SETPAGEWINDOWHWND, b, pb);
        // NOTEBOOKBUTTON { pszText, idButton, hImage, flStyle } × 2.
        fx.loader.guest_write_bytes(BUF + 0x100, b"Undo\0Help\0").unwrap();
        for (i, (text, id, style)) in [(BUF + 0x100, 10, 0), (BUF + 0x105, 11, BS_HELP)].into_iter().enumerate() {
            for (o, v) in [(0, text), (4, id), (8, 0), (12, style)] {
                fx.loader.guest_write::<u32>(BUF + 16 * i as u32 + o, v).unwrap();
            }
        }
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, 2, BUF), 1);
        let buttons = fx.state().buttons;
        assert_eq!(buttons.iter().map(|b| b.text.as_str()).collect::<Vec<_>>(), ["Undo", "Help"]);
        let w = fx.window(buttons[1].hwnd);
        assert_eq!((w.class_name.as_str(), w.parent, w.id), ("WC_BUTTON", fx.nb, 11));
        assert_eq!(w.style & BS_PRIMARYSTYLES, BS_NOTEBOOKBUTTON);
        assert!(w.style & BS_HELP != 0 && w.visible);
        assert!(fx.loader.shared.window_mgr.lock_or_recover().is_push_button(buttons[0].hwnd));
        assert_eq!(fx.window(buttons[0].hwnd).owner, pa, "the top page's window");
        let first = fx.window(buttons[0].hwnd);
        assert_eq!((first.x, first.y), (MARGIN, MARGIN), "along the notebook's bottom");
        // A turn hands the buttons to the new top page.
        fx.send(BKM_TURNTOPAGE, b, 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.window(buttons[0].hwnd).owner, pb);
        // Clicking one posts WM_COMMAND to it.
        fx.loader.click_button(buttons[0].hwnd, true);
        assert!(fx.posted().iter().any(|&(h, m, mp1, _)| (h, m, mp1) == (pb, WM_COMMAND, 10)));
        // Replacing them destroys the old ones; bad calls fail.
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, 1, BUF + 16), 1);
        assert!(fx.loader.shared.window_mgr.lock_or_recover().get_window(buttons[0].hwnd).is_none());
        assert_eq!(fx.state().buttons.len(), 1);
        fx.loader.guest_write::<u32>(BUF + 4, BKA_MAXBUTTONID).unwrap();
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, 1, BUF), 0, "an id not below BKA_MAXBUTTONID");
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, MAX_NOTEBOOK_BUTTONS as u32 + 1, BUF), 0);
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, 1, 0), 0);
        assert_eq!(fx.send(BKM_SETNOTEBOOKBUTTONS, 0, 0), 1, "no buttons");
        assert!(fx.state().buttons.is_empty());
        for style in [0, BKS_BUTTONAREA, BKS_TABBEDDIALOG] {
            assert_eq!(fixture(style).send(BKM_SETNOTEBOOKBUTTONS, 0, 0), 0, "{style:#x}: no button area");
        }
    }

    impl Fx {
        fn key(&self, vk: u32, flags: u32) -> u32 {
            self.send(WM_CHAR, KC_VIRTUALKEY | flags, vk << WM_CHAR_VKEY_SHIFT)
        }
        fn char(&self, ch: char) -> u32 { self.send(WM_CHAR, KC_CHAR, ch as u32) }
        fn focus(&self, h: u32) { self.loader.shared.window_mgr.lock_or_recover().put_focus(h); }
        fn focused(&self) -> u32 { self.loader.shared.window_mgr.lock_or_recover().focus_hwnd() }
        /// A turn's calls made: the page on top then.
        fn turned(&self) -> u32 { self.answer(|b| b.to_vec()); self.top() }
        fn tab_text(&self, page: u32, text: &str) {
            self.loader.guest_write_bytes(BUF + 0x200, format!("{text}\0").as_bytes()).unwrap();
            assert_eq!(self.send(BKM_SETTABTEXT, page, BUF + 0x200), 1);
        }
        fn child(&self, class: &str, parent: u32) -> u32 {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(class.into(), parent, self.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.owner, w.visible, w.cx, w.cy) = (parent, true, 20, 20);
            h
        }
        fn sizes_told(&self) -> usize {
            let n = self.posted().iter().filter(|&&(_, m, mp1, mp2)| m == WM_CONTROL && mp1 >> 16 == BKN_NEWPAGESIZE && mp2 == self.nb).count();
            let mq = self.loader.shared.window_mgr.lock_or_recover().get_mq(self.hmq).unwrap();
            mq.lock_or_recover().messages.clear();
            n
        }
    }

    #[test]
    fn the_owner_hears_of_every_other_page_area() {
        let fx = fixture(0);
        fx.sizes_told();
        let a = fx.insert(BKA_MAJOR);
        assert_eq!(fx.sizes_told(), 1, "a tab takes its room");
        let b = fx.insert(BKA_MAJOR);
        assert_eq!(fx.sizes_told(), 0, "the same room");
        fx.tab_text(a, "A rather long text for a tab");
        assert_eq!(fx.sizes_told(), 1, "a wider tab");
        fx.tab_text(b, "Short");
        assert_eq!(fx.sizes_told(), 0);
        fx.send(BKM_SETDIMENSIONS, 40 << 16 | 60, BKA_MAJORTAB);
        assert_eq!(fx.sizes_told(), 1);
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(fx.nb).unwrap().cx = 300;
        fx.send(WM_SIZE, pack_size((380, 250)), pack_size((300, 250)));
        assert_eq!(fx.sizes_told(), 1, "another size");
        fx.send(WM_SIZE, 0, 0);
        assert_eq!(fx.sizes_told(), 0);
        fx.send(BKM_TURNTOPAGE, b, 0);
        assert_eq!((fx.turned(), fx.sizes_told()), (b, 0), "a turn alone moves nothing");
    }

    #[test]
    fn a_size_of_zero_hides_the_part() {
        let fx = fixture(0);
        let (a, _) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MINOR));
        let layout = || fx.loader.notebook_layout(fx.nb, &fx.state(), 0, 380, 250);
        let before = layout();
        for (what, size) in [(BKA_MAJORTAB, 7), (BKA_MINORTAB, 7), (BKA_PAGEBUTTON, 1)] {
            for bad in [size, (size - 1) << 16 | size, size << 16 | (size - 1), 2000 << 16 | size] {
                if (bad >> 16, bad & 0xFFFF) == (0, 0) { continue; }
                assert_eq!(fx.send(BKM_SETDIMENSIONS, bad, what), 0, "{what:#x} {bad:#x}");
            }
            assert_eq!(fx.send(BKM_SETDIMENSIONS, size << 16 | size, what), 1, "{what:#x}");
            assert_eq!(fx.send(BKM_SETDIMENSIONS, 0, what), 1, "{what:#x}");
        }
        let lay = layout();
        assert!(lay.major.tabs.is_empty() && lay.minor.tabs.is_empty() && lay.next_button.is_none() && lay.status.is_none());
        assert!(lay.page.2 > before.page.2 && lay.page.3 > before.page.3, "their room is the page's: {:?} {:?}", before.page, lay.page);
        assert!(lay.sheet().1 < lay.page.1, "an outline still");
        // The keyboard finds no tabs to go over.
        fx.focus(fx.nb);
        assert_eq!(fx.key(VK_TAB, 0), 0);
        fx.key(VK_RIGHT, 0);
        assert_eq!(fx.top(), a);
    }

    #[test]
    fn tabs_lie_where_the_styles_say() {
        let s = book(&[BKA_MAJOR, BKA_MAJOR]);
        let w = |_: &str| 40;
        for (style, side) in [(0, Side::Right), (BKS_BACKPAGESTR, Side::Right), (BKS_BACKPAGESBL, Side::Bottom),
                              (BKS_BACKPAGESTL, Side::Left), (BKS_BACKPAGESBL | BKS_MAJORTABTOP, Side::Top),
                              (BKS_TABBEDDIALOG, Side::Top), (BKS_TABBEDDIALOG | BKS_MAJORTABRIGHT, Side::Top),
                              (BKS_TABBEDDIALOG | BKS_MAJORTABBOTTOM, Side::Bottom)] {
            assert_eq!(major_side(style), side, "{style:#x}");
        }
        let row = |style: u32| {
            let l = Layout::new(&s, style | BKS_TABBEDDIALOG, 400, 300, &w);
            (l.major.tabs[0].1, l.major.tabs[1].1, l.page)
        };
        let ((first, second, page), (r1, r2, _)) = (row(0), row(BKS_BACKPAGESTL));
        assert!(first.0 < second.0 && first.1 >= page.1 + page.3);
        assert!(r1.0 > r2.0 && r1.0 + r1.2 == 400 - MARGIN, "from the right: {r1:?} {r2:?}");
        let (first, second, page) = row(BKS_MAJORTABBOTTOM);
        assert!(first.0 < second.0 && first.1 + first.3 <= page.1, "below the page");
        assert!(row(BKS_MAJORTABBOTTOM | BKS_BACKPAGESBL).0.0 > row(BKS_MAJORTABBOTTOM | BKS_BACKPAGESBL).1.0);
    }

    #[test]
    fn texts_and_bitmaps_need_their_part_of_the_page() {
        let fx = fixture(0);
        let (tab, plain) = (fx.insert(BKA_MAJOR), fx.insert(BKA_STATUSTEXTON));
        fx.loader.guest_write_bytes(BUF + 0x200, b"Text\0").unwrap();
        for (msg, wants_tab) in [(BKM_SETTABTEXT, true), (BKM_SETTABBITMAP, true), (BKM_SETSTATUSLINETEXT, false)] {
            assert_eq!((fx.send(msg, tab, BUF + 0x200), fx.send(msg, plain, BUF + 0x200)), (wants_tab as u32, !wants_tab as u32), "{msg:#x}");
        }
        // BKM_SETPAGEINFO: all or nothing.
        page_info(&fx, BFA_PAGEDATA | BFA_STATUSLINE, false, 0);
        fx.loader.guest_write::<u32>(BUF + 12, 77).unwrap();
        assert_eq!((fx.send(BKM_SETPAGEINFO, tab, BUF), fx.send(BKM_QUERYPAGEDATA, tab, 0)), (0, 0));
        assert_eq!((fx.send(BKM_SETPAGEINFO, plain, BUF), fx.send(BKM_QUERYPAGEDATA, plain, 0)), (1, 77));
    }

    #[test]
    fn a_page_window_is_a_window_that_is_not_around_the_notebook() {
        let fx = fixture(0);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        for bad in [fx.nb, fx.client, 0xBAD] {
            assert_eq!(fx.send(BKM_SETPAGEWINDOWHWND, a, bad), 0, "{bad:#x}");
        }
        let (one, two) = (fx.child("App", fx.nb), fx.child("App", fx.nb));
        let shown = || (fx.window(one).visible, fx.window(two).visible);
        fx.send(BKM_SETPAGEWINDOWHWND, a, one);
        fx.send(BKM_SETPAGEWINDOWHWND, a, two);
        assert_eq!(shown(), (false, true), "the window before is hidden");
        // One window for both pages stays shown over a turn.
        fx.send(BKM_SETPAGEWINDOWHWND, b, two);
        assert_eq!(shown(), (false, true));
        fx.send(BKM_TURNTOPAGE, b, 0);
        assert_eq!((fx.turned(), shown()), (b, (false, true)));
        fx.send(BKM_DELETEPAGE, a, BKA_SINGLE);
        assert_eq!(shown(), (false, true), "still the other page's");
        fx.send(BKM_DELETEPAGE, b, BKA_SINGLE);
        assert_eq!(shown(), (false, false), "a deleted page's window is hidden");
        assert!(fx.loader.shared.window_mgr.lock_or_recover().is_window(two), "but not destroyed");
    }

    #[test]
    fn the_keyboard_moves_a_cursor_and_chooses() {
        let fx = fixture(0);
        let p: Vec<u32> = [BKA_MAJOR, BKA_MINOR, BKA_MINOR, BKA_MAJOR].map(|s| fx.insert(s)).to_vec();
        fx.calls();
        assert_eq!(fx.key(VK_RIGHT, 0), 0, "not without the focus");
        fx.focus(fx.nb);
        let cursor = || fx.state().cursor;
        // Arrows go over the major tabs without turning; Enter turns.
        assert_eq!((fx.key(VK_DOWN, 0), cursor()), (1, Cursor::Tab(p[3])));
        assert_eq!((fx.key(VK_DOWN, 0), cursor()), (1, Cursor::Tab(p[3])), "the last");
        assert_eq!(fx.top(), p[0]);
        assert_eq!((fx.key(VK_NEWLINE, 0), fx.turned()), (1, p[3]));
        assert_eq!(fx.key(VK_NEWLINE, 0), 0, "the top page's: Enter is the dialog's");
        assert_eq!(fx.key(VK_SPACE, 0), 1);
        // Home turns; Tab goes on to the minor tabs, the page buttons, and out.
        assert_eq!((fx.key(VK_HOME, 0), fx.turned()), (1, p[0]));
        assert_eq!((fx.key(VK_TAB, 0), cursor()), (1, Cursor::Tab(p[1])));
        assert_eq!((fx.key(VK_RIGHT, 0), cursor()), (1, Cursor::Tab(p[2])), "the next minor tab");
        assert_eq!((fx.key(VK_TAB, KC_SHIFT), cursor()), (1, Cursor::Tab(p[0])), "back to the major ones");
        assert_eq!((fx.key(VK_TAB, 0), fx.key(VK_TAB, 0), cursor()), (1, 1, Cursor::Button { forward: true }));
        assert_eq!((fx.key(VK_SPACE, 0), fx.turned(), cursor()), (1, p[1], Cursor::Button { forward: true }));
        assert_eq!((fx.key(VK_LEFT, 0), cursor()), (1, Cursor::Button { forward: false }));
        assert_eq!((fx.key(VK_NEWLINE, 0), fx.turned()), (1, p[0]));
        assert_eq!((fx.key(VK_TAB, 0), cursor()), (0, Cursor::Tab(0)), "past the last one");
        assert_eq!(fx.key(VK_BACKTAB, 0), 0, "before the first");
        // Pages: with and without Alt.
        assert_eq!((fx.key(VK_PAGEDOWN, KC_ALT), fx.turned()), (1, p[1]));
        assert_eq!((fx.key(VK_PAGEDOWN, 0), fx.turned(), cursor()), (1, p[2], Cursor::Tab(p[2])));
        assert_eq!((fx.key(VK_PAGEUP, 0), fx.turned()), (1, p[1]));
        assert_eq!((fx.key(VK_END, 0), fx.turned()), (1, p[3]));
        // WM_HELP is told with the cursor's page.
        fx.key(VK_UP, 0);
        fx.sizes_told();
        fx.send(WM_HELP, 0, 0);
        assert!(fx.posted().contains(&(fx.client, WM_CONTROL, BKN_HELP << 16 | 1, p[0])), "{:?}", fx.posted());
    }

    #[test]
    fn a_tabs_mnemonic_turns_to_its_page() {
        let fx = fixture(BKS_TABBEDDIALOG);
        let p: Vec<u32> = (0..3).map(|_| fx.insert(BKA_MAJOR)).collect();
        for (&page, text) in p.iter().zip(["~General", "~View", "~Grid"]) { fx.tab_text(page, text); }
        fx.calls();
        fx.focus(fx.nb);
        assert_eq!((fx.char('g'), fx.turned()), (1, p[2]), "the next one after the top page");
        assert_eq!((fx.char('G'), fx.turned()), (1, p[0]));
        assert_eq!((fx.char('v'), fx.turned()), (1, p[1]));
        assert_eq!(fx.char('x'), 0);
    }

    #[test]
    fn the_focus_goes_into_the_page_and_back() {
        let fx = fixture(0);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR));
        let dlg = fx.child(WindowManager::DIALOG_CLASS, fx.nb);
        let field = fx.child("WC_ENTRYFIELD", dlg);
        fx.send(BKM_SETPAGEWINDOWHWND, a, dlg);
        fx.calls();
        fx.focus(fx.nb);
        assert_eq!((fx.key(VK_DOWN, KC_ALT), fx.focused()), (1, field));
        // The page's dialog passes the keys it does not use on.
        assert_eq!(fx.key(VK_RIGHT, 0), 0, "not a page's arrow");
        assert_eq!((fx.key(VK_UP, KC_ALT), fx.focused()), (1, fx.nb));
        fx.focus(field);
        assert!(fx.loader.page_key_to_notebook(dlg, KC_VIRTUALKEY | KC_ALT, VK_UP << WM_CHAR_VKEY_SHIFT));
        assert_eq!(fx.focused(), fx.nb, "a page the notebook does not own");
        assert!(!fx.loader.page_key_to_notebook(fx.client, KC_VIRTUALKEY | KC_ALT, VK_UP << WM_CHAR_VKEY_SHIFT));
        // A page turned away has no focus.
        fx.focus(field);
        assert_eq!((fx.key(VK_PAGEDOWN, 0), fx.turned(), fx.focused()), (1, b, fx.nb));
        // Nor has one that is taken from its page, or whose page goes.
        fx.send(BKM_TURNTOPAGE, a, 0);
        fx.turned();
        fx.focus(field);
        let other = fx.child(WindowManager::DIALOG_CLASS, fx.nb);
        assert_eq!((fx.send(BKM_SETPAGEWINDOWHWND, a, other), fx.focused()), (1, fx.nb));
        fx.focus(other);
        assert_eq!((fx.send(BKM_DELETEPAGE, a, BKA_SINGLE), fx.focused()), (1, fx.nb));
        assert!(!fx.window(other).visible);
    }

    #[test]
    fn a_tab_with_nothing_on_it_is_the_owners_to_draw() {
        let fx = fixture(BKS_TABBEDDIALOG);
        let (a, b) = (fx.insert(BKA_MAJOR), fx.insert(BKA_MAJOR | BKA_STATUSTEXTON));
        fx.tab_text(a, "Text");
        fx.calls();
        let paint = || {
            let p = Painter::new(&fx.loader, 0, fx.nb);
            fx.loader.paint_notebook(&p, fx.nb, (0, 0, 380, 250));
        };
        paint();
        paint();
        assert_eq!(fx.calls(), [OwnerCallKind::NotebookTab { page: b }], "once, and only for the empty tab");
        let call = OwnerCall { control: fx.nb, kind: OwnerCallKind::NotebookTab { page: b } };
        let super::super::pm_owner::OwnerSetup::Call { msg, block, .. } = fx.loader.owner_call_setup(&call) else { panic!("asked") };
        let (_, _, w, h) = fx.loader.notebook_layout(fx.nb, &fx.state(), BKS_TABBEDDIALOG, 380, 250).tab(1).unwrap();
        assert_eq!(msg, WM_DRAWITEM);
        assert_eq!((block[0], block[3]), (fx.nb, (BKA_MAJOR | BKA_STATUSTEXTON) as u32));
        assert_eq!((block[8] - block[6], block[9] - block[7], block[11]), ((w - 2 * TAB_INSET) as u32, (h - 2 * TAB_INSET) as u32, b));
        fx.tab_text(b, "Now");
        assert!(matches!(fx.loader.owner_call_setup(&call), super::super::pm_owner::OwnerSetup::Skip), "a text since");
    }

    /// A WE program's `BOOKPAGEINFO` and `NOTEBOOKBUTTON`s (round
    /// thirty-four): read and written at its layout, 108 and 20 bytes with
    /// pointers of 8 and a pointer-sized `ulPageData` (ADR-0214), where the 32-bit offsets hold other fields; the
    /// structure and its strings below 4 GB and in the reservation area.
    #[test]
    fn a_we_programs_page_info_is_read_at_its_width() {
        use crate::loader::guest_ptr::GuestPtr;
        let fx = fixture(BKS_TABBEDDIALOG | BKS_BUTTONAREA);
        let l = &fx.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let page = fx.insert(BKA_MAJOR | BKA_STATUSTEXTON);
        // (where the structure lies, where its strings do)
        for (info, strings) in [(u64::from(BUF), 0x8000u64), (far, far + 0x2000), (u64::from(BUF), far + 0x3000)] {
            let put = |at: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(at), bytes).unwrap();
            let get = |at: u64, n: usize| l.read_bytes_at(GuestPtr::wide(at), n).unwrap();
            let u32_at = |at: u64| u32::from_le_bytes(get(at, 4).try_into().unwrap());
            put(strings, b"Status here\0");
            put(strings + 0x40, b"A tab\0");
            // cb, fl, bLoadDlg at 0..12; ulPageData 12 (8 bytes),
            // hwndPage 20, pfnPageDlgProc 24, idPageDlg 32, hmodPageDlg 36,
            // pPageDlgCreateParams 40, pdlgtPage 48, cbStatusLine 56,
            // pszStatusLine 60, hbmMajorTab 68, hbmMinorTab 72,
            // cbMajorTab 76, pszMajorTab 80, cbMinorTab 88, pszMinorTab 92,
            // pBidiInfo 100: 108 bytes.
            // The page's data: a pointer into the area, whole.
            let data = far + 0x3F00;
            let mut b = vec![0u8; 108];
            let mut w32 = |o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
            w32(0, 108);
            w32(4, BFA_PAGEDATA | BFA_STATUSLINE | BFA_MAJORTABTEXT | BFA_MAJORTABBITMAP);
            w32(68, 0x77);
            b[12..20].copy_from_slice(&data.to_le_bytes());
            b[60..68].copy_from_slice(&strings.to_le_bytes());
            b[80..88].copy_from_slice(&(strings + 0x40).to_le_bytes());
            put(info, &b);
            let send = |msg: u32| l.with_builtin_mparams(u64::from(page), info, |mp1, mp2| fx.send(msg, mp1, mp2)).unwrap();
            assert_eq!(send(BKM_SETPAGEINFO), 1, "{info:#x} {strings:#x}");
            let st = fx.state();
            let pg = st.page(page).unwrap();
            assert_eq!((pg.data, pg.status.as_str(), pg.tab_text.as_str(), pg.bitmap), (data, "Status here", "A tab", 0x77), "{info:#x}");
            // Asked back: the words at the wide offsets, the texts into
            // the buffers the 8-byte pointers name.
            let mut b = vec![0u8; 108];
            let mut w32 = |o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_le_bytes());
            w32(0, 108);
            w32(4, BFA_PAGEDATA | BFA_STATUSLINE | BFA_MAJORTABTEXT | BFA_MAJORTABBITMAP);
            w32(56, 7);
            w32(76, 32);
            b[60..68].copy_from_slice(&(strings + 0x100).to_le_bytes());
            b[80..88].copy_from_slice(&(strings + 0x140).to_le_bytes());
            put(info, &b);
            put(strings + 0x100, &[0xEE; 16]);
            assert_eq!(send(BKM_QUERYPAGEINFO), 1, "{info:#x}");
            assert_eq!(get(info + 12, 8), data.to_le_bytes(), "ulPageData, whole");
            assert_eq!(u32_at(info + 68), 0x77, "hbmMajorTab");
            assert_eq!(get(strings + 0x100, 8), b"Status\0\xEE", "cut to cbStatusLine");
            assert_eq!(get(strings + 0x140, 6), b"A tab\0");
            assert_eq!(get(info + 60, 8), (strings + 0x100).to_le_bytes(), "the pointers are left as they were");
            // Reset for the next place.
            let fl = BFA_PAGEDATA | BFA_STATUSLINE | BFA_MAJORTABTEXT | BFA_MAJORTABBITMAP;
            put(info, &[108u32.to_le_bytes(), fl.to_le_bytes()].concat());
            put(info + 8, &[0u8; 100]);
            assert_eq!(send(BKM_SETPAGEINFO), 1);
            assert_eq!(fx.state().page(page).unwrap().status, "");
            // Notebook buttons: 20 bytes each, pszText first.
            put(strings + 0x80, b"Apply\0");
            put(strings + 0x90, b"Undo\0");
            let mut two = Vec::new();
            for (text, id) in [(strings + 0x80, 11u32), (strings + 0x90, 12)] {
                two.extend(text.to_le_bytes());
                two.extend([id.to_le_bytes(), 0u32.to_le_bytes(), 0u32.to_le_bytes()].concat());
            }
            put(info, &two);
            assert_eq!(l.with_builtin_mparams(2, info, |mp1, mp2| fx.send(BKM_SETNOTEBOOKBUTTONS, mp1, mp2)), Some(1), "{info:#x}");
            let st = fx.state();
            let texts: Vec<&str> = st.buttons.iter().map(|b| b.text.as_str()).collect();
            assert_eq!(texts, ["Apply", "Undo"]);
            let ids: Vec<u32> = st.buttons.iter().map(|b| fx.window(b.hwnd).id).collect();
            assert_eq!(ids, [11, 12]);
            // A tab text and a status line by their own messages.
            put(strings + 0xA0, b"Second\0");
            assert_eq!(l.with_builtin_mparams(u64::from(page), strings + 0xA0, |mp1, mp2| fx.send(BKM_SETTABTEXT, mp1, mp2)), Some(1));
            assert_eq!(l.with_builtin_mparams(u64::from(page), strings + 0xA0, |mp1, mp2| fx.send(BKM_SETSTATUSLINETEXT, mp1, mp2)), Some(1));
            let st = fx.state();
            assert_eq!((st.page(page).unwrap().tab_text.as_str(), st.page(page).unwrap().status.as_str()), ("Second", "Second"));
        }
    }

    #[test]
    fn a_page_rectangle_out_of_range_is_refused() {
        let fx = fixture(0);
        let rect = |v: [i32; 4]| for (i, v) in v.into_iter().enumerate() { fx.loader.guest_write::<i32>(BUF + 4 * i as u32, v).unwrap(); };
        for corner in [i32::MIN, i32::MAX] {
            for to_page in [0, 1] {
                let r = [corner; 4];
                rect(r);
                assert_eq!(fx.send(BKM_CALCPAGERECT, BUF, to_page), 0, "{corner} {to_page}");
                assert_eq!((0..4).map(|i| fx.loader.guest_read::<i32>(BUF + 4 * i).unwrap()).collect::<Vec<_>>(), r, "left as it was");
            }
        }
        rect([0, 0, 300, 200]);
        assert_eq!(fx.send(BKM_CALCPAGERECT, BUF, 1), 1);
    }

    /// ADR-0214: a page's data is the program's value, pointer-sized in a
    /// WE program. `BKM_SETPAGEDATA` keeps a pointer into the pool's
    /// window, one into the reservation area and a value that is no
    /// address as given; `BKM_QUERYPAGEDATA` and the `DELETENOTIFY` of a
    /// deleted page give it back whole.
    #[test]
    fn a_we_programs_page_data_is_kept_whole() {
        use crate::loader::pm_owner::{OwnerCallKind, OwnerSetup};
        use crate::loader::we_exec::take_whole_result;
        let fx = fixture(0);
        let l = &fx.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let page = fx.insert(BKA_MAJOR);
        for data in [crate::loader::constants::WE_HIGH_BASE + 0x2000, 0x80_0000_3000, 0xFEDC_BA98_7654_3210, 0x1234] {
            assert_eq!(l.with_builtin_message(fx.nb, BKM_SETPAGEDATA, u64::from(page), data, |a, b| fx.send(BKM_SETPAGEDATA, a, b)), Some(1), "{data:#x}");
            assert_eq!(take_whole_result(fx.send(BKM_QUERYPAGEDATA, page, 0)), data);
        }
        assert_eq!(l.with_builtin_message(fx.nb, BKM_SETPAGEDATA, u64::from(page), 0x80_1234_5678, |a, b| fx.send(BKM_SETPAGEDATA, a, b)), Some(1));
        // Only the data is a value: a page id past 32 bits is none.
        assert_eq!(l.with_builtin_message(fx.nb, BKM_SETPAGEDATA, 0xFEDC_BA98_7654_3210, 1, |_, _| ()), None);
        // The page deleted: its DELETENOTIFY of 20 bytes, the data's two
        // words between the page's window and the tab's bitmap.
        fx.calls();
        assert_eq!(fx.send(BKM_DELETEPAGE, page, BKA_SINGLE), 1);
        let calls = std::mem::take(&mut l.shared.window_mgr.lock_or_recover().owner_calls);
        let deleted = calls.iter().find(|c| matches!(c.kind, OwnerCallKind::NotebookDeleted { .. })).expect("BKN_PAGEDELETED");
        assert!(matches!(deleted.kind, OwnerCallKind::NotebookDeleted { data: 0x80_1234_5678, .. }), "{:?}", deleted.kind);
        match l.owner_call_setup(deleted) {
            OwnerSetup::Call { block, .. } => assert_eq!(block, [fx.nb, 0, 0x1234_5678, 0x80, 0]),
            OwnerSetup::Skip => panic!("the notification is made"),
        }
    }

    /// Write a `BOOKPAGEINFO` at `BUF` for a page dialog from `fl`.
    fn page_info(fx: &Fx, fl: u32, load: bool, template: u32) {
        for o in (0..76).step_by(4) { fx.loader.guest_write::<u32>(BUF + o, 0).unwrap(); }
        for (o, v) in [(0, 76), (BPI_FL, fl), (BPI_LOADDLG, load as u32), (BPI_PFNDLGPROC, 0x6000),
                       (BPI_IDDLG, 101), (BPI_CREATEPARAMS, 0x1234), (BPI_PDLGT, template)] {
            fx.loader.guest_write::<u32>(BUF + o, v).unwrap();
        }
    }

    /// Round thirty-four: a WE program's page dialog from a template in
    /// the reservation area is read where it is (it was no page).
    #[test]
    fn a_we_programs_page_dialog_template_lies_in_the_area() {
        use super::super::pm_dialog::tests::ABOUT_DIALOG;
        use crate::loader::guest_ptr::GuestPtr;
        let fx = fixture(0);
        let l = &fx.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        l.write_bytes_at(GuestPtr::wide(far + 0x1000), ABOUT_DIALOG).unwrap();
        let page = fx.insert(BKA_MAJOR | BKA_AUTOPAGESIZE);
        // The BOOKPAGEINFO of 108 bytes there too: bLoadDlg 8,
        // pfnPageDlgProc 24, pdlgtPage 48.
        let mut b = vec![0u8; 108];
        b[0..4].copy_from_slice(&108u32.to_le_bytes());
        b[4..8].copy_from_slice(&BFA_PAGEFROMDLGTEMPLATE.to_le_bytes());
        b[8..12].copy_from_slice(&1u32.to_le_bytes());
        b[24..32].copy_from_slice(&0x6000u64.to_le_bytes());
        b[48..56].copy_from_slice(&(far + 0x1000).to_le_bytes());
        l.write_bytes_at(GuestPtr::wide(far), &b).unwrap();
        assert_eq!(l.with_builtin_mparams(u64::from(page), far, |mp1, mp2| fx.send(BKM_SETPAGEINFO, mp1, mp2)), Some(1));
        let hwnd = fx.send(BKM_QUERYPAGEWINDOWHWND, page, 0);
        assert_ne!(hwnd, 0, "the page's dialog");
        assert_eq!(fx.window(hwnd).text, "About PM Menu/Dialog Test");
    }

    #[test]
    fn page_dialogs_load_at_once_or_on_the_first_turn() {
        use super::super::pm_dialog::tests::ABOUT_DIALOG;
        const TEMPLATE: u32 = 0x0009_0000;
        let fx = fixture(0);
        fx.loader.guest_write_bytes(TEMPLATE, ABOUT_DIALOG).unwrap();
        let (a, b) = (fx.insert(BKA_MAJOR | BKA_AUTOPAGESIZE), fx.insert(BKA_MAJOR));
        // Page a, on top: bLoadDlg TRUE, the dialog now.
        page_info(&fx, BFA_PAGEFROMDLGTEMPLATE, true, TEMPLATE);
        assert_eq!(fx.send(BKM_SETPAGEINFO, a, BUF), 1);
        let pa = fx.send(BKM_QUERYPAGEWINDOWHWND, a, 0);
        // A template that is none fails, and the page keeps its dialog.
        page_info(&fx, BFA_PAGEFROMDLGTEMPLATE, true, 0xFFFF_0000);
        assert_eq!((fx.send(BKM_SETPAGEINFO, a, BUF), fx.send(BKM_QUERYPAGEWINDOWHWND, a, 0)), (0, pa));
        let w = fx.window(pa);
        assert_eq!((w.class_name.as_str(), w.parent, w.owner, w.pfn_wp), (WindowManager::DIALOG_CLASS, fx.nb, fx.nb, 0x6000));
        assert_eq!(w.text, "About PM Menu/Dialog Test");
        assert!(w.visible, "the top page's window is shown");
        let lay = fx.loader.notebook_layout(fx.nb, &fx.state(), 0, 380, 250);
        assert_eq!((w.x, w.y, w.cx, w.cy), lay.page, "BKA_AUTOPAGESIZE");
        assert!(fx.posted().contains(&(pa, WM_INITDLG, 0, 0x1234)), "WM_INITDLG with the creation parameters");
        // Page b: bLoadDlg FALSE, a resource dialog, loaded on the first turn.
        fx.loader.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_DIALOG, 101, TEMPLATE,
                                                            ABOUT_DIALOG.len() as u32);
        page_info(&fx, BFA_PAGEFROMDLGRES, false, 0);
        assert_eq!(fx.send(BKM_SETPAGEINFO, b, BUF), 1);
        assert_eq!(fx.send(BKM_QUERYPAGEWINDOWHWND, b, 0), 0, "not loaded yet");
        fx.send(BKM_TURNTOPAGE, b, 0);
        fx.answer(|blk| blk.to_vec());
        let pb = fx.send(BKM_QUERYPAGEWINDOWHWND, b, 0);
        assert_ne!(pb, 0);
        assert_eq!(fx.window(pb).parent, fx.nb);
        assert!(fx.window(pb).visible && !fx.window(pa).visible);
        // Turning back and forth does not load it again.
        fx.send(BKM_TURNTOPAGE, a, 0);
        fx.answer(|blk| blk.to_vec());
        fx.send(BKM_TURNTOPAGE, b, 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.send(BKM_QUERYPAGEWINDOWHWND, b, 0), pb);
        assert_eq!(fx.send(BKM_SETPAGEINFO, 0xBAD, BUF), 0, "a bad page");
        // A dialog loaded now takes the place of one still waiting.
        let c = fx.insert(BKA_MAJOR);
        page_info(&fx, BFA_PAGEFROMDLGRES, false, 0);
        assert_eq!(fx.send(BKM_SETPAGEINFO, c, BUF), 1);
        page_info(&fx, BFA_PAGEFROMDLGTEMPLATE, true, TEMPLATE);
        assert_eq!(fx.send(BKM_SETPAGEINFO, c, BUF), 1);
        let now = fx.send(BKM_QUERYPAGEWINDOWHWND, c, 0);
        assert_ne!(now, 0);
        fx.send(BKM_TURNTOPAGE, c, 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.send(BKM_QUERYPAGEWINDOWHWND, c, 0), now, "the first dialog is not loaded after all");
    }

    #[test]
    fn arrows_scroll_the_tabs_and_a_turn_brings_its_tab_into_view() {
        let fx = fixture(0);
        let pages: Vec<u32> = (0..14).map(|_| fx.insert(BKA_MAJOR)).collect();
        fx.calls();
        let lay = fx.loader.notebook_layout(fx.nb, &fx.state(), 0, 380, 250);
        let fit = lay.major.fit.expect("14 tabs do not fit 250 pels");
        let (_, next) = lay.major.arrows.unwrap();
        fx.send(WM_BUTTON1DOWN, (next.0 as u32 + 2) | (next.1 as u32 + 2) << 16, 0);
        assert_eq!(fx.state().major_first, 1, "one tab on");
        assert_eq!(fx.top(), pages[0], "no page turned");
        fx.send(BKM_TURNTOPAGE, pages[13], 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.state().major_first, 14 - fit, "the last tab in view");
        fx.send(BKM_TURNTOPAGE, pages[0], 0);
        fx.answer(|blk| blk.to_vec());
        assert_eq!(fx.state().major_first, 0);
    }

    #[test]
    fn arrows_scroll_a_tabbed_dialog_row() {
        let fx = fixture(BKS_TABBEDDIALOG);
        let pages: Vec<u32> = (0..6).map(|_| fx.insert(BKA_MAJOR)).collect();
        fx.calls();
        let lay = fx.loader.notebook_layout(fx.nb, &fx.state(), BKS_TABBEDDIALOG | WS_VISIBLE, 380, 250);
        let (_, next) = lay.major.arrows.expect("arrows");
        for n in 1..=2 {
            fx.send(WM_BUTTON1DOWN, (next.0 as u32 + 2) | (next.1 as u32 + 2) << 16, 0);
            assert_eq!(fx.state().major_first, n);
        }
        assert_eq!(fx.top(), pages[0]);
    }

    #[test]
    fn keys_the_notebook_does_not_use_go_to_its_owner() {
        let fx = fixture(0);
        fx.insert(BKA_MAJOR);
        let tab = KC_VIRTUALKEY;
        assert_eq!(fx.send(WM_CHAR, tab, VK_TAB << WM_CHAR_VKEY_SHIFT), 0);
        assert!(fx.posted().contains(&(fx.client, WM_CHAR, tab, VK_TAB << WM_CHAR_VKEY_SHIFT)));
        assert_eq!(fx.key(VK_END, 0), 0, "End in a page is the page's");
        fx.focus(fx.nb);
        assert_eq!(fx.key(VK_END, 0), 1, "the notebook's with the focus on it");
    }
}
