// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `WC_CONTAINER`: records, field infos and the text, name, detail, tree
//! and icon views (IBM *PM Programming Reference*, "Container Controls";
//! messages, styles and structures from `<pmstddlg.h>`
//! `INCL_WINSTDCNR`).
//!
//! Records and field infos live in guest memory, carved from arenas each
//! container takes from the memory manager ([`RecordHeap`]); the guest's
//! copy is the only one — texts, positions and attributes are read when
//! needed, and only `flRecordAttr`, `ptlIcon` (`CM_ARRANGE`) and edited
//! texts are written back (ADR-0043, ADR-0046). The host keeps the
//! insertion order, each record's parent and the inserted field infos
//! ([`CnrState`]), and accepts only pointers it handed out.
//!
//! Views: `CV_TEXT` (`pszText`), `CV_NAME` (`pszName`), `CV_DETAIL` (one
//! column per visible field info, read at `offStruct` in each record:
//! `CFA_STRING`, `CFA_ULONG`, `CFA_DATE`, `CFA_TIME`, `CFA_BITMAPORICON`),
//! `CV_TREE` (`pszTree`, ADR-0044) and `CV_ICON` (icons at `ptlIcon`,
//! `pszIcon` under them), with `CV_FLOW` for the text and name views, the
//! container title (`CA_CONTAINERTITLE`) and detail column titles
//! (`CA_DETAILSVIEWTITLES`). A `MINIRECORDCORE` container shows `pszIcon`
//! in every view. Pictures (`hptrIcon` / `hbmBitmap` and the mini ones)
//! are drawn in the icon, name and tree views. `CM_FILTER` and direct
//! editing follow ADR-0046. The details view splits into two panes at
//! `pFieldInfoLast` / `xVertSplitbar` ([`detail_panes`]), each scrolling
//! across with its own scroll bar (`CID_HSCROLL`, `CID_RIGHTHSCROLL`), as
//! the icon view does; owners draw items (`CA_OWNERDRAW`, `CFA_OWNER`) by
//! owner calls; the title and column headings can be edited (ADR-0065).
//! Not drawn yet: tree lines.
//!
//! Selection follows `CCS_SINGLESEL` (default) / `CCS_MULTIPLESEL` /
//! `CCS_EXTENDSEL`; the owner gets `WM_CONTROL` `CN_EMPHASIS`
//! (`NOTIFYRECORDEMPHASIS`) and `CN_ENTER` (`NOTIFYRECORDENTER`) through
//! the owner-call queue, `CN_SETFOCUS` / `CN_KILLFOCUS` posted.
//! Unverified (no source): whether `CM_SETRECORDEMPHASIS` sends
//! `CN_EMPHASIS` (Warpine sends it), and whether a record must have all or
//! any of `CM_QUERYRECORDEMPHASIS`'s emphasis bits (Warpine: all).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::constants::*;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_owner::{OwnerCall, OwnerCallKind};
use super::pm_types::WindowManager;
use super::{ApiResult, Loader, MutexExt, Painter};

pub const CLASS_CONTAINER: &str = "WC_CONTAINER";

pub const CM_ALLOCDETAILFIELDINFO: u32 = 0x0330;
pub const CM_ALLOCRECORD: u32 = 0x0331;
pub const CM_ARRANGE: u32 = 0x0332;
pub const CM_FILTER: u32 = 0x0334;
pub const CM_FREEDETAILFIELDINFO: u32 = 0x0335;
pub const CM_FREERECORD: u32 = 0x0336;
pub const CM_INSERTDETAILFIELDINFO: u32 = 0x0338;
pub const CM_INSERTRECORD: u32 = 0x0339;
pub const CM_INVALIDATEDETAILFIELDINFO: u32 = 0x033a;
pub const CM_INVALIDATERECORD: u32 = 0x033b;
/// Sent by a `CA_OWNERPAINTBACKGROUND` container to itself; mp1 = `POWNERBACKGROUND`.
pub const CM_PAINTBACKGROUND: u32 = 0x033c;
pub const CM_QUERYCNRINFO: u32 = 0x033d;
pub const CM_QUERYDETAILFIELDINFO: u32 = 0x033e;
pub const CM_QUERYRECORD: u32 = 0x0340;
pub const CM_QUERYRECORDEMPHASIS: u32 = 0x0341;
pub const CM_QUERYRECORDFROMRECT: u32 = 0x0342;
pub const CM_QUERYRECORDRECT: u32 = 0x0343;
pub const CM_QUERYVIEWPORTRECT: u32 = 0x0344;
pub const CM_REMOVEDETAILFIELDINFO: u32 = 0x0345;
pub const CM_REMOVERECORD: u32 = 0x0346;
pub const CM_SCROLLWINDOW: u32 = 0x0347;
pub const CM_SEARCHSTRING: u32 = 0x0348;
pub const CM_SETCNRINFO: u32 = 0x0349;
pub const CM_SETRECORDEMPHASIS: u32 = 0x034a;
pub const CM_SORTRECORD: u32 = 0x034b;
pub const CM_OPENEDIT: u32 = 0x034c;
pub const CM_CLOSEEDIT: u32 = 0x034d;
pub const CM_COLLAPSETREE: u32 = 0x034e;
pub const CM_EXPANDTREE: u32 = 0x034f;
pub const CM_QUERYRECORDINFO: u32 = 0x0350;
pub const CM_INSERTRECORDARRAY: u32 = 0x0351;

pub const CN_DRAGAFTER: u32 = 101;
pub const CN_DRAGLEAVE: u32 = 102;
pub const CN_DRAGOVER: u32 = 103;
pub const CN_DROP: u32 = 104;
/// Drop help asked over the container (mp2 → a `CNRDRAGINFO`).
pub const CN_DROPHELP: u32 = 105;
pub const CN_ENTER: u32 = 106;
pub const CN_INITDRAG: u32 = 107;
pub const CN_EMPHASIS: u32 = 108;
pub const CN_KILLFOCUS: u32 = 109;
pub const CN_SETFOCUS: u32 = 112;
pub const CN_REALLOCPSZ: u32 = 113;
pub const CN_BEGINEDIT: u32 = 114;
pub const CN_ENDEDIT: u32 = 115;
pub const CN_SCROLL: u32 = 110;
pub const CN_COLLAPSETREE: u32 = 116;
pub const CN_EXPANDTREE: u32 = 117;
pub const CN_GRIDRESIZED: u32 = 137;
/// A lazy drag began over the container (`WM_PICKUP`; mp2 → a
/// `CNRDRAGINIT`, as for `CN_INITDRAG`).
pub const CN_PICKUP: u32 = 135;
/// A lazy drag set was dropped over the container (its `DM_DROP`; mp2 → a
/// `CNRLAZYDRAGINFO`: the `DRAGINFO`, the record or NULL, the container).
pub const CN_DROPNOTIFY: u32 = 136;
/// `CM_ARRANGE`'s patterns on the grid (its mp2; `CMA_TOP` and
/// `CMA_BOTTOM` are others), and a square's marks (`GRIDSQUARE.ulState`).
pub const CMA_LEFT: u32 = 0x0004;
pub const CMA_RIGHT: u32 = 0x0008;
pub const CMA_PERIMETER: u32 = 0x0010;
/// The available grid squares only.
pub const CMA_USER: u32 = 0x0020;
pub const CMA_AVAIL: u32 = 0x0001;
pub const CMA_UNAVAIL: u32 = 0x0002;

pub const CCS_EXTENDSEL: u32 = 0x0000_0001;
pub const CCS_MULTIPLESEL: u32 = 0x0000_0002;
pub const CCS_AUTOPOSITION: u32 = 0x0000_0008;
pub const CCS_READONLY: u32 = 0x0000_0020;
pub const CCS_MINIRECORDCORE: u32 = 0x0000_0040;

pub const CV_TEXT: u32 = 0x0000_0001;
pub const CV_NAME: u32 = 0x0000_0002;
pub const CV_ICON: u32 = 0x0000_0004;
pub const CV_DETAIL: u32 = 0x0000_0008;
pub const CV_FLOW: u32 = 0x0000_0010;
/// With the icon view: icons kept in grid squares (`CM_SNAPTOGRID`).
pub const CV_GRID: u32 = 0x0000_0080;
pub const CV_MINI: u32 = 0x0000_0020;
pub const CV_TREE: u32 = 0x0000_0040;
/// In a `SEARCHSTRING`'s view: only the whole text matches.
pub const CV_EXACTLENGTH: u32 = 0x1000_0000;

pub const CA_CONTAINERTITLE: u32 = 0x0000_0200;
pub const CA_TITLESEPARATOR: u32 = 0x0000_0400;
pub const CA_TITLELEFT: u32 = 0x0000_0800;
pub const CA_TITLERIGHT: u32 = 0x0000_1000;
pub const CA_DETAILSVIEWTITLES: u32 = 0x0000_8000;
pub const CA_DRAWBITMAP: u32 = 0x0002_0000;
pub const CA_DRAWICON: u32 = 0x0004_0000;
pub const CA_OWNERDRAW: u32 = 0x0000_4000;
pub const CA_TITLEREADONLY: u32 = 0x0008_0000;
pub const CA_ORDEREDTARGETEMPH: u32 = 0x0001_0000;
pub const CA_MIXEDTARGETEMPH: u32 = 0x0020_0000;
/// The program paints the background (`CM_PAINTBACKGROUND`).
pub const CA_OWNERPAINTBACKGROUND: u32 = 0x0010_0000;

pub const CFA_RIGHT: u32 = 0x0000_0002;
pub const CFA_CENTER: u32 = 0x0000_0004;
pub const CFA_TOP: u32 = 0x0000_0008;
/// Data in the middle of its row, up and down: the default.
#[cfg(test)]
pub const CFA_VCENTER: u32 = 0x0000_0010;
pub const CFA_BOTTOM: u32 = 0x0000_0020;
pub const CFA_INVISIBLE: u32 = 0x0000_0040;
pub const CFA_BITMAPORICON: u32 = 0x0000_0100;
pub const CFA_SEPARATOR: u32 = 0x0000_0200;
pub const CFA_HORZSEPARATOR: u32 = 0x0000_0400;
pub const CFA_STRING: u32 = 0x0000_0800;
pub const CFA_DATE: u32 = 0x0000_2000;
pub const CFA_TIME: u32 = 0x0000_4000;
pub const CFA_FIREADONLY: u32 = 0x0000_8000;
pub const CFA_OWNER: u32 = 0x0000_1000;
pub const CFA_FITITLEREADONLY: u32 = 0x0001_0000;
pub const CFA_ULONG: u32 = 0x0002_0000;

pub const CRA_SELECTED: u32 = 0x0000_0001;
pub const CRA_TARGET: u32 = 0x0000_0002;
pub const CRA_CURSORED: u32 = 0x0000_0004;
/// The record's object is open (the Workplace Shell sets it while a view
/// is): drawn as a diagonal hatch behind its picture.
pub const CRA_INUSE: u32 = 0x0000_0008;
pub const CRA_FILTERED: u32 = 0x0000_0010;
pub const CRA_RECORDREADONLY: u32 = 0x0000_0040;
/// The record whose pop-up menu is open: a dotted outline.
pub const CRA_SOURCE: u32 = 0x0000_4000;
pub const CRA_DISABLED: u32 = 0x0000_1000;
pub const CRA_EXPANDED: u32 = 0x0000_0080;
pub const CRA_COLLAPSED: u32 = 0x0000_0100;
/// A record in a lazy drag set: the owner sets it on `CN_PICKUP` (PM
/// Reference; how it looks is not described, so it is kept, not drawn).
#[cfg_attr(not(test), allow(dead_code))]
pub const CRA_PICKED: u32 = 0x0000_0200;

/// The id of a container's vertical scroll bar (`<pmstddlg.h>`).
pub const CID_VSCROLL: u32 = 0x7FF9;
/// The direct-editing MLE.
pub const CID_MLE: u32 = 0x7FFA;
/// `CNREDITDATA.id` of a details-view record (the left window when unsplit).
pub const CID_LEFTDVWND: u32 = 0x7FF7;
pub const CID_RIGHTDVWND: u32 = 0x7FF8;
pub const CID_LEFTCOLTITLEWND: u32 = 0x7FF0;
pub const CID_RIGHTCOLTITLEWND: u32 = 0x7FF1;
pub const CID_HSCROLL: u32 = 0x7FF3;
pub const CID_RIGHTHSCROLL: u32 = 0x7FF4;
pub const CID_CNRTITLEWND: u32 = 0x7FF5;

pub const CMA_PARENT: u16 = 0x0001;
pub const CMA_FIRSTCHILD: u16 = 0x0002;
pub const CMA_LASTCHILD: u16 = 0x0004;
pub const CMA_FIRST: u32 = 0x0010;
pub const CMA_LAST: u32 = 0x0020;
pub const CMA_END: u32 = 0x0040;
pub const CMA_PREV: u32 = 0x0080;
pub const CMA_NEXT: u32 = 0x0100;
pub const CMA_VERTICAL: u32 = 0x0400;
pub const CMA_HORIZONTAL: u32 = 0x0200;
pub const CMA_FILTER: u32 = 0x1000;
/// `CM_QUERYRECORDRECT` extents and `CM_QUERYRECORDFROMRECT` searches.
pub const CMA_ICON: u32 = 0x0800;
pub const CMA_TEXT: u32 = 0x1000;
pub const CMA_COMPLETE: u32 = 0x4000;
pub const CMA_ZORDER: u32 = 0x0008;
pub const CMA_WORKSPACE: u16 = 0x0004;
/// `RECORDINSERT.zOrder` on top, the default (only `CMA_BOTTOM` is acted
/// on), and `CM_ARRANGE`'s pattern along the top.
pub const CMA_TOP: u32 = 0x0001;
pub const CMA_BOTTOM: u32 = 0x0002;
pub const CMA_ARRANGEGRID: u32 = 0x0001;
pub const CMA_ARRANGESELECTED: u32 = 0x0002;
pub const CM_ERASERECORD: u32 = 0x0333;
pub const CM_MOVETREE: u32 = 0x0352;
pub const CM_SETGRIDINFO: u32 = 0x0354;
pub const CM_QUERYGRIDINFO: u32 = 0x0355;
pub const CM_SNAPTOGRID: u32 = 0x0356;
pub const CM_SETTEXTVISIBILITY: u32 = 0x0353;
pub const CM_HORZSCROLLSPLITWINDOW: u32 = 0x0337;
pub const CM_QUERYDRAGIMAGE: u32 = 0x033F;
/// The user scrolled to `CNRINFO.cDelta` records from an end: `mp2` a
/// `NOTIFYDELTA`, its `fDelta` one of `CMA_DELTA*`.
pub const CN_QUERYDELTA: u32 = 111;
pub const CMA_DELTATOP: u32 = 0x0001;
pub const CMA_DELTABOT: u32 = 0x0002;
pub const CMA_DELTAHOME: u32 = 0x0004;
pub const CMA_DELTAEND: u32 = 0x0008;
pub const CN_HELP: u32 = 118;
pub const CN_CONTEXTMENU: u32 = 119;
pub const CA_TREELINE: u32 = 0x0040_0000;
use super::pm_input::WM_CONTEXTMENU;
use super::pm_structs::{cnr, narrow_words, wide_offset, widen_words};
/// `CM_ARRANGE`'s standard arrangement.
pub const CMA_ARRANGESTANDARD: u32 = 0;
pub const CMA_FREE: u16 = 0x0001;
/// `CM_REMOVERECORD` / `CM_REMOVEDETAILFIELDINFO`: draw what is left.
pub const CMA_INVALIDATE: u16 = 0x0002;
/// How `CM_INVALIDATERECORD` places the records again: one of these, the
/// second when none is given. (`CMA_ERASE` may come with each; Warpine
/// draws the whole view, so it asks for nothing more.)
pub const CMA_NOREPOSITION: u16 = 0x0001;
pub const CMA_REPOSITION: u16 = 0x0002;
pub const CMA_TEXTCHANGED: u16 = 0x0004;
pub const CMA_WINDOW: u16 = 0x0002;
/// `CM_SETCNRINFO` flags.
pub const CMA_CNRTITLE: u32 = 0x0001;
pub const CMA_DELTA: u32 = 0x0002;
pub const CMA_FLWINDOWATTR: u32 = 0x0004;
pub const CMA_LINESPACING: u32 = 0x0008;
pub const CMA_PFIELDINFOLAST: u32 = 0x0010;
pub const CMA_PSORTRECORD: u32 = 0x0020;
pub const CMA_PTLORIGIN: u32 = 0x0040;
pub const CMA_SLBITMAPORICON: u32 = 0x0080;
pub const CMA_XVERTSPLITBAR: u32 = 0x0100;
pub const CMA_PFIELDINFOOBJECT: u32 = 0x0200;
/// `CM_QUERYDETAILFIELDINFO`'s command for a column's data width in pels;
/// the programming guide has the program name it.
const QUERY_DATA_WIDTH: u32 = 0x0200;
pub const CMA_TREEICON: u32 = 0x0400;
pub const CMA_TREEBITMAP: u32 = 0x0800;
pub const CMA_CXTREEINDENT: u32 = 0x1000;
pub const CMA_CXTREELINE: u32 = 0x2000;
pub const CMA_SLTREEBITMAPORICON: u32 = 0x4000;

/// `CM_FILTER`: the function left no record out.
pub const PMERR_NO_FILTERED_ITEMS: u32 = 0x1f02;
/// `CM_SORTRECORD`: nothing to compare, or the records changed meanwhile.
pub const PMERR_COMPARISON_FAILED: u32 = 0x1f03;
pub const PMERR_RECORD_CURRENTLY_INSERTED: u32 = 0x1f04;
pub const PMERR_FI_CURRENTLY_INSERTED: u32 = 0x1f05;

/// `RECORDCORE` / `MINIRECORDCORE` field offsets and sizes.
pub const RC_ATTR: u32 = 4;
pub const RC_NEXT: u32 = 16;
pub const RC_PTLX: u32 = 8;
pub const RC_PTLY: u32 = 12;
/// How far from the workspace's origin a record's icon is shown, in pels:
/// `ptlIcon` is the program's, which may write any number there, and the
/// icon view adds to it (Warpine's own bound; no work area is so large).
const MAX_ICON_AT: i32 = 1 << 24;
pub const RC_PSZICON: u32 = 20;
pub const RC_HPTRICON: u32 = 24;
pub const RC_HPTRMINIICON: u32 = 28;
pub const RC_HBMBITMAP: u32 = 32;
pub const RC_HBMMINIBITMAP: u32 = 36;
/// `RECORDCORE.pTreeItemDesc` (not in a `MINIRECORDCORE`).
pub const RC_PTREEITEMDESC: u32 = 40;
pub const RC_PSZTEXT: u32 = 44;
pub const RC_PSZNAME: u32 = 48;
pub const RC_PSZTREE: u32 = 52;
pub const RECORDCORE_SIZE: u32 = 56;
pub const MINIRECORDCORE_SIZE: u32 = 28;
/// `FIELDINFO` field offsets and size.
pub const FI_FLDATA: u32 = 4;
pub const FI_FLTITLE: u32 = 8;
pub const FI_TITLE: u32 = 12;
pub const FI_OFFSTRUCT: u32 = 16;
pub const FI_NEXT: u32 = 24;
pub const FI_CXWIDTH: u32 = 28;
pub const FIELDINFO_SIZE: u32 = 32;
/// `CNRINFO` size (its fields are laid out in [`CnrInfo::words`]).
pub const CNRINFO_SIZE: u32 = 92;
pub const CNREDITDATA_SIZE: u32 = 28;
/// `RECORDINSERT` / `FIELDINFOINSERT` / `SEARCHSTRING` /
/// `QUERYRECORDRECT` field offsets.
const RI_ORDER: u32 = 4;
const RI_PARENT: u32 = 8;
const RI_INVALIDATE: u32 = 12;
const RI_ZORDER: u32 = 16;
const RI_COUNT: u32 = 20;
/// The 32-bit words of a `RECORDINSERT` / `FIELDINFOINSERT` /
/// `SEARCHSTRING` / `QUERYRECORDRECT` / `CNREDITDATA` / `QUERYRECFROMRECT`.
const RECORDINSERT_WORDS: usize = 6;
const FIELDINFOINSERT_WORDS: usize = 4;
const SEARCHSTRING_WORDS: usize = 5;
const QUERYRECORDRECT_WORDS: usize = 4;
const CNREDITDATA_WORDS: usize = 7;
const CNRINFO_WORDS: usize = 23;
const TREEMOVE_WORDS: usize = 4;
const FII_ORDER: u32 = 4;
const FII_INVALIDATE: u32 = 8;
const FII_COUNT: u32 = 12;
const SS_PSZ: u32 = 4;
const SS_PREFIX: u32 = 8;
const SS_CASE: u32 = 12;
const SS_VIEW: u32 = 16;
const QRR_RECORD: u32 = 4;
const QRR_RIGHT: u32 = 8;
const QRR_EXTENT: u32 = 12;
const QRFR_RECT: u32 = 4;
const QRFR_SEARCH: u32 = 20;
const CED_RECORD: u32 = 8;
const CED_FIELD: u32 = 12;
const CED_ID: u32 = 24;

/// Bytes of guest memory an arena takes (ADR-0043).
pub const CNR_ARENA_BYTES: u32 = 64 * 1024;
/// Most records and field infos a container holds allocated.
pub const MAX_CNR_ITEMS: usize = 100_000;
/// Most application bytes after a record's core (`cbRecordData`, by the
/// page of `CM_ALLOCRECORD`).
pub const MAX_RECORD_DATA: u32 = 64_000;
/// Most bytes one allocation takes.
const MAX_ALLOC_BYTES: u64 = 16 * 1024 * 1024;

const BORDER: i32 = 1;
const ROW_PAD: i32 = 1;
const CELL_PAD: i32 = 4;
const COLUMN_GAP: i32 = 12;
const LINE_H: i32 = 16;
const BORDER_COLOR: u32 = 0x0080_8080;
const FIELD_COLOR: u32 = 0x00FF_FFFF;
/// Target emphasis: its colour and the insertion line's width.
const TARGET_COLOR: u32 = 0x0000_0000;
const TARGET_LINE: i32 = 2;
const DISABLED_TEXT_COLOR: u32 = 0x0080_8080;
const SEPARATOR_COLOR: u32 = 0x0080_8080;
/// Breadth of the vertical scroll bar.
const SCROLLBAR_W: i32 = 16;
/// The split bar's width, the narrowest pane beside it, and how far a
/// horizontal scroll arrow moves (Warpine's own).
const SPLIT_W: i32 = 4;
const MIN_PANE: i32 = 16;
/// The widest details view, in pels: columns past it start there.
const MAX_DETAIL_WIDTH: i32 = 1 << 24;
const H_LINE: i32 = 16;
/// Tree indentation per level when `cxTreeIndent` is not set.
const TREE_INDENT: i32 = 16;
/// Side of a tree view's expander box.
pub(super) const EXPANDER: i32 = 9;
/// The expander when it is a picture (`TREEITEMDESC`, `CNRINFO`'s
/// expanded / collapsed handles).
const TREE_PICTURE: i32 = 16;
/// The largest grid square (`CM_SETGRIDINFO`).
const MAX_GRID: i32 = 1024;
/// The most grid squares `CM_SETGRIDINFO` / `CM_QUERYGRIDINFO` read or
/// write through `GRIDINFO.pGrid`.
const MAX_GRID_SQUARES: usize = 4096;
/// `GRIDINFO`: cb, cxGrid, cyGrid, sGridRows, sGridCols, cGridSquares, pGrid.
const GI_CX: u32 = 4;
const GI_CY: u32 = 6;
const GI_ROWS: u32 = 8;
const GI_COLS: u32 = 10;
const GI_SQUARES: u32 = 12;
const GI_PGRID: u32 = 16;
/// `GRIDSQUARE`: ulNumber, ulState, rctlSquare.
const GRIDSQUARE_SIZE: u32 = 24;
/// Icon sizes when `slBitmapOrIcon` is 0: `SV_CXICON` and the mini icon
/// (`CV_MINI`, and Warpine's tree-view default).
pub const ICON_SIZE: i32 = 32;
pub const MINI_ICON_SIZE: i32 = 16;
/// The largest icon size taken from `CNRINFO`.
const MAX_ICON_SIZE: i32 = 256;
/// The gap `CM_ARRANGE` leaves around icon-view items (Warpine's own).
const ARRANGE_GAP: i32 = 8;
/// The narrowest direct-editing MLE.
const EDIT_MIN_W: i32 = 80;

/// What an allocated item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind { Record, Field, Cell }

/// An allocated record or field info: its kind, size in bytes and arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item { pub kind: ItemKind, pub size: u32, arena: u32 }

#[derive(Debug, Clone, PartialEq, Eq)]
struct Arena { base: u32, size: u32, used: u32, live: u32 }

/// A container's records and field infos in guest memory: arenas taken
/// from the memory manager, items carved from the newest one, an arena
/// given back once all of its items are freed (ADR-0043).
#[derive(Debug, Clone, Default)]
pub struct RecordHeap {
    arenas: Vec<Arena>,
    items: HashMap<u32, Item>,
}

impl RecordHeap {
    /// Whether `n` items of `size` bytes fit in the newest arena.
    pub fn fits(&self, size: u32, n: u32) -> bool {
        let need = u64::from(size) * u64::from(n);
        self.arenas.last().is_some_and(|a| u64::from(a.size - a.used) >= need)
    }

    /// Whether `n` more items stay within [`MAX_CNR_ITEMS`].
    pub fn has_room(&self, n: u32) -> bool {
        self.items.len().saturating_add(n as usize) <= MAX_CNR_ITEMS
    }

    pub fn add_arena(&mut self, base: u32, size: u32) {
        self.arenas.push(Arena { base, size, used: 0, live: 0 });
    }

    /// Carve `n` items of `size` bytes (a multiple of 4) from the newest
    /// arena; their addresses, `None` when they do not fit.
    pub fn carve(&mut self, kind: ItemKind, size: u32, n: u32) -> Option<Vec<u32>> {
        if n == 0 || !self.fits(size, n) || !self.has_room(n) {
            return None;
        }
        let a = self.arenas.last_mut()?;
        let start = a.base + a.used;
        a.used += size * n;
        a.live += n;
        let arena = a.base;
        let addrs: Vec<u32> = (0..n).map(|i| start + i * size).collect();
        for &at in &addrs {
            self.items.insert(at, Item { kind, size, arena });
        }
        Some(addrs)
    }

    pub fn item(&self, addr: u32) -> Option<Item> {
        self.items.get(&addr).copied()
    }

    /// Free item `addr`: `None` when it is no item, else the base of its
    /// arena when that arena is now empty (to give back).
    pub fn free(&mut self, addr: u32) -> Option<Option<u32>> {
        let item = self.items.remove(&addr)?;
        let i = self.arenas.iter().position(|a| a.base == item.arena)?;
        self.arenas[i].live -= 1;
        if self.arenas[i].live == 0 {
            return Some(Some(self.arenas.remove(i).base));
        }
        Some(None)
    }

    /// Every arena's base, emptying the heap (the container is destroyed).
    pub fn take_all(&mut self) -> Vec<u32> {
        self.items.clear();
        self.arenas.drain(..).map(|a| a.base).collect()
    }

    /// Items allocated (for tests and bounds).
    pub fn len(&self) -> usize { self.items.len() }
    pub fn is_empty(&self) -> bool { self.items.is_empty() }
}

/// The container's `CNRINFO` as set by `CM_SETCNRINFO` (pointers are the
/// application's; the title is read when painted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CnrInfo {
    pub sort_record: u32,
    pub field_last: u32,
    pub field_object: u32,
    pub title: u32,
    pub window_attr: u32,
    pub origin: (u32, u32),
    pub delta: u32,
    pub bitmap_size: (u32, u32),
    pub tree_size: (u32, u32),
    pub tree_bitmaps: (u32, u32),
    pub tree_icons: (u32, u32),
    pub line_spacing: u32,
    pub tree_indent: u32,
    pub tree_line: u32,
    pub split_bar: u32,
}

impl CnrInfo {
    /// A new container's: the icon view, and what is below 0 for "the
    /// default" at its default (`CM_SETCNRINFO`'s page).
    pub fn new() -> Self {
        CnrInfo { window_attr: CV_ICON, tree_indent: u32::MAX, tree_line: u32::MAX, split_bar: u32::MAX, ..CnrInfo::default() }
    }

    /// The 23 ULONGs of a `CNRINFO` with `records` and `fields` counted.
    pub fn words(&self, records: u32, fields: u32) -> [u32; 23] {
        [CNRINFO_SIZE, self.sort_record, self.field_last, self.field_object, self.title, self.window_attr,
         self.origin.0, self.origin.1, self.delta, records, self.bitmap_size.0, self.bitmap_size.1,
         self.tree_size.0, self.tree_size.1, self.tree_bitmaps.0, self.tree_bitmaps.1,
         self.tree_icons.0, self.tree_icons.1, self.line_spacing, self.tree_indent, self.tree_line,
         fields, self.split_bar]
    }

    /// Take the fields `CM_SETCNRINFO`'s flags `fl` name from `w`.
    pub fn set_from(&mut self, w: &[u32; 23], fl: u32) {
        let take = |flag: u32| fl & flag != 0;
        if take(CMA_PSORTRECORD) { self.sort_record = w[1]; }
        if take(CMA_PFIELDINFOLAST) { self.field_last = w[2]; }
        if take(CMA_PFIELDINFOOBJECT) { self.field_object = w[3]; }
        if take(CMA_CNRTITLE) { self.title = w[4]; }
        if take(CMA_FLWINDOWATTR) { self.window_attr = w[5]; }
        // Held where the icons are, so that what is measured from it fits.
        let near = |v: u32| (v as i32).clamp(-MAX_ICON_AT, MAX_ICON_AT) as u32;
        if take(CMA_PTLORIGIN) { self.origin = (near(w[6]), near(w[7])); }
        if take(CMA_DELTA) { self.delta = w[8]; }
        if take(CMA_SLBITMAPORICON) { self.bitmap_size = (w[10], w[11]); }
        if take(CMA_SLTREEBITMAPORICON) { self.tree_size = (w[12], w[13]); }
        if take(CMA_TREEBITMAP) { self.tree_bitmaps = (w[14], w[15]); }
        if take(CMA_TREEICON) { self.tree_icons = (w[16], w[17]); }
        if take(CMA_LINESPACING) { self.line_spacing = w[18]; }
        if take(CMA_CXTREEINDENT) { self.tree_indent = w[19]; }
        if take(CMA_CXTREELINE) { self.tree_line = w[20]; }
        if take(CMA_XVERTSPLITBAR) { self.split_bar = w[22]; }
    }
}

/// Why an insertion or removal failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CnrError {
    /// Not a record / field info of this container, or a bad order.
    Invalid,
    /// The record or field info is inserted already.
    Inserted,
}

/// What a container keeps of an inserted record: its `flRecordAttr` and
/// `ptlIcon`, taken when the record is inserted or invalidated. The
/// record gets every change too, for programs that read it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RecView {
    attr: u32,
    at: (i32, i32),
}

/// How `CMA_ARRANGESELECTED` lines up the selected records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placing { Across, Down }

/// A container: its heap, the inserted records in item order with their
/// parents (0 = top level), the inserted field infos, its `CNRINFO`, the
/// first row shown and the extended-selection anchor.
#[derive(Debug, Clone)]
pub struct CnrState {
    pub heap: RecordHeap,
    pub records: Vec<(u32, u32)>,
    inserted: HashSet<u32>,
    /// Who is whose child in `records`, made when it is asked for and
    /// dropped whenever they change: a program that walks n records with
    /// `CMA_NEXT` takes n steps, not n for each.
    tree: Option<RecordTree>,
    /// The same for the root records in the icon view's stacking.
    stacked: Option<RecordTree>,
    /// Records of another container's heap inserted here (ADR-0043
    /// addendum 2026-12-11): the record to the container that allocated
    /// it, which frees it once no container holds it.
    pub shared_in: HashMap<u32, u32>,
    /// What the container keeps of each inserted record for itself: a
    /// record in several containers has its state in each. Shared with
    /// the [`Snapshot`]s, and copied only when it changes beside one.
    views: Arc<HashMap<u32, RecView>>,
    pub fields: Vec<u32>,
    pub info: CnrInfo,
    pub top: usize,
    pub anchor: Option<u32>,
    /// `CCS_MINIRECORDCORE`: records are `MINIRECORDCORE`s.
    pub mini: bool,
    /// A sort waiting for the application's comparisons.
    pub sort: Option<SortJob>,
    next_sort_id: u32,
    /// A filter waiting for the application's answers: its id and the
    /// records asked about, in order.
    pub filter: Option<FilterJob>,
    /// The direct edit in progress, and the text of a closed one waiting
    /// for the owner's `CN_REALLOCPSZ` answer (encoded, without the NUL).
    pub edit: Option<EditSession>,
    pub edit_text: Option<Vec<u8>>,
    /// Details view: the pels each pane (left, right of the split bar)
    /// is scrolled to the left.
    pub hscroll: [i32; 2],
    /// The split bar is being dragged: where in it the pointer took it.
    pub split_drag: Option<i32>,
    /// `CM_ARRANGE` with `CMA_ARRANGESELECTED`: button 1 says where the
    /// selected records go.
    pub placing: Option<Placing>,
    /// A guest cell holding the container title's `PSZ` while it is
    /// edited (its `ppszText`), made at the first title edit.
    pub title_cell: u32,
    /// The icon view's stacking, bottom first (`RECORDINSERT.zOrder`).
    pub zorder: Vec<u32>,
    /// Records erased from the view (`CM_ERASERECORD`) until invalidated.
    pub erased: HashSet<u32>,
    /// The icon view's grid square (`CM_SETGRIDINFO`); `None`: Warpine's.
    pub grid: Option<(i32, i32)>,
    /// The grid squares marked `CMA_UNAVAIL` (by number), until the grid
    /// is resized.
    pub unavail: HashSet<u32>,
    /// The grid's rows and columns when last seen, to tell the owner when
    /// they change (`CN_GRIDRESIZED`).
    pub grid_dims: Option<(i32, i32)>,
    /// The target emphasis of a drag over the container whose owner
    /// accepts the drop.
    pub target: Option<TargetEmph>,
    /// `CM_SETTEXTVISIBILITY` with FALSE: no texts beside the pictures.
    pub text_hidden: bool,
    /// The owner was last asked for the records before the first
    /// (`CMA_DELTATOP`): those it inserts there leave the shown ones where
    /// they are.
    pub asked_above: bool,
}

/// The inserted records by family: each record's parent, its place among
/// that parent's children and its place in the whole list; and each
/// parent's children in item order.
#[derive(Debug, Clone, Default)]
struct RecordTree {
    place: HashMap<u32, (u32, usize, usize)>,
    kids: HashMap<u32, Vec<u32>>,
}

impl RecordTree {
    fn of(records: &[(u32, u32)]) -> RecordTree {
        let mut t = RecordTree::default();
        for (at, &(r, p)) in records.iter().enumerate() {
            let kids = t.kids.entry(p).or_default();
            t.place.insert(r, (p, kids.len(), at));
            kids.push(r);
        }
        t
    }

    fn children(&self, parent: u32) -> &[u32] { self.kids.get(&parent).map_or(&[], Vec::as_slice) }
}

/// The target emphasis a container draws while a drag it accepts is over
/// it: around the whole container (no record under the pointer), around a
/// record, or a line after a record (`CN_DRAGAFTER`; `CMA_FIRST`: before
/// the first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetEmph { Whole, Record(u32), After(u32) }

/// Where a drop lands among rows shown top first (`(row index, bottom,
/// height)`, container coordinates) for a pointer at height `y`, with
/// ordered target emphasis: `Some(i)` on row `i` (only `mixed`, over the
/// middle half of a row), `Err(None)` before the first row, `Err(Some(i))`
/// after row `i`. The bands are Warpine's (unverified): a row's upper half
/// puts the drop before it, the lower half after it.
pub fn ordered_spot(rows: &[(usize, i32, i32)], y: i32, mixed: bool) -> Result<usize, Option<usize>> {
    let Some(&(first, first_b, first_h)) = rows.first() else { return Err(None) };
    if y >= first_b + first_h { return Err(first.checked_sub(1)); }
    for &(i, b, h) in rows {
        if y < b || y >= b + h { continue; }
        let quarter = h / 4;
        if mixed && y >= b + quarter && y < b + h - quarter { return Ok(i); }
        return Err(if y >= b + h / 2 { i.checked_sub(1) } else { Some(i) });
    }
    Err(rows.last().map(|r| r.0))
}

/// A direct edit (`CNREDITDATA`): the record (0 for the container title
/// and column headings), the detail field info (0 outside the details
/// view and for the title), where the text's `PSZ` is (`ppszText`) and
/// the window id the edit is in (`CID_CNRTITLEWND` for the title,
/// `CID_LEFTCOLTITLEWND` / `CID_RIGHTCOLTITLEWND` for a heading).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditSession { pub rec: u32, pub fi: u32, pub ppsz: u32, pub id: u32 }

impl EditSession {
    /// The `CNREDITDATA` for container `hwnd` with `cb_text` bytes.
    pub fn block(&self, hwnd: u32, cb_text: u32) -> [u32; 7] {
        [CNREDITDATA_SIZE, hwnd, self.rec, self.fi, self.ppsz, cb_text, self.id]
    }
}

impl CnrState {
    pub fn new(style: u32) -> Self {
        CnrState {
            heap: RecordHeap::default(), records: Vec::new(), inserted: HashSet::new(), tree: None, stacked: None, fields: Vec::new(),
            info: CnrInfo::new(),
            top: 0, anchor: None, mini: style & CCS_MINIRECORDCORE != 0, sort: None, next_sort_id: 0, filter: None, edit: None, edit_text: None,
            hscroll: [0; 2], split_drag: None, placing: None, title_cell: 0, zorder: Vec::new(), erased: HashSet::new(), grid: None,
            unavail: HashSet::new(), grid_dims: None,
            target: None, shared_in: HashMap::new(), views: Arc::default(), text_hidden: false, asked_above: false,
        }
    }

    pub fn core_size(&self) -> u32 {
        if self.mini { MINIRECORDCORE_SIZE } else { RECORDCORE_SIZE }
    }

    pub fn is_inserted(&self, rec: u32) -> bool { self.inserted.contains(&rec) }

    /// The attributes (`CRA_*`) record `rec` has in this container.
    fn attr(&self, rec: u32) -> u32 { self.views.get(&rec).map_or(0, |v| v.attr) }

    /// The root records shown, or in the tree view every one shown there,
    /// from the top.
    fn shown_rows(&self) -> Vec<u32> {
        let shown = |r: u32| self.attr(r) & CRA_FILTERED == 0;
        if view_of(self.info.window_attr) == View::Tree {
            tree_order(&self.records, &|r| self.attr(r) & CRA_EXPANDED != 0, &shown).into_iter().map(|(r, ..)| r).collect()
        } else {
            self.records.iter().filter(|&&(r, p)| p == 0 && shown(r)).map(|&(r, _)| r).collect()
        }
    }

    fn is_record(&self, rec: u32) -> bool {
        self.heap.item(rec).is_some_and(|i| i.kind == ItemKind::Record)
    }

    fn is_field(&self, fi: u32) -> bool {
        self.heap.item(fi).is_some_and(|i| i.kind == ItemKind::Field)
    }

    /// Insert `recs` under `parent` (0 = top level) at `order`: `CMA_FIRST`,
    /// `CMA_END` or after an inserted sibling. Returns the record count.
    pub fn insert(&mut self, recs: &[u32], order: u32, parent: u32) -> Result<u32, CnrError> {
        self.insert_shared(recs, order, parent, &HashMap::new())
    }

    /// [`Self::insert`], where `foreign` names records of other containers'
    /// heaps (with their owners) that may be inserted here too.
    pub fn insert_shared(&mut self, recs: &[u32], order: u32, parent: u32, foreign: &HashMap<u32, u32>)
                         -> Result<u32, CnrError> {
        if recs.is_empty() || (parent != 0 && !self.is_inserted(parent)) {
            return Err(CnrError::Invalid);
        }
        // With a sort function the order is its, whatever the program says.
        let order = if self.info.sort_record != 0 { CMA_END } else { order };
        // After a record: under that record's parent, when none is given.
        let parent = match order {
            CMA_FIRST | CMA_END => parent,
            after if parent == 0 => self.parent_of(after).ok_or(CnrError::Invalid)?,
            _ => parent,
        };
        let mut seen = HashSet::new();
        for &r in recs {
            if !(self.is_record(r) || foreign.contains_key(&r)) || !seen.insert(r) { return Err(CnrError::Invalid); }
            if self.is_inserted(r) { return Err(CnrError::Inserted); }
        }
        let at = self.position(order, parent).ok_or(CnrError::Invalid)?;
        self.forget_trees();
        self.records.splice(at..at, recs.iter().map(|&r| (r, parent)));
        self.inserted.extend(recs.iter().copied());
        self.zorder.extend(recs.iter().copied());
        for &r in recs {
            if let Some(&owner) = foreign.get(&r) { self.shared_in.insert(r, owner); }
        }
        Ok(self.records.len() as u32)
    }

    fn forget_trees(&mut self) { (self.tree, self.stacked) = (None, None); }

    /// The parent of inserted record `rec` (0: it is at the root level).
    pub fn parent_of(&self, rec: u32) -> Option<u32> {
        self.records.iter().find(|&&(r, _)| r == rec).map(|&(_, p)| p)
    }

    /// How many records are at the root level.
    pub fn root_count(&self) -> u32 { self.children(0).count() as u32 }

    /// Where records go in item order for `order` (`CMA_FIRST`, `CMA_END`,
    /// or after a child of `parent`) under `parent`.
    fn position(&self, order: u32, parent: u32) -> Option<usize> {
        match order {
            CMA_END => Some(self.records.len()),
            CMA_FIRST => Some(self.records.iter().position(|&(_, p)| p == parent)
                .or_else(|| self.records.iter().position(|&(r, _)| r == parent).map(|i| i + 1))
                .unwrap_or(self.records.len())),
            after => self.records.iter().position(|&(r, p)| r == after && p == parent).map(|i| i + 1),
        }
    }

    /// Put `recs` at the bottom of the icon view's stacking (`zOrder`
    /// `CMA_BOTTOM`); insertion puts them on top.
    pub fn lower(&mut self, recs: &[u32]) {
        let lowered: HashSet<u32> = recs.iter().copied().collect();
        self.zorder.retain(|r| !lowered.contains(r));
        self.zorder.splice(0..0, recs.iter().copied());
        self.stacked = None;
    }

    /// `CM_MOVETREE`: move `rec` — with `siblings` also the siblings after
    /// it — and their descendants under `parent` (0: the top level) at
    /// `order` (`CMA_FIRST`, `CMA_LAST` / `CMA_END`, or after a child of
    /// `parent`), keeping their order. A record cannot move under itself or
    /// its descendants, nor the first or last of the root level with its
    /// siblings (both the message's page).
    pub fn move_tree(&mut self, rec: u32, parent: u32, order: u32, siblings: bool) -> Result<(), CnrError> {
        if !self.is_inserted(rec) || (parent != 0 && !self.is_inserted(parent)) { return Err(CnrError::Invalid); }
        let old_parent = self.parent_of(rec).ok_or(CnrError::Invalid)?;
        if siblings && old_parent == 0 && (self.children(0).next() == Some(rec) || self.children(0).last() == Some(rec)) {
            return Err(CnrError::Invalid);
        }
        let order = if order == CMA_LAST { CMA_END } else { order };
        let tops: Vec<u32> = if siblings {
            self.children(old_parent).skip_while(|&r| r != rec).collect()
        } else {
            vec![rec]
        };
        let moving: HashSet<u32> = self.removal(&tops)?.into_iter().collect();
        if moving.contains(&parent) || moving.contains(&order) { return Err(CnrError::Invalid); }
        let top_set: HashSet<u32> = tops.iter().copied().collect();
        let moved: Vec<(u32, u32)> = self.records.iter().filter(|(r, _)| moving.contains(r))
            .map(|&(r, p)| (r, if top_set.contains(&r) { parent } else { p })).collect();
        let kept: Vec<(u32, u32)> = self.records.iter().filter(|(r, _)| !moving.contains(r)).copied().collect();
        let saved = std::mem::replace(&mut self.records, kept);
        let Some(at) = self.position(order, parent) else {
            self.records = saved;
            return Err(CnrError::Invalid);
        };
        self.forget_trees();
        self.records.splice(at..at, moved);
        Ok(())
    }

    /// The records `recs` and all their descendants, for removal; every
    /// one of `recs` must be inserted. Linear in the records: the children
    /// are looked up in a map made once (code review 2026-12-08: a scan of
    /// every record for each one removed froze the process for tens of
    /// seconds under the window manager's lock).
    pub fn removal(&self, recs: &[u32]) -> Result<Vec<u32>, CnrError> {
        if recs.iter().any(|r| !self.is_inserted(*r)) {
            return Err(CnrError::Invalid);
        }
        let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
        for &(r, p) in &self.records { kids.entry(p).or_default().push(r); }
        let mut seen = HashSet::new();
        let mut out: Vec<u32> = recs.iter().copied().filter(|r| seen.insert(*r)).collect();
        let mut i = 0;
        while i < out.len() {
            if let Some(children) = kids.remove(&out[i]) {
                out.extend(children.into_iter().filter(|r| seen.insert(*r)));
            }
            i += 1;
        }
        Ok(out)
    }

    /// Take `recs` out of the container (not freeing them).
    pub fn remove(&mut self, recs: &[u32]) {
        let gone: HashSet<u32> = recs.iter().copied().collect();
        self.forget_trees();
        self.records.retain(|(r, _)| !gone.contains(r));
        self.inserted.retain(|r| !gone.contains(r));
        self.zorder.retain(|r| !gone.contains(r));
        self.erased.retain(|r| !gone.contains(r));
        self.shared_in.retain(|r, _| !gone.contains(r));
        Arc::make_mut(&mut self.views).retain(|r, _| !gone.contains(r));
        if self.anchor.is_some_and(|a| gone.contains(&a)) { self.anchor = None; }
    }

    fn children(&self, parent: u32) -> impl Iterator<Item = u32> + '_ {
        self.records.iter().filter(move |&&(_, p)| p == parent).map(|&(r, _)| r)
    }

    /// `CM_QUERYRECORD`: the record `cmd` names relative to `reference`;
    /// `Ok(0)` for none, `Err` for a bad request.
    #[cfg(test)]
    pub fn query(&mut self, reference: u32, cmd: u32) -> Result<u32, ()> { self.query_in(reference, cmd, false) }

    /// [`Self::query`] in item order or, with `stacked` (`CMA_ZORDER`),
    /// the root records in the icon view's stacking: the last one is drawn
    /// last.
    fn query_in(&mut self, reference: u32, cmd: u32, stacked: bool) -> Result<u32, ()> {
        let records = &self.records;
        let tree = if stacked {
            let zorder = &self.zorder;
            self.stacked.get_or_insert_with(|| {
                let root: HashSet<u32> = records.iter().filter(|&&(_, p)| p == 0).map(|&(r, _)| r).collect();
                RecordTree::of(&zorder.iter().filter(|r| root.contains(r)).map(|&r| (r, 0)).collect::<Vec<_>>())
            })
        } else {
            self.tree.get_or_insert_with(|| RecordTree::of(records))
        };
        let place = |r: u32| tree.place.get(&r).copied().ok_or(());
        let of = |r: Option<&u32>| Ok(r.copied().unwrap_or(0));
        match cmd {
            CMA_FIRST => of(tree.children(0).first()),
            CMA_LAST => of(tree.children(0).last()),
            CMA_NEXT | CMA_PREV => {
                let (p, i, _) = place(reference)?;
                let j = if cmd == CMA_NEXT { i.checked_add(1) } else { i.checked_sub(1) };
                of(j.and_then(|j| tree.children(p).get(j)))
            }
            c if c == u32::from(CMA_PARENT) => place(reference).map(|(p, ..)| p),
            c if c == u32::from(CMA_FIRSTCHILD) => place(reference).and_then(|_| of(tree.children(reference).first())),
            c if c == u32::from(CMA_LASTCHILD) => place(reference).and_then(|_| of(tree.children(reference).last())),
            _ => Err(()),
        }
    }

    /// `CM_QUERYRECORDEMPHASIS`: the first record after `after`
    /// (`CMA_FIRST`: of all) with every bit of `mask`; `Ok(0)` for none.
    fn next_with(&mut self, after: u32, mask: u32) -> Result<u32, ()> {
        let records = &self.records;
        let start = if after == CMA_FIRST { 0 } else {
            self.tree.get_or_insert_with(|| RecordTree::of(records)).place.get(&after).ok_or(())?.2 + 1
        };
        if mask == 0 { return Ok(0); }
        Ok(self.records[start..].iter().map(|&(r, _)| r).find(|&r| self.attr(r) & mask == mask).unwrap_or(0))
    }

    /// `CM_QUERYRECORD` with `CMA_FILTER` in `cmd`: the records `shown`
    /// rejects (filtered) are passed over in the direction of the request.
    pub fn query_shown(&mut self, reference: u32, cmd: u32, stacked: bool, shown: &dyn Fn(u32) -> bool) -> Result<u32, ()> {
        let base = cmd & !CMA_FILTER;
        // Parents and children are of the tree, not of the stacking.
        let stacked = stacked && matches!(base, CMA_FIRST | CMA_LAST | CMA_NEXT | CMA_PREV);
        let mut r = self.query_in(reference, base, stacked)?;
        if cmd & CMA_FILTER == 0 { return Ok(r); }
        let step = match base {
            CMA_FIRST | CMA_NEXT => CMA_NEXT,
            CMA_LAST | CMA_PREV => CMA_PREV,
            c if c == u32::from(CMA_FIRSTCHILD) => CMA_NEXT,
            c if c == u32::from(CMA_LASTCHILD) => CMA_PREV,
            _ => return Ok(r),
        };
        let mut left = self.records.len();
        while r != 0 && !shown(r) && left > 0 {
            r = self.query_in(r, step, stacked)?;
            left -= 1;
        }
        Ok(r)
    }

    /// The call of filter `job`'s function for the next record of container
    /// `hwnd` (this one) that is still inserted: the program may take one
    /// out, and free it, while it is asked about another.
    fn filter_next(&mut self, tid: u32, hwnd: u32, job: u32) -> Option<CallChain> {
        let j = self.filter.as_mut().filter(|j| j.id == job)?;
        let rec = loop {
            let r = j.left.pop()?;
            if self.inserted.contains(&r) { break r; }
        };
        j.asked = rec;
        let step = CallStep::hook_raised(j.pfn, vec![rec, j.storage], STORAGE_ARG_FILTER, false);
        Some(CallChain::new(tid, vec![step], false, ChainThen::ContainerFilter { hwnd, job }))
    }

    /// The inserted records in item order, for a filter.
    pub fn all_records(&self) -> Vec<u32> {
        self.records.iter().map(|&(r, _)| r).collect()
    }

    /// Insert field infos `fis` at `order` (`CMA_FIRST`, `CMA_END` or after
    /// an inserted one). Returns the field count.
    pub fn insert_fields(&mut self, fis: &[u32], order: u32) -> Result<u32, CnrError> {
        let mut seen = HashSet::new();
        if fis.is_empty() { return Err(CnrError::Invalid); }
        let there: HashSet<u32> = self.fields.iter().copied().collect();
        for &f in fis {
            if !self.is_field(f) || !seen.insert(f) { return Err(CnrError::Invalid); }
            if there.contains(&f) { return Err(CnrError::Inserted); }
        }
        let at = match order {
            CMA_FIRST => 0,
            CMA_END => self.fields.len(),
            after => self.fields.iter().position(|&f| f == after).ok_or(CnrError::Invalid)? + 1,
        };
        self.fields.splice(at..at, fis.iter().copied());
        Ok(self.fields.len() as u32)
    }

    /// The inserted records grouped by parent, each group in item order
    /// (`only`: just the children of that parent).
    pub fn sibling_groups(&self, only: Option<u32>) -> Vec<(u32, Vec<u32>)> {
        let mut index: HashMap<u32, usize> = HashMap::new();
        let mut out: Vec<(u32, Vec<u32>)> = Vec::new();
        for &(r, p) in self.records.iter().filter(|&&(_, p)| only.is_none_or(|o| o == p)) {
            let i = *index.entry(p).or_insert_with(|| { out.push((p, Vec::new())); out.len() - 1 });
            out[i].1.push(r);
        }
        out
    }

    /// Put each group of `groups` (from [`Self::sibling_groups`], sorted)
    /// into the places its records hold; FALSE (nothing changed) when a
    /// group no longer holds the same records.
    pub fn apply_sorted(&mut self, groups: &[(u32, Vec<u32>)]) -> bool {
        let mut slots: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, &(_, p)) in self.records.iter().enumerate() {
            slots.entry(p).or_default().push(i);
        }
        for (p, g) in groups {
            let mut have: Vec<u32> = slots.get(p).map_or(Vec::new(), |v| v.iter().map(|&i| self.records[i].0).collect());
            let mut want = g.clone();
            have.sort_unstable();
            want.sort_unstable();
            if have != want { return false; }
        }
        self.forget_trees();
        for (p, g) in groups {
            for (k, &i) in slots.get(p).map_or(&[][..], |v| v.as_slice()).iter().enumerate() {
                self.records[i].0 = g[k];
            }
        }
        true
    }

    pub(crate) fn new_sort_id(&mut self) -> u32 {
        self.next_sort_id = self.next_sort_id.wrapping_add(1);
        self.next_sort_id
    }

    /// `CM_QUERYDETAILFIELDINFO`.
    pub fn query_field(&self, reference: u32, cmd: u32) -> Result<u32, ()> {
        match cmd {
            CMA_FIRST => Ok(self.fields.first().copied().unwrap_or(0)),
            CMA_LAST => Ok(self.fields.last().copied().unwrap_or(0)),
            CMA_NEXT | CMA_PREV => {
                let i = self.fields.iter().position(|&f| f == reference).ok_or(())?;
                let j = if cmd == CMA_NEXT { i.checked_add(1) } else { i.checked_sub(1) };
                Ok(j.and_then(|j| self.fields.get(j)).copied().unwrap_or(0))
            }
            _ => Err(()),
        }
    }
}

/// The records a tree view shows, depth first: each with its depth and
/// whether it has children. Children are shown under `expanded` records
/// only; a record that is not `shown` (filtered) is left out with its
/// subtree.
/// Tree lines (`CA_TREELINE`) of rows at `depths` (tree order): for each
/// row, the levels whose vertical line runs through it (bit `k`: the line
/// at level `k`, that of an ancestor at depth `k + 1` with a later
/// sibling), and whether the row has a later sibling (its own line goes
/// on below it). Depths past 63 count as 63.
pub fn tree_lines(depths: &[u16]) -> Vec<(u64, bool)> {
    let n = depths.len();
    let mut has_next = vec![false; n];
    let mut seen = [false; 64];
    for i in (0..n).rev() {
        let d = usize::from(depths[i].min(63));
        has_next[i] = seen[d];
        seen[d] = true;
        for s in seen.iter_mut().skip(d + 1) { *s = false; }
    }
    let mut path = [false; 64];
    depths.iter().enumerate().map(|(i, &d)| {
        let d = usize::from(d.min(63));
        path[d] = has_next[i];
        let mask = (1..d).filter(|&k| path[k]).fold(0u64, |m, k| m | 1 << (k - 1));
        (mask, has_next[i])
    }).collect()
}

/// Warpine's grid square for icons of `(iw, ih)`: room for the icon and
/// two lines of text `line_h` high, at least 64 pels across, with the
/// arrangement gap.
pub fn default_grid((iw, ih): (i32, i32), line_h: i32) -> (i32, i32) {
    (iw.max(64) + ARRANGE_GAP, ih + icon_text_h(2, line_h) + ARRANGE_GAP)
}

/// `CM_ARRANGE`'s patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrange { Standard, Top, Bottom, Left, Right, Perimeter, User }

/// The grid square (column, row from the top) of item `k` arranged in
/// `pattern` on a grid of `rows` × `cols`; past the grid, on in the
/// pattern's direction. (The order round the sides of `CMA_PERIMETER`, the
/// top row and then left and right in turn, is Warpine's.)
fn pattern_square(pattern: Arrange, k: usize, rows: i32, cols: i32) -> (i32, i32) {
    let k = i32::try_from(k).unwrap_or(i32::MAX);
    let (rows, cols) = (rows.max(1), cols.max(1));
    match pattern {
        Arrange::Bottom => (k % cols, rows - 1 - k / cols),
        Arrange::Left => (k / rows, k % rows),
        Arrange::Right => (cols - 1 - k / rows, k % rows),
        Arrange::Perimeter if k >= cols && cols > 2 => {
            let side = k - cols;
            (if side % 2 == 0 { 0 } else { cols - 1 }, 1 + side / 2)
        }
        Arrange::Standard | Arrange::Top | Arrange::User | Arrange::Perimeter => (k % cols, k / cols),
    }
}

/// A container's grid (see [`Loader::cnr_grid`]).
#[derive(Clone, Copy, Debug)]
struct Grid { square: (i32, i32), rows: i32, cols: i32, height: i32 }

impl Grid {
    /// The square at a point of the workspace, held to the columns.
    fn square_at(&self, (x, y): (i64, i64)) -> u32 {
        let (cx, cy, cols) = (i64::from(self.square.0.max(1)), i64::from(self.square.1.max(1)), i64::from(self.cols.max(1)));
        let col = x.div_euclid(cx).clamp(0, cols - 1);
        let row = (i64::from(self.height) - 1 - y).div_euclid(cy).clamp(0, i64::from(MAX_GRID_SQUARES as u32));
        u32::try_from(row * cols + col + 1).unwrap_or(1)
    }
}

/// The grid of a `width` × `height` work area in squares `cx` × `cy`:
/// (rows, columns), at least one of each.
pub fn grid_dims((cx, cy): (i32, i32), width: i32, height: i32) -> (i32, i32) {
    ((height / cy.max(1)).max(1), (width / cx.max(1)).max(1))
}

/// How far from the work area a square is, at most, in pels: icons beyond it
/// are shown by nobody's scroll bar (Warpine's own).
const GRID_LIMIT: i64 = 1 << 28;

/// Grid square `number`'s rectangle (xLeft, yBottom, xRight, yTop) in a
/// work area `height` pels tall with `cols` columns: squares are numbered
/// from 1, row by row from the upper left (`GRIDSQUARE.ulNumber`).
pub fn grid_square_rect(number: u32, (cx, cy): (i32, i32), cols: i32, height: i32) -> (i32, i32, i32, i32) {
    // The number may be any, as the squares' size is the program's.
    let (cx, cy, cols) = (i64::from(cx), i64::from(cy), i64::from(cols.max(1)));
    let k = i64::from(number.saturating_sub(1));
    let (c, r) = (k % cols, k / cols);
    let top = i64::from(height).saturating_sub(r.saturating_mul(cy));
    let pels = |v: i64| v.clamp(-GRID_LIMIT, GRID_LIMIT) as i32;
    (pels(c.saturating_mul(cx)), pels(top - cy), pels((c + 1).saturating_mul(cx)), pels(top))
}

/// The `ptlIcon` of an icon of size `icon` in square `number` of `g`:
/// centred across it, at its top.
fn icon_in_square(number: u32, g: &Grid, icon: (i32, i32)) -> (i32, i32) {
    let (l, _, _, t) = grid_square_rect(number, g.square, g.cols, g.height);
    (l + (g.square.0 - icon.0) / 2, t - ARRANGE_GAP / 2 - icon.1)
}

/// Grid arrangement (`CMA_ARRANGEGRID`): the `ptlIcon` of `n` items of
/// icon size `(iw, ih)` in squares `cx` × `cy` of a `width` × `height`
/// work area in `pattern`, each icon centred across its square and at the
/// square's top.
fn arrange_grid(pattern: Arrange, n: usize, (iw, ih): (i32, i32), (cx, cy): (i32, i32), width: i32, height: i32) -> Vec<(i32, i32)> {
    let (rows, cols) = grid_dims((cx, cy), width, height);
    (0..n).map(|k| {
        let (c, r) = pattern_square(pattern, k, rows, cols);
        (c.saturating_mul(cx).saturating_add((cx - iw) / 2),
         height.saturating_sub(r.saturating_mul(cy)).saturating_sub(ARRANGE_GAP / 2 + ih))
    }).collect()
}

pub fn tree_order(records: &[(u32, u32)], expanded: &dyn Fn(u32) -> bool, shown: &dyn Fn(u32) -> bool)
                  -> Vec<(u32, u16, bool)> {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(r, p) in records { kids.entry(p).or_default().push(r); }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<(u32, u16)> = kids.get(&0).map_or(Vec::new(), |v| v.iter().rev().map(|&r| (r, 0)).collect());
    while let Some((r, d)) = stack.pop() {
        if !seen.insert(r) || !shown(r) { continue; }
        let children = kids.get(&r).filter(|v| !v.is_empty());
        out.push((r, d, children.is_some()));
        if let Some(c) = children && expanded(r) {
            stack.extend(c.iter().rev().map(|&c| (c, d.saturating_add(1))));
        }
    }
    out
}

/// A stable merge sort of sibling groups made one comparison at a time:
/// the container asks the application's comparison function about each
/// pair (one call chain per call, ADR-0026) and feeds the answer back.
#[derive(Debug, Clone)]
pub struct SortJob {
    pub id: u32,
    /// The comparison function and its `pStorage`.
    pub pfn: u32,
    pub storage: u32,
    /// The record to show first again once the order is made
    /// ([`Loader::cnr_first_shown`]).
    pub first: Option<u32>,
    /// Groups still to sort (last first) and groups sorted.
    todo: Vec<(u32, Vec<u32>)>,
    done: Vec<(u32, Vec<u32>)>,
    parent: u32,
    a: Vec<u32>,
    buf: Vec<u32>,
    width: usize,
    lo: usize,
    i: usize,
    j: usize,
    pending: bool,
}

impl SortJob {
    pub fn new(id: u32, pfn: u32, storage: u32, mut groups: Vec<(u32, Vec<u32>)>) -> Self {
        groups.reverse();
        let mut job = SortJob { id, pfn, storage, first: None, todo: groups, done: Vec::new(), parent: 0, a: Vec::new(),
                                buf: Vec::new(), width: 1, lo: 0, i: 0, j: 0, pending: false };
        job.next_group();
        job
    }

    /// Take the next group with two records or more (shorter ones are
    /// sorted already); FALSE when none is left.
    fn next_group(&mut self) -> bool {
        while let Some((p, g)) = self.todo.pop() {
            if g.len() < 2 {
                self.done.push((p, g));
                continue;
            }
            self.parent = p;
            self.a = g;
            self.buf.clear();
            self.width = 1;
            self.start_merge(0);
            return true;
        }
        false
    }

    fn start_merge(&mut self, lo: usize) {
        self.lo = lo;
        self.i = lo;
        self.j = (lo + self.width).min(self.a.len());
    }

    /// The next pair to compare, after `answer` (the comparison of the
    /// pair asked last: negative or 0 keeps the first one first; `None` at
    /// the start). `None` when the sort is done.
    pub fn step(&mut self, answer: Option<i16>) -> Option<(u32, u32)> {
        if let Some(ans) = answer && self.pending {
            self.pending = false;
            if ans <= 0 {
                self.buf.push(self.a[self.i]);
                self.i += 1;
            } else {
                self.buf.push(self.a[self.j]);
                self.j += 1;
            }
        }
        loop {
            if self.a.is_empty() { return None; }
            let n = self.a.len();
            let (mid, hi) = ((self.lo + self.width).min(n), (self.lo + 2 * self.width).min(n));
            if self.i < mid && self.j < hi {
                self.pending = true;
                return Some((self.a[self.i], self.a[self.j]));
            }
            self.buf.extend_from_slice(&self.a[self.i..mid]);
            self.buf.extend_from_slice(&self.a[self.j..hi]);
            if hi < n {
                self.start_merge(hi);
                continue;
            }
            // The pass is over.
            self.a = std::mem::take(&mut self.buf);
            self.width *= 2;
            if self.width >= n {
                let g = std::mem::take(&mut self.a);
                self.done.push((self.parent, g));
                if !self.next_group() { return None; }
            } else {
                self.start_merge(0);
            }
        }
    }

    /// The sorted groups (once [`Self::step`] returned `None`).
    pub fn into_groups(self) -> Vec<(u32, Vec<u32>)> {
        self.done
    }
}

/// `pStorage`'s place among a comparison function's arguments (the third)
/// and a filter function's (the second), as `raised` bits: a WE program's
/// pointer came lowered and goes back whole (round eight W3).
const STORAGE_ARG_SORT: u8 = 1 << 2;
const STORAGE_ARG_FILTER: u8 = 1 << 1;

/// The chain of thread `tid` asking sort `job`'s comparison function `pfn` about `(a, b)`:
/// `SHORT pfnCompare(PRECORDCORE p1, PRECORDCORE p2, PVOID pStorage)`.
fn sort_chain(tid: u32, (hwnd, job): (u32, u32), (pfn, storage): (u32, u32), (a, b): (u32, u32), ret: u32, keep: bool) -> CallChain {
    CallChain::new(tid, vec![CallStep::hook_raised(pfn, vec![a, b, storage], STORAGE_ARG_SORT, false)], false,
                   ChainThen::ContainerSort { hwnd, job, ret, keep })
}

/// A filter in progress (`CM_FILTER`): its function is asked about one
/// record at a time.
#[derive(Debug, Clone)]
pub struct FilterJob {
    id: u32,
    pfn: u32,
    storage: u32,
    /// Records not asked about yet, the next one last, and the one asked
    /// about now.
    left: Vec<u32>,
    asked: u32,
    /// Each record asked about, with its answer.
    answers: Vec<(u32, u32)>,
}

/// What a message answers once the records are sorted: `ret`; also when
/// the comparisons left the order alone (`keep`), as an insertion does.
/// `first`: the record to show first again.
#[derive(Clone, Copy)]
struct SortEnd { ret: u32, keep: bool, first: Option<u32> }

/// The selection mode of container style `style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelMode { Single, Multiple, Extended }

pub fn sel_mode(style: u32) -> SelMode {
    if style & CCS_EXTENDSEL != 0 { SelMode::Extended }
    else if style & CCS_MULTIPLESEL != 0 { SelMode::Multiple }
    else { SelMode::Single }
}

/// The selection mode of a container of `style` showing `view`: the tree
/// view has single selection only.
fn sel_mode_in(style: u32, view: View) -> SelMode {
    if view == View::Tree { SelMode::Single } else { sel_mode(style) }
}

/// The views Warpine draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View { Text, Name, Icon, Tree, Detail }

pub fn view_of(attr: u32) -> View {
    if attr & CV_DETAIL != 0 { View::Detail }
    else if attr & CV_TREE != 0 { View::Tree }
    else if attr & CV_TEXT != 0 { View::Text }
    else if attr & CV_NAME != 0 { View::Name }
    else { View::Icon }
}

/// The offset of the text a record shows in `view` (`pszIcon` for every
/// view of a `MINIRECORDCORE`).
pub fn text_offset(view: View, mini: bool) -> u32 {
    if mini { return RC_PSZICON; }
    match view {
        View::Text => RC_PSZTEXT,
        View::Name => RC_PSZNAME,
        View::Tree => RC_PSZTREE,
        View::Icon | View::Detail => RC_PSZICON,
    }
}

/// Where a view's parts are, in window coordinates: the title band, the
/// detail header band and the rows' area (`(x, y, cx, cy)` each), and the
/// row height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub title: Option<(i32, i32, i32, i32)>,
    pub header: Option<(i32, i32, i32, i32)>,
    pub rows: (i32, i32, i32, i32),
    pub row_h: i32,
}

impl Frame {
    /// `item_h`: the height of a row's picture (0 = text only); `line_h`:
    /// a line of the container's text (its font's, `text_line_h`).
    pub fn new(attr: u32, line_spacing: i32, (item_h, line_h): (i32, i32), cx: i32, cy: i32) -> Frame {
        let line_h = line_h.clamp(LINE_H, MAX_ICON_SIZE);
        let row_h = line_h.max(item_h.clamp(0, MAX_ICON_SIZE)) + 2 * ROW_PAD + line_spacing.clamp(0, 64);
        let band = line_h + 2 * ROW_PAD;
        let (x, w) = (BORDER, (cx - 2 * BORDER).max(0));
        let mut top = cy - BORDER;
        let mut take = |h: i32| { top -= h; Some((x, top, w, h)) };
        let title = if attr & CA_CONTAINERTITLE != 0 {
            take(band + if attr & CA_TITLESEPARATOR != 0 { 1 } else { 0 })
        } else { None };
        let header = if view_of(attr) == View::Detail && attr & CA_DETAILSVIEWTITLES != 0 {
            take(band + 1)
        } else { None };
        let h = (top - BORDER).max(0);
        Frame { title, header, rows: (x, BORDER, w, h), row_h }
    }

    /// Rows that fit in the rows' area (at least one).
    pub fn capacity(&self) -> usize {
        (self.rows.3 / self.row_h).max(1) as usize
    }
}

/// A rectangle `(x, y, cx, cy)` in window coordinates.
pub type Rect = (i32, i32, i32, i32);

/// The rectangle around `a` and `b`.
pub fn union(a: Rect, b: Rect) -> Rect {
    let (l, bt) = (a.0.min(b.0), a.1.min(b.1));
    // Saturating: a scrolled work area's origin may be anywhere.
    let (r, t) = (a.0.saturating_add(a.2).max(b.0.saturating_add(b.2)), a.1.saturating_add(a.3).max(b.1.saturating_add(b.3)));
    (l, bt, r.saturating_sub(l), t.saturating_sub(bt))
}
/// Shown items: `(index, rectangle)`.
pub type Placed = Vec<(usize, Rect)>;

/// Place `widths.len()` items of a list view starting at item `top`:
/// one column, or with `flow` columns of `capacity` rows left to right,
/// each as wide as its widest item. Returns `(index, (x, y, cx, cy))` for
/// every item wholly or partly shown.
pub fn place_list(f: &Frame, widths: &[i32], top: usize, flow: bool) -> Placed {
    let (rx, ry, rw, rh) = f.rows;
    let cap = f.capacity();
    let row_y = |k: usize| ry + rh - (k as i32 + 1) * f.row_h;
    let mut out = Vec::new();
    if !flow {
        for (k, i) in (top..widths.len()).enumerate() {
            if row_y(k) + f.row_h <= ry { break; }
            out.push((i, (rx, row_y(k), rw, f.row_h)));
        }
        return out;
    }
    let mut x = rx;
    let mut i = top;
    while i < widths.len() && x < rx + rw {
        let end = (i + cap).min(widths.len());
        let col_w = widths[i..end].iter().copied().max().unwrap_or(0) + 2 * CELL_PAD;
        for (k, j) in (i..end).enumerate() {
            out.push((j, (x, row_y(k), col_w, f.row_h)));
        }
        x += col_w + COLUMN_GAP;
        i = end;
    }
    out
}

/// The first item to show so that item `cursor` is visible, given the
/// current first item `top` (flowed views move by whole columns).
pub fn scroll_to(top: usize, cursor: usize, cap: usize, flow: bool, shown: &[(usize, Rect)],
                 rows_right: i32) -> usize {
    if flow {
        let col = |i: usize| i / cap * cap;
        if cursor < top { return col(cursor); }
        let fully = shown.iter().any(|&(i, (x, _, w, _))| i == cursor && x + w <= rows_right);
        if fully { return top; }
        return col(cursor);
    }
    if cursor < top { cursor } else if cursor >= top + cap { cursor + 1 - cap } else { top }
}

/// A `CDATE` (`day`, `month`, `year`) in the country's order and separator
/// (`fsDateFmt` 0 = MDY, 1 = DMY, 2 = YMD).
pub fn format_date(day: u8, month: u8, year: u16, fmt: u32, sep: char) -> String {
    match fmt {
        1 => format!("{day:02}{sep}{month:02}{sep}{year:04}"),
        2 => format!("{year:04}{sep}{month:02}{sep}{day:02}"),
        _ => format!("{month:02}{sep}{day:02}{sep}{year:04}"),
    }
}

/// A `CTIME` in the country's clock (`fsTimeFmt` 0 = 12-hour) and separator.
pub fn format_time(h: u8, m: u8, s: u8, fmt: u8, sep: char) -> String {
    if fmt == 0 {
        let (h12, ap) = match h { 0 => (12, "am"), 1..=11 => (h, "am"), 12 => (12, "pm"), _ => (h - 12, "pm") };
        format!("{h12:2}{sep}{m:02}{sep}{s:02}{ap}")
    } else {
        format!("{h:02}{sep}{m:02}{sep}{s:02}")
    }
}

/// The size records' pictures are drawn at in view attributes `attr`
/// (`CNRINFO.slBitmapOrIcon`, `slTreeBitmapOrIcon` in the tree view; 0 =
/// the system icon size, or the mini icon size with `CV_MINI` — ignored
/// for `MINIRECORDCORE`s — and in the tree view).
pub fn icon_size(info: &CnrInfo, mini_records: bool) -> (i32, i32) {
    let attr = info.window_attr;
    let (sz, default) = if view_of(attr) == View::Tree {
        (info.tree_size, MINI_ICON_SIZE)
    } else if attr & CV_MINI != 0 && !mini_records {
        (info.bitmap_size, MINI_ICON_SIZE)
    } else {
        (info.bitmap_size, ICON_SIZE)
    };
    let pick = |v: u32| if v == 0 { default } else { (v.min(MAX_ICON_SIZE as u32) as i32).max(1) };
    (pick(sz.0), pick(sz.1))
}

/// Whether view attributes `attr` show pictures: the icon and name views,
/// and the tree view unless it is the tree text view (`CV_TREE | CV_TEXT`).
pub fn shows_icons(attr: u32) -> bool {
    match view_of(attr) {
        View::Icon | View::Name => true,
        View::Tree => attr & CV_TEXT == 0,
        View::Text | View::Detail => false,
    }
}

/// Which handle a record's picture is (`hptrIcon` & co.), and whether it is
/// a bitmap: `CA_DRAWBITMAP` without `CA_DRAWICON` draws bitmaps, `CV_MINI`
/// the mini ones (falling back to the normal one when 0, Warpine's
/// choice); a `MINIRECORDCORE` has only `hptrIcon`. Returns the offsets
/// to try, in order.
pub fn picture_fields(attr: u32, mini_records: bool) -> (&'static [u32], bool) {
    if mini_records { return (&[RC_HPTRICON], false); }
    let bitmap = attr & CA_DRAWBITMAP != 0 && attr & CA_DRAWICON == 0;
    let small = attr & CV_MINI != 0 && view_of(attr) != View::Tree;
    match (bitmap, small) {
        (false, false) => (&[RC_HPTRICON], false),
        (false, true) => (&[RC_HPTRMINIICON, RC_HPTRICON], false),
        (true, false) => (&[RC_HBMBITMAP], true),
        (true, true) => (&[RC_HBMMINIBITMAP, RC_HBMBITMAP], true),
    }
}

/// The height of an icon-view text of `lines` lines `line_h` high (the
/// container's font's, [`text_line_h`]).
pub fn icon_text_h(lines: usize, line_h: i32) -> i32 {
    lines.clamp(1, 64) as i32 * line_h.clamp(LINE_H, MAX_ICON_SIZE) + 2 * ROW_PAD
}

/// An icon-view item in window coordinates: the icon at `ptlIcon` (its
/// lower-left corner; the reference does not say which point it is)
/// moved by the work area's origin, the text centred under it.
pub fn icon_item(ptl: (i32, i32), origin: (i32, i32), rows: (i32, i32), (iw, ih): (i32, i32),
                 text_w: i32, (lines, line_h): (usize, i32)) -> (Rect, Rect) {
    let x = rows.0.saturating_add(ptl.0.saturating_sub(origin.0));
    let y = rows.1.saturating_add(ptl.1.saturating_sub(origin.1));
    let tw = text_w.saturating_add(2 * CELL_PAD);
    let th = icon_text_h(lines, line_h);
    let tx = x.saturating_add(iw / 2).saturating_sub(tw / 2);
    ((x, y, iw, ih), (tx, y.saturating_sub(th), tw, th))
}

/// `CM_ARRANGE`: the `ptlIcon` of each item (`(text width, lines)` each,
/// lines `line_h` high)
/// placed in rows from the upper left of a `width` × `height` work area,
/// left to right, a new row when the next one does not fit (spacing:
/// `ARRANGE_GAP`, Warpine's own; the reference only says CUA spacing).
pub fn arrange_icons(items: &[(i32, usize)], (iw, ih): (i32, i32), width: i32, height: i32, spacing: i32,
                     line_h: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::with_capacity(items.len());
    let (mut x, mut top, mut row_h) = (ARRANGE_GAP, height - ARRANGE_GAP, 0);
    for &(tw, lines) in items {
        let w = iw.max(tw.saturating_add(2 * CELL_PAD)).min(width.max(iw));
        let h = ih + icon_text_h(lines, line_h);
        if x > ARRANGE_GAP && x.saturating_add(w) > width - ARRANGE_GAP {
            top = top.saturating_sub(row_h + ARRANGE_GAP + spacing.clamp(0, 64));
            x = ARRANGE_GAP;
            row_h = 0;
        }
        out.push((x + (w - iw) / 2, top - ih));
        row_h = row_h.max(h);
        x = x.saturating_add(w + ARRANGE_GAP);
    }
    out
}

/// `CMA_ARRANGESELECTED` outside the grid: the `ptlIcon` of each item of
/// `items` (as for [`arrange_icons`]) in a line from `from`, the upper left
/// corner of the first one's icon, to the right or down.
fn line_of_icons(placing: Placing, items: &[(i32, usize)], (iw, ih): (i32, i32), from: (i32, i32), spacing: i32, line_h: i32) -> Vec<(i32, i32)> {
    let (mut x, mut top) = from;
    items.iter().enumerate().map(|(i, &(tw, lines))| {
        // (Its text is centred below the icon and may be wider.)
        let beside = (tw.saturating_add(2 * CELL_PAD) - iw).max(0) / 2;
        if placing == Placing::Across && i > 0 { x = x.saturating_add(beside); }
        let at = (x, top.saturating_sub(ih));
        match placing {
            Placing::Across => x = x.saturating_add(iw + beside + ARRANGE_GAP),
            Placing::Down => top = top.saturating_sub(ih + icon_text_h(lines, line_h) + ARRANGE_GAP + spacing.clamp(0, 64)),
        }
        at
    }).collect()
}

/// The icon view's vertical scrolling: items spanning workspace heights
/// `items` (bottom, top) and a work area `h` high. Returns the
/// workspace's `(bottom, top)`: the items' span and the work area at the
/// workspace origin together.
pub fn icon_extent(items: Option<(i32, i32)>, h: i32) -> (i32, i32) {
    let (lo, hi) = items.unwrap_or((0, h));
    (lo.min(0), hi.max(h))
}

/// A detail-view column: its field info, flags, left edge, width, the
/// room it takes (its width and separator) and its pane (0 left, 1 right
/// of the split bar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Column { fi: u32, fl_data: u32, fl_title: u32, x: i32, w: i32, adv: i32, pane: usize }

/// A details-view pane: its left edge and width in window coordinates,
/// the columns it holds (`first..end` of the visible columns), their room
/// together, and how many pels it is scrolled to the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane { pub x: i32, pub w: i32, pub first: usize, pub end: usize, pub content: i32, pub off: i32 }

/// Where the split bar starts, from the left edge of rows `w` wide:
/// `split_bar` (`CNRINFO.xVertSplitbar`, not below 0), kept so that both panes are `MIN_PANE` wide.
pub fn split_x(split_bar: i32, w: i32) -> i32 {
    let lo = MIN_PANE.min(w.max(0));
    split_bar.clamp(lo, (w - SPLIT_W - MIN_PANE).max(lo))
}

/// The panes of a details view whose rows lie at `x`, `w` pels wide, for
/// columns taking `advances` pels each: one pane, or with `left` columns
/// left of the split bar (at `split_bar`, see [`split_x`]) two. `offs`
/// are the panes' scroll positions, kept within their content.
pub fn detail_panes(advances: &[i32], left: Option<usize>, split_bar: i32, (x, w): (i32, i32), offs: [i32; 2]) -> Vec<Pane> {
    let sum = |a: usize, b: usize| advances[a..b].iter().fold(0i32, |t, &v| t.saturating_add(v)).min(MAX_DETAIL_WIDTH);
    let pane = |px: i32, pw: i32, first: usize, end: usize, off: i32| {
        let (content, pw) = (sum(first, end), pw.max(0));
        Pane { x: px, w: pw, first, end, content, off: off.clamp(0, content.saturating_sub(pw).max(0)) }
    };
    match left.filter(|&k| k > 0 && k < advances.len()) {
        None => vec![pane(x, w, 0, advances.len(), offs[0])],
        Some(k) => {
            let sx = split_x(split_bar, w);
            vec![pane(x, sx, 0, k, offs[0]), pane(x + sx + SPLIT_W, w - sx - SPLIT_W, k, advances.len(), offs[1])]
        }
    }
}

/// What a paint or hit test needs, taken under the lock.
struct Snapshot {
    views: Arc<HashMap<u32, RecView>>,
    cx: i32,
    cy: i32,
    info: CnrInfo,
    mini: bool,
    top: usize,
    /// Shown records with their sizes: the top-level, unfiltered ones, or
    /// in the tree view the expanded tree depth first.
    rows: Vec<(u32, u32)>,
    /// Each row's depth and whether it has children (tree view).
    tree: Vec<(u16, bool)>,
    fields: Vec<(u32, u32)>,
    /// Icon view: each row's `ptlIcon` and text lines, and the workspace
    /// heights the items span.
    icons: Vec<((i32, i32), Vec<String>)>,
    span: Option<(i32, i32)>,
    /// Icon view: the workspace widths the items span.
    xspan: Option<(i32, i32)>,
    /// Details view: the visible columns (`x` from the first column's
    /// left edge), how many lie left of the split bar, each pane's scroll.
    cols: Vec<Column>,
    left_cols: Option<usize>,
    hscroll: [i32; 2],
    /// Icon view: the rows in drawing order, bottom first (the stacking).
    z: Vec<usize>,
    /// Tree view: each row's expander picture for its state (handle, a
    /// bitmap?), from its `TREEITEMDESC` or `CNRINFO`.
    tree_pics: Vec<Option<(u32, bool)>>,
    /// Records erased from the view (`CM_ERASERECORD`).
    erased: HashSet<u32>,
    /// A line of the container's text: its `PP_FONTNAMESIZE` face's, at
    /// least the system font's ([`text_line_h`]).
    line_h: i32,
    /// `CM_SETTEXTVISIBILITY` with FALSE.
    text_hidden: bool,
}

/// What scrolls a container: only the user is asked for more records
/// (`CN_QUERYDELTA`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollBy { Program, User, Home, End }

/// Which end of `n` records the user has come `delta` records near by
/// scrolling from the rows `old` to the rows `new` (each the first and the
/// last shown): `CMA_DELTATOP` / `CMA_DELTABOT` when the record that many
/// from the end came into view, or the end itself.
fn delta_reached(n: usize, delta: usize, old: (usize, usize), new: (usize, usize)) -> Option<u32> {
    let (above, below) = (delta.checked_sub(1)?, n.saturating_sub(delta));
    if new.0 < old.0 && new.0 <= above && (old.0 > above || new.0 == 0) { return Some(CMA_DELTATOP); }
    if new.1 > old.1 && new.1 >= below && (old.1 < below || new.1 + 1 == n) { return Some(CMA_DELTABOT); }
    None
}

/// A line of text in `face` in a container: the system font's line, or a
/// larger face's (Warpine's own; a smaller face keeps the system line).
fn text_line_h(face: crate::gui::font::FontSpec) -> i32 {
    LINE_H.max(face.px as i32)
}

impl Snapshot {
    /// The attributes of record `rec`, when the snapshot was made.
    fn attr(&self, rec: u32) -> u32 { self.views.get(&rec).map_or(0, |v| v.attr) }

    fn view(&self) -> View { view_of(self.info.window_attr) }

    /// Whether the texts beside the pictures are hidden in this view: not
    /// in the text views, which would show nothing.
    fn hides_text(&self) -> bool {
        self.text_hidden && match self.view() {
            View::Icon | View::Name => true,
            View::Tree => self.info.window_attr & CV_TEXT == 0,
            View::Text | View::Detail => false,
        }
    }

    fn flow(&self) -> bool {
        self.info.window_attr & CV_FLOW != 0 && matches!(self.view(), View::Text | View::Name)
    }

    /// Whether rows `h` pels high need the vertical scroll bar (not in
    /// flowed views; in the icon view when the workspace is taller).
    fn needs_v(&self, h: i32) -> bool {
        if self.view() == View::Icon {
            let (lo, hi) = icon_extent(self.span, h);
            return hi - lo > h;
        }
        !self.flow() && self.rows.len() > (h / self.plain_frame().row_h).max(1) as usize
    }

    /// Whether rows `w` pels wide need horizontal scroll bars: in the
    /// details view when a pane's columns are wider than it, in the icon
    /// view when the workspace is wider than the work area.
    fn needs_h(&self, w: i32) -> bool {
        match self.view() {
            View::Icon => { let (lo, hi) = icon_extent(self.xspan, w); hi - lo > w }
            View::Detail => self.panes_for((BORDER, w)).iter().any(|p| p.content > p.w),
            _ => false,
        }
    }

    /// The scroll bars shown: (vertical, horizontal). A horizontal bar
    /// takes height from the rows, which may then need the vertical one.
    fn bars(&self) -> (bool, bool) {
        let f = self.plain_frame();
        let v0 = self.needs_v(f.rows.3);
        let h = self.needs_h(f.rows.2 - if v0 { SCROLLBAR_W } else { 0 });
        (self.needs_v(f.rows.3 - if h { SCROLLBAR_W } else { 0 }), h)
    }

    /// Whether the rows need the vertical scroll bar.
    fn bar(&self) -> bool { self.bars().0 }

    /// Icon view: the workspace's span (see [`icon_extent`]).
    fn extent(&self) -> (i32, i32) {
        icon_extent(self.span, self.frame().rows.3)
    }

    /// Icon view: the pels of workspace above the work area, and the most.
    fn icon_scroll(&self) -> (i32, i32) {
        let (lo, hi) = self.extent();
        let h = self.frame().rows.3;
        // In i64: the origin and the icons' places are the program's (code
        // review 2026-12-04: an origin near i32::MAX overflowed).
        let (lo, hi, h, oy) = (i64::from(lo), i64::from(hi), i64::from(h), i64::from(self.origin().1));
        (sat32(hi - (oy + h)), sat32((hi - lo - h).max(0)))
    }

    /// Icon view: the pels of workspace left of the work area, and the most.
    fn icon_xscroll(&self) -> (i32, i32) {
        let w = self.frame().rows.2;
        let (lo, hi) = icon_extent(self.xspan, w);
        let (lo, hi, w, ox) = (i64::from(lo), i64::from(hi), i64::from(w), i64::from(self.origin().0));
        (sat32(ox - lo), sat32((hi - lo - w).max(0)))
    }

    /// Details view: the panes of rows at `x`, `w` wide.
    fn panes_for(&self, (x, w): (i32, i32)) -> Vec<Pane> {
        let adv: Vec<i32> = self.cols.iter().map(|c| c.adv).collect();
        detail_panes(&adv, self.left_cols, self.info.split_bar as i32, (x, w), self.hscroll)
    }

    /// Details view: the panes of the rows as shown.
    fn panes(&self) -> Vec<Pane> {
        let f = self.frame();
        self.panes_for((f.rows.0, f.rows.2))
    }

    /// Details view: the columns where they are shown (window `x`), each
    /// in its pane, moved by the pane's scrolling.
    fn columns(&self) -> Vec<Column> {
        let mut out = Vec::with_capacity(self.cols.len());
        for (k, p) in self.panes().iter().enumerate() {
            let base = self.cols.get(p.first).map_or(0, |c| c.x);
            for c in &self.cols[p.first..p.end] {
                out.push(Column { x: p.x - p.off + (c.x - base), pane: k, ..*c });
            }
        }
        out
    }

    /// Details view: the split bar's rectangle, through the column
    /// headings and the rows, when the view is split.
    fn split_rect(&self) -> Option<Rect> {
        if self.view() != View::Detail { return None; }
        let panes = self.panes();
        let left = panes.first().filter(|_| panes.len() == 2)?;
        let f = self.frame();
        let top = f.header.map_or(f.rows.1 + f.rows.3, |h| h.1 + h.3);
        Some((left.x + left.w, f.rows.1, SPLIT_W, top - f.rows.1))
    }

    /// The rows' area in window coordinates: of a split details view its
    /// right pane, with `right`, or its left one.
    fn pane_rect(&self, right: bool) -> Rect {
        let rows = self.frame().rows;
        if self.view() != View::Detail { return rows; }
        match self.panes()[..] {
            [left, other] => { let p = if right { other } else { left }; (p.x, rows.1, p.w, rows.3) }
            _ => rows,
        }
    }

    /// The work area's origin in the workspace (`CNRINFO.ptlOrigin`).
    fn origin(&self) -> (i32, i32) {
        (self.info.origin.0 as i32, self.info.origin.1 as i32)
    }

    fn icon(&self) -> (i32, i32) { icon_size(&self.info, self.mini) }

    fn pictures(&self) -> bool { shows_icons(self.info.window_attr) }

    fn plain_frame(&self) -> Frame {
        let item_h = if self.pictures() && self.view() != View::Icon { self.icon().1 } else { 0 };
        Frame::new(self.info.window_attr, self.info.line_spacing as i32, (item_h, self.line_h), self.cx, self.cy)
    }

    /// The view's frame, the rows narrowed by the vertical scroll bar and
    /// shortened by the horizontal ones when shown.
    fn frame(&self) -> Frame {
        let mut f = self.plain_frame();
        let (v, h) = self.bars();
        if v { f.rows.2 = (f.rows.2 - SCROLLBAR_W).max(0); }
        if h {
            f.rows.1 += SCROLLBAR_W;
            f.rows.3 = (f.rows.3 - SCROLLBAR_W).max(0);
        }
        f
    }

    /// The first row that can be on top (the last page starts there).
    fn max_top(&self) -> usize {
        if self.flow() { self.rows.len().saturating_sub(1) } else { self.rows.len().saturating_sub(self.frame().capacity()) }
    }

    /// The expander's width: a picture's when a row has one.
    fn expander_w(&self) -> i32 {
        if self.tree_pics.iter().any(Option::is_some) { TREE_PICTURE } else { EXPANDER }
    }

    fn indent(&self) -> i32 {
        match self.info.tree_indent as i32 { i if i >= 0 => i.min(256), _ => TREE_INDENT }
    }

    /// Where row `i`'s expander starts, from its rectangle's left edge.
    fn expander_x(&self, i: usize) -> i32 {
        let depth = self.tree.get(i).map_or(0, |t| i32::from(t.0)).min(64);
        depth * self.indent() + CELL_PAD
    }

    /// Where row `i`'s picture starts, from its rectangle's left edge (name
    /// and tree views), if it has one.
    fn icon_inset(&self, i: usize) -> Option<i32> {
        if !self.pictures() { return None; }
        match self.view() {
            View::Name => Some(CELL_PAD),
            View::Tree => Some(self.expander_x(i) + self.expander_w() + CELL_PAD),
            _ => None,
        }
    }

    /// Where row `i`'s text starts, from its rectangle's left edge (tree
    /// view: after its indentation and expander; then after the picture).
    fn text_inset(&self, i: usize) -> i32 {
        if let Some(x) = self.icon_inset(i) { return x + self.icon().0; }
        if self.view() != View::Tree { return 0; }
        self.expander_x(i) + self.expander_w() + CELL_PAD
    }
}

impl WindowManager {
    /// Give a new `WC_CONTAINER` window its state and its scroll bars:
    /// the vertical one (`CID_VSCROLL`) and the horizontal ones of the
    /// left and right panes (`CID_HSCROLL`, `CID_RIGHTHSCROLL`), hidden
    /// until the view needs them.
    pub fn build_container(&mut self, hwnd: u32) {
        let Some(w) = self.get_window_mut(hwnd) else { return };
        if w.class_name != CLASS_CONTAINER || w.container.is_some() { return; }
        w.container = Some(Box::new(CnrState::new(w.style)));
        let hmq = w.hmq;
        for (id, style) in [(CID_VSCROLL, SBS_VERT), (CID_HSCROLL, SBS_HORZ), (CID_RIGHTHSCROLL, SBS_HORZ)] {
            let bar = self.create_window("WC_SCROLLBAR".to_string(), hwnd, hmq);
            if let Some(b) = self.get_window_mut(bar) {
                (b.id, b.owner, b.style, b.visible) = (id, hwnd, style, false);
            }
        }
    }
}

/// What every one of a container's message groups needs
/// ([`Loader::container_message`]).
#[derive(Clone, Copy)]
struct CnrCall {
    hwnd: u32,
    msg: u32,
    mp1: u32,
    mp2: u32,
    style: u32,
    core: u32,
    mini: bool,
    vcpu: Option<u32>,
}

impl CnrCall {
    /// Record `code` as the error of the program's call this message is.
    fn fail(&self, loader: &Loader, code: u32) {
        if let Some(v) = self.vcpu { loader.pm_error(v, code); }
    }
}

/// `v` in groups of three digits.
fn grouped(v: u32, separator: char) -> String {
    let digits = v.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) { out.push(separator); }
        out.push(d);
    }
    out
}

/// Where in a row from `b`, `row_h` high, data `h` high stands, as its
/// column says (`CFA_TOP`, `CFA_VCENTER`, `CFA_BOTTOM`).
fn upright(b: i32, row_h: i32, h: i32, fl: u32) -> i32 {
    if fl & CFA_TOP != 0 { b + row_h - ROW_PAD - h } else if fl & CFA_BOTTOM != 0 { b + ROW_PAD } else { b + (row_h - h) / 2 }
}

/// `pels` in rows `row_h` high, away from 0: a view of rows moves by whole
/// ones, by one at least.
fn rows_for(pels: i64, row_h: i64) -> i64 {
    let row_h = row_h.max(1);
    pels.signum() * ((pels.abs() + row_h - 1) / row_h)
}

/// The width of the flowed column of `cap` rows from row `from` on, as
/// wide as its widest item (`widths`).
fn flow_column_width(widths: &[i32], from: i64, cap: i64) -> i32 {
    let at = |v: i64| usize::try_from(v).unwrap_or(0).min(widths.len());
    widths[at(from)..at(from + cap)].iter().copied().max().unwrap_or(0) + 2 * CELL_PAD
}

/// Rectangle `(x, y, cx, cy)` as a `RECTL`.
fn rectl((x, y, w, h): Rect) -> super::pm_rect::Rectl {
    super::pm_rect::Rectl { x_left: x, y_bottom: y, x_right: x.saturating_add(w), y_top: y.saturating_add(h) }
}

impl Loader {
    fn with_cnr<R>(&self, hwnd: u32, f: impl FnOnce(&mut CnrState, u32) -> R) -> Option<R> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window_mut(hwnd)?;
        let style = w.style;
        w.container.as_deref_mut().map(|s| f(s, style))
    }

    // The program's width (round seven W3): a WE program's structures
    // have 8-byte pointers in place of the 4-byte ones (pm_structs.rs).

    /// The offset of `RECORDCORE` field `off` (its 32-bit offset) at the
    /// program's width.
    fn rc(&self, off: u32) -> u32 { wide_offset(off, cnr::RECORDCORE, self.is_we()) }

    /// The same for a `FIELDINFO` field.
    fn fio(&self, off: u32) -> u32 { wide_offset(off, cnr::FIELDINFO, self.is_we()) }

    /// The size of a structure of 32-bit size `size32` and pointer words
    /// `ptrs` at the program's width.
    fn cnr_size(&self, size32: u32, ptrs: &[usize]) -> u32 { wide_offset(size32, ptrs, self.is_we()) }

    /// A pointer the program keeps at `at` (4 bytes, a WE program's 8):
    /// the address Warpine reads (a WE pointer lowered); `None` when it
    /// cannot be read or lowered.
    /// `at` is a word Warpine keeps: the container's own memory, a
    /// program's address, or the stand-in of a structure in the
    /// reservation area, followed where it is (round thirty-four).
    fn read_gptr(&self, at: u32) -> Option<u32> {
        self.ptr_word_at(self.alias_ptr(at), 0)
    }

    /// [`Self::read_gptr`] for a pointer followed now and not kept: where
    /// the program has it, no stand-in made (round thirty-six).
    fn read_gptr_now(&self, at: u32) -> Option<super::guest_ptr::GuestPtr> {
        self.ptr_at(self.alias_ptr(at), 0)
    }

    /// Write pointer `v` at `at` of the container's own memory, at the
    /// program's width (raised for a WE program).
    fn write_gptr(&self, at: u32, v: u32) {
        if self.is_we() {
            self.write_out::<u64>(at, if v == 0 { 0 } else { self.we_raise(v) });
        } else {
            self.write_out::<u32>(at, v);
        }
    }

    /// The `n` 32-bit words of a structure of the program at `at` whose
    /// pointer words are `ptrs`, read at its width.
    fn read_cnr_words(&self, at: u32, n: usize, ptrs: &[usize]) -> Option<Vec<u32>> {
        if at == 0 { return None; }
        let count = if self.is_we() { n + ptrs.iter().filter(|&&p| p < n).count() } else { n };
        // The structure where the program has it: `at` may stand in for
        // one in the reservation area.
        let base = self.alias_ptr(at);
        let raw: Vec<u32> = (0..count as u64).map(|i| self.u32_at(base, i * 4)).collect::<Option<_>>()?;
        if !self.is_we() { return Some(raw); }
        narrow_words(&raw, n, ptrs, |v| self.alias_lower(v))
    }

    /// A structure's words as the program takes them: widened for a WE
    /// program, its `cb` (word 0, when `cb_first`) the wide size.
    pub(crate) fn cnr_block(&self, mut words: Vec<u32>, ptrs: &[usize], cb_first: bool) -> Vec<u32> {
        if !self.is_we() { return words; }
        if cb_first && let Some(cb) = words.first_mut() { *cb = wide_offset(*cb, ptrs, true); }
        widen_words(&words, ptrs, |v| self.we_raise(v))
    }

    /// The bytes a pointer takes at the program's width.
    fn ptr_bytes(&self) -> u32 { if self.is_we() { 8 } else { 4 } }

    /// The attributes record `rec` has in container `hwnd`.
    fn rec_attr(&self, hwnd: u32, rec: u32) -> u32 { self.with_cnr(hwnd, |s, _| s.attr(rec)).unwrap_or(0) }

    /// Take the attributes and icon places the program wrote in `recs`.
    ///
    /// What only one record may have (the cursor, and the selection of a
    /// container of `style` that selects one) stays with the record that
    /// has it here, else goes to the first of `recs` that brings it. The
    /// cursor, selection and filtering of a record in `foreign` are another
    /// container's, and stay there.
    fn take_views(&self, s: &mut CnrState, style: u32, recs: &[u32], foreign: &HashMap<u32, u32>) {
        let taken: Vec<(u32, RecView)> = recs.iter().map(|&r| {
            let rd = |o: u32| self.guest_read::<u32>(r.wrapping_add(o)).unwrap_or(0);
            let others = if foreign.contains_key(&r) { CRA_SELECTED | CRA_CURSORED | CRA_FILTERED } else { 0 };
            (r, RecView { attr: rd(RC_ATTR) & !others, at: (rd(RC_PTLX) as i32, rd(RC_PTLY) as i32) })
        }).collect();
        let single = sel_mode_in(style, view_of(s.info.window_attr)) == SelMode::Single;
        let one_only = [(CRA_CURSORED, true), (CRA_SELECTED, single)];
        let had: Vec<(u32, Option<u32>)> = one_only.into_iter()
            .filter(|&(bit, one)| one && taken.iter().any(|(_, v)| v.attr & bit != 0))
            .map(|(bit, _)| (bit, s.records.iter().map(|&(r, _)| r).find(|&r| s.attr(r) & bit != 0))).collect();
        Arc::make_mut(&mut s.views).extend(taken.iter().copied());
        for (bit, had) in had {
            let keep = had.filter(|&r| s.attr(r) & bit != 0).or_else(|| taken.iter().find(|(_, v)| v.attr & bit != 0).map(|&(r, _)| r));
            for &(r, _) in taken.iter().filter(|&&(r, v)| v.attr & bit != 0 && Some(r) != keep) {
                self.set_rec_attr(s, r, s.attr(r) & !bit);
            }
        }
        // The record shows its state here.
        for (r, _) in taken.iter().filter(|(r, _)| foreign.contains_key(r)) { self.set_rec_attr(s, *r, s.attr(*r)); }
    }

    /// Records are the container's (its arenas, `alloc_for_warpine`), so
    /// their fields are written with `write_out` (ADR-0193 rule 6).
    fn set_rec_attr(&self, s: &mut CnrState, rec: u32, attr: u32) {
        if let Some(v) = Arc::make_mut(&mut s.views).get_mut(&rec) { v.attr = attr; }
        self.write_out::<u32>(rec.wrapping_add(RC_ATTR), attr);
    }

    /// Put the icon of record `rec` at `at` of the workspace.
    fn set_rec_place(&self, s: &mut CnrState, rec: u32, at: (i32, i32)) {
        if let Some(v) = Arc::make_mut(&mut s.views).get_mut(&rec) { v.at = at; }
        self.write_out::<u32>(rec.wrapping_add(RC_PTLX), at.0 as u32);
        self.write_out::<u32>(rec.wrapping_add(RC_PTLY), at.1 as u32);
    }

    fn snapshot(&self, hwnd: u32) -> Option<Snapshot> {
        let (cx, cy, info, mini, top, records, sizes, fields, hscroll, zorder, erased, text_hidden, views) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(hwnd)?;
            let s = w.container.as_deref()?;
            // A shared record lies in the heap of the container that made it.
            let size = |a: u32| s.heap.item(a).or_else(|| {
                wm.get_window(*s.shared_in.get(&a)?)?.container.as_deref()?.heap.item(a)
            }).map_or(0, |i| i.size);
            let sizes: HashMap<u32, u32> = s.records.iter().map(|&(r, _)| (r, size(r))).collect();
            let fields: Vec<(u32, u32)> = s.fields.iter().map(|&f| (f, size(f))).collect();
            (w.cx, w.cy, s.info, s.mini, s.top, s.records.clone(), sizes, fields, s.hscroll, s.zorder.clone(), s.erased.clone(),
             s.text_hidden, s.views.clone())
        };
        let font = Painter::new(self, 0, hwnd).font();
        let attr = |r: u32| views.get(&r).map_or(0, |v| v.attr);
        let shown = |r: u32| attr(r) & CRA_FILTERED == 0;
        let size = |r: u32| sizes.get(&r).copied().unwrap_or(0);
        type Rows = (Vec<(u32, u32)>, Vec<(u16, bool)>);
        let (rows, tree): Rows = if view_of(info.window_attr) == View::Tree {
            tree_order(&records, &|r| attr(r) & CRA_EXPANDED != 0, &shown)
                .into_iter().map(|(r, d, k)| ((r, size(r)), (d, k))).unzip()
        } else {
            records.iter().filter(|&&(r, p)| p == 0 && shown(r)).map(|&(r, _)| ((r, size(r)), (0, false))).unzip()
        };
        let (icons, span, xspan) = if view_of(info.window_attr) == View::Icon {
            let (iw, ih) = icon_size(&info, mini);
            let mut span: Option<(i32, i32)> = None;
            let mut xspan: Option<(i32, i32)> = None;
            let icons: Vec<((i32, i32), Vec<String>)> = rows.iter().map(|&(r, _)| {
                let at = views.get(&r).map_or((0, 0), |v| v.at);
                let ptl = (at.0.clamp(-MAX_ICON_AT, MAX_ICON_AT), at.1.clamp(-MAX_ICON_AT, MAX_ICON_AT));
                let text = if text_hidden { String::new() } else { self.record_text(hwnd, r, View::Icon, mini) };
                let lines: Vec<String> = text.split('\n').map(|l| l.trim_end_matches('\r').to_string()).take(64).collect();
                let lo = ptl.1.saturating_sub(icon_text_h(lines.len(), text_line_h(font)));
                let hi = ptl.1.saturating_add(ih);
                span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
                // Across: the icon and its text centred under it.
                let tw = lines.iter().map(|l| crate::gui::font::text_width(l, font)).max().unwrap_or(0)
                    .saturating_add(2 * CELL_PAD);
                let tx = ptl.0.saturating_add(iw / 2).saturating_sub(tw / 2);
                let (xl, xh) = (ptl.0.min(tx), ptl.0.saturating_add(iw).max(tx.saturating_add(tw)));
                xspan = Some(xspan.map_or((xl, xh), |(a, b)| (a.min(xl), b.max(xh))));
                (ptl, lines)
            }).collect();
            (icons, span, xspan)
        } else { (Vec::new(), None, None) };
        // Icon view: the stacking of the shown rows, bottom first.
        let z = if view_of(info.window_attr) == View::Icon {
            let rank: HashMap<u32, usize> = zorder.iter().enumerate().map(|(k, &r)| (r, k)).collect();
            let mut z: Vec<usize> = (0..rows.len()).collect();
            z.sort_by_key(|&i| rank.get(&rows[i].0).copied().unwrap_or(usize::MAX));
            z
        } else { Vec::new() };
        // Tree view: each row's expander picture — its TREEITEMDESC's,
        // else CNRINFO's — for its state; icons unless only bitmaps are
        // drawn (CA_DRAWBITMAP without CA_DRAWICON).
        let tree_pics = if view_of(info.window_attr) == View::Tree {
            let bitmaps_first = info.window_attr & CA_DRAWBITMAP != 0 && info.window_attr & CA_DRAWICON == 0;
            rows.iter().zip(&tree).map(|(&(r, _), &(_, kids))| {
                if !kids { return None; }
                let open = attr(r) & CRA_EXPANDED != 0;
                let desc = if mini { None } else { self.read_gptr_now(r.wrapping_add(self.rc(RC_PTREEITEMDESC))).filter(|p| !p.is_null()) };
                let rd = |o: u32| desc.and_then(|d| self.u32_at(d, u64::from(o))).unwrap_or(0);
                // TREEITEMDESC: hbmExpanded, hbmCollapsed, hptrExpanded, hptrCollapsed.
                let (bm, ptr) = if open { (rd(0), rd(8)) } else { (rd(4), rd(12)) };
                let (cbm, cptr) = if open { (info.tree_bitmaps.0, info.tree_icons.0) } else { (info.tree_bitmaps.1, info.tree_icons.1) };
                let choose = |b: u32, p: u32| {
                    let both = if bitmaps_first { [(b, true), (p, false)] } else { [(p, false), (b, true)] };
                    both.into_iter().find(|&(h, _)| h != 0)
                };
                choose(bm, ptr).or_else(|| choose(cbm, cptr))
            }).collect()
        } else { Vec::new() };
        let mut snap = Snapshot { cx, cy, info, mini, top, rows, tree, fields, icons, span, xspan,
                                  cols: Vec::new(), left_cols: None, hscroll, z, tree_pics, erased,
                                  line_h: text_line_h(font), text_hidden, views };
        if snap.view() == View::Detail {
            snap.cols = self.column_widths(hwnd, &snap, font);
            // Split only with a last column on the left and a place for
            // the bar (CMA_PFIELDINFOLAST, CMA_XVERTSPLITBAR).
            snap.left_cols = (info.field_last != 0 && info.split_bar as i32 >= 0)
                .then(|| snap.cols.iter().position(|c| c.fi == info.field_last).map(|i| i + 1)).flatten();
        }
        Some(snap)
    }

    fn cnr_text(&self, hwnd: u32, ptr: u32) -> String {
        if ptr == 0 { return String::new(); }
        self.string_cp_at(self.alias_ptr(ptr), self.window_codepage(hwnd))
    }

    /// The text the pointer kept at `at` names, read now: no stand-in is
    /// made for a pointer only followed (round thirty-six).
    fn cnr_text_in(&self, hwnd: u32, at: u32) -> String {
        match self.read_gptr_now(at) {
            Some(p) if !p.is_null() => self.string_cp_at(p, self.window_codepage(hwnd)),
            _ => String::new(),
        }
    }

    /// The text record `rec` shows in `view`.
    fn record_text(&self, hwnd: u32, rec: u32, view: View, mini: bool) -> String {
        self.cnr_text_in(hwnd, rec.wrapping_add(self.rc(text_offset(view, mini))))
    }

    /// The text of record `rec` in the view of `snap`; none while the texts
    /// are hidden.
    fn shown_text(&self, hwnd: u32, rec: u32, snap: &Snapshot) -> String {
        if snap.hides_text() { String::new() } else { self.record_text(hwnd, rec, snap.view(), snap.mini) }
    }

    /// The text of field info `fi` (with flags `fl_data`) for record `rec`
    /// of `size` bytes; empty when its data lies outside the record.
    fn field_value(&self, hwnd: u32, rec: u32, size: u32, fi: u32, fl_data: u32) -> String {
        let off = self.guest_read::<u32>(fi.wrapping_add(self.fio(FI_OFFSTRUCT))).unwrap_or(u32::MAX);
        // A string's PSZ takes a pointer's bytes; the others 4.
        let len = if fl_data & CFA_STRING != 0 { self.ptr_bytes() } else { 4 };
        if off.checked_add(len).is_none_or(|end| end > size) {
            return String::new();
        }
        let at = rec.wrapping_add(off);
        let loc = &self.shared.locale();
        if fl_data & CFA_STRING != 0 {
            self.cnr_text_in(hwnd, at)
        } else if fl_data & CFA_ULONG != 0 {
            self.guest_read::<u32>(at).map_or(String::new(), |v| grouped(v, char::from(loc.numbers.thousands_sep)))
        } else if fl_data & CFA_DATE != 0 {
            let (d, m, y) = (self.guest_read::<u8>(at).unwrap_or(0), self.guest_read::<u8>(at.wrapping_add(1)).unwrap_or(0),
                             self.guest_read::<u16>(at.wrapping_add(2)).unwrap_or(0));
            format_date(d, m, y, loc.time.date_fmt, loc.time.date_sep as char)
        } else if fl_data & CFA_TIME != 0 {
            let (h, m, s) = (self.guest_read::<u8>(at).unwrap_or(0), self.guest_read::<u8>(at.wrapping_add(1)).unwrap_or(0),
                             self.guest_read::<u8>(at.wrapping_add(2)).unwrap_or(0));
            format_time(h, m, s, loc.time.time_fmt, loc.time.time_sep as char)
        } else {
            String::new()
        }
    }

    /// How wide the widest text, icon or bit map of column `fi` is.
    fn column_data_width(&self, hwnd: u32, snap: &Snapshot, font: crate::gui::font::FontSpec, fi: u32, fl_data: u32) -> i32 {
        let widest = snap.rows.iter()
            .map(|&(r, size)| crate::gui::font::text_width(&self.field_value(hwnd, r, size, fi, fl_data), font)).max().unwrap_or(0);
        widest.max(if fl_data & CFA_BITMAPORICON != 0 { LINE_H } else { 0 })
    }

    /// The detail-view columns of `snap` (visible field infos; `cxWidth`
    /// 0 = as wide as the title and the widest value), side by side from 0.
    fn column_widths(&self, hwnd: u32, snap: &Snapshot, font: crate::gui::font::FontSpec) -> Vec<Column> {
        let mut x = 0;
        let mut out = Vec::new();
        for &(fi, _) in &snap.fields {
            let rd = |o: u32| self.guest_read::<u32>(fi.wrapping_add(self.fio(o))).unwrap_or(0);
            let (fl_data, fl_title, width) = (rd(FI_FLDATA), rd(FI_FLTITLE), rd(FI_CXWIDTH));
            if fl_data & CFA_INVISIBLE != 0 { continue; }
            // cxWidth is the guest's ULONG: bounded before it is signed.
            let w = if width != 0 { width.min(super::constants::MAX_WINDOW_COORD as u32) as i32 } else {
                let title = if fl_title & CFA_BITMAPORICON == 0 {
                    self.cnr_text_in(hwnd, fi.wrapping_add(self.fio(FI_TITLE)))
                } else { String::new() };
                let w = crate::gui::font::text_width(&title, font).max(if fl_title & CFA_BITMAPORICON != 0 { LINE_H } else { 0 });
                w.max(self.column_data_width(hwnd, snap, font, fi, fl_data))
            } + 2 * CELL_PAD;
            let adv = w + if fl_data & CFA_SEPARATOR != 0 { 1 } else { 0 };
            out.push(Column { fi, fl_data, fl_title, x, w, adv, pane: 0 });
            // Columns start within MAX_DETAIL_WIDTH, so sums of a few
            // positions and widths cannot overflow.
            x = x.saturating_add(adv).min(MAX_DETAIL_WIDTH);
        }
        out
    }

    /// Where the shown records of `snap` are: `(row index, rectangle)` (in
    /// the icon view the rectangle around the icon and its text).
    fn placements(&self, hwnd: u32, snap: &Snapshot, font: crate::gui::font::FontSpec) -> (Frame, Placed) {
        let f = snap.frame();
        if snap.view() == View::Icon {
            let placed = self.icon_items(snap, font).into_iter().map(|(i, a, b)| (i, union(a, b))).collect();
            return (f, placed);
        }
        let flow = snap.flow();
        let widths = if flow { self.flow_widths(hwnd, snap, font) } else { vec![0; snap.rows.len()] };
        let top = snap.top.min(snap.rows.len().saturating_sub(1));
        (f, place_list(&f, &widths, top, flow))
    }

    /// The icon view's items: `(row index, icon rectangle, text rectangle)`
    /// in window coordinates, in drawing order (the stacking, bottom first).
    fn icon_items(&self, snap: &Snapshot, font: crate::gui::font::FontSpec) -> Vec<(usize, Rect, Rect)> {
        let f = snap.frame();
        let icon = snap.icon();
        snap.z.iter().filter_map(|&i| {
            let (ptl, lines) = snap.icons.get(i)?;
            let tw = lines.iter().map(|l| crate::gui::font::text_width(l, font)).max().unwrap_or(0);
            let (a, b) = icon_item(*ptl, snap.origin(), (f.rows.0, f.rows.1), icon, tw, (lines.len(), snap.line_h));
            Some((i, a, b))
        }).collect()
    }

    /// The shown record at window point `(x, y)` (in the icon view the
    /// topmost whose icon or text is there).
    fn record_at(&self, hwnd: u32, snap: &Snapshot, (x, y): (i32, i32)) -> Option<usize> {
        let font = Painter::new(self, 0, hwnd).font();
        let inside = |(rx, ry, rw, rh): Rect| x >= rx && x < rx + rw && y >= ry && y < ry + rh;
        if snap.view() == View::Icon {
            if !inside(snap.frame().rows) { return None; }
            return self.icon_items(snap, font).into_iter().rev().find(|&(_, a, b)| inside(a) || inside(b)).map(|(i, _, _)| i);
        }
        let (_, placed) = self.placements(hwnd, snap, font);
        placed.into_iter().find(|&(_, r)| inside(r)).map(|(i, _)| i)
    }

    /// Change emphasis `mask` of record `rec` (on or off), keeping a single
    /// selection / one cursored record, and tell the owner (`CN_EMPHASIS`).
    /// Whether `rec` was inserted (FALSE: nothing changed). The check, the
    /// records' attributes and the notices are one step under the window
    /// manager's lock (ADR-0191 rule 2: a record freed in between was
    /// written in freed memory); guest writes take no SharedState lock.
    fn cnr_set_emphasis(&self, hwnd: u32, rec: u32, on: bool, mask: u32) -> bool {
        self.change_emphasis(&mut self.shared.window_mgr.lock_or_recover(), hwnd, &[(rec, on)], mask)
    }

    /// [`Self::cnr_set_emphasis`] for many records in one step: each of
    /// `sets` on or off, in their order.
    fn change_emphasis(&self, wm: &mut WindowManager, hwnd: u32, sets: &[(u32, bool)], mask: u32) -> bool {
        let Some((style, state)) = wm.get_window_mut(hwnd).and_then(|w| Some((w.style, w.container.as_deref_mut()?))) else { return false };
        if sets.iter().any(|&(r, _)| !state.is_inserted(r)) { return false; }
        let mut changes: Vec<(u32, u32)> = Vec::new();
        let mut set = |state: &mut CnrState, r: u32, bits: u32, on: bool| {
            let old = state.attr(r);
            let new = if on { old | bits } else { old & !bits };
            if new != old {
                self.set_rec_attr(state, r, new);
                changes.push((r, old ^ new));
            }
        };
        let exclusive = mask & CRA_CURSORED
            | if sel_mode_in(style, view_of(state.info.window_attr)) == SelMode::Single { mask & CRA_SELECTED } else { 0 };
        // The last one put on is the one that keeps what only one may have.
        if exclusive != 0 && let Some(&(keep, _)) = sets.iter().rev().find(|s| s.1) {
            let others: Vec<u32> = state.records.iter().map(|&(r, _)| r).filter(|&r| r != keep && state.attr(r) & exclusive != 0).collect();
            for r in others { set(state, r, exclusive, false); }
        }
        for &(r, on) in sets { set(state, r, mask, on); }
        for (r, bits) in changes {
            wm.queue_owner_call(OwnerCall { control: hwnd, kind: OwnerCallKind::ContainerNotify {
                code: CN_EMPHASIS as u16, block: [hwnd, r, bits],
            }});
        }
        true
    }

    /// Read `n` pointers of a guest array at `ptr` (bounded by the item
    /// limit), at the program's width.
    fn read_ptr_array(&self, ptr: u32, n: u32) -> Option<Vec<u32>> {
        if n as usize > MAX_CNR_ITEMS { return None; }
        let step = u64::from(self.ptr_bytes());
        // The array where the program has it, however long.
        let base = self.alias_ptr(ptr);
        (0..u64::from(n)).map(|i| self.ptr_word_at(base, i * step)).collect()
    }

    /// Follow `preccNextRecord` / `pNextFieldInfo` (`next` offset) from
    /// `first` for `n` items whose `cb` is at least `min_cb`: the pure,
    /// fuzzed walker ([`super::pm_structs::walk_chain`], round six: a loop
    /// was followed as given, its records inserted twice).
    fn read_chain(&self, first: u32, n: u32, next: u32, min_cb: u32) -> Option<Vec<u32>> {
        super::pm_structs::walk_chain(|a| self.guest_read::<u32>(a), |a| self.read_gptr(a), first, n, next, min_cb, MAX_CNR_ITEMS).ok()
    }

    /// The `n` records (0: all) of the array at `ptr`; `None` when it cannot
    /// be read or names one that is not inserted.
    fn cnr_listed(&self, hwnd: u32, ptr: u32, n: u32) -> Option<Vec<u32>> {
        if n == 0 { return self.with_cnr(hwnd, |s, _| s.all_records()); }
        let recs = self.read_ptr_array(ptr, n)?;
        self.with_cnr(hwnd, |s, _| recs.iter().all(|&r| s.is_inserted(r)))?.then_some(recs)
    }

    /// `CM_ALLOCRECORD` / `CM_ALLOCDETAILFIELDINFO`: `n` items of `size`
    /// bytes, zeroed, `cb` set to `cb`, chained through `next`. The first,
    /// or 0.
    fn cnr_alloc(&self, hwnd: u32, kind: ItemKind, size: u32, cb: u32, n: u32, next: u32) -> u32 {
        let size = size.next_multiple_of(4);
        let total = u64::from(size) * u64::from(n);
        if n == 0 || total > MAX_ALLOC_BYTES { return 0; }
        // Whether they fit and their carving under one lock (ADR-0191 rule
        // 2, round four: another thread's allocation between the check and
        // the carve took the room, and this one failed).
        enum Step { Carved(Vec<u32>), NeedsArena, Refused }
        let first = self.with_cnr(hwnd, |s, _| {
            if !s.heap.has_room(n) { return Step::Refused; }
            if !s.heap.fits(size, n) { return Step::NeedsArena; }
            s.heap.carve(kind, size, n).map_or(Step::Refused, Step::Carved)
        });
        let addrs = match first {
            None | Some(Step::Refused) => return 0,
            Some(Step::Carved(a)) => a,
            Some(Step::NeedsArena) => {
                // The arena allocated outside the window manager's lock,
                // then added and carved from under one.
                let bytes = (total as u32).max(CNR_ARENA_BYTES);
                let Some(base) = self.alloc_for_warpine(bytes) else { return 0 };
                let carved = self.with_cnr(hwnd, |s, _| {
                    s.heap.add_arena(base, bytes);
                    s.heap.carve(kind, size, n)
                });
                match carved {
                    Some(Some(a)) => a,
                    // The container went away: the arena is not its.
                    None => { self.shared.mem_mgr.lock_or_recover().free(base); return 0; }
                    Some(None) => return 0,
                }
            }
        };
        for (i, &a) in addrs.iter().enumerate() {
            if let Some(mut m) = self.guest_slice_mut(a, size as usize) { m.fill(0); }
            self.write_out::<u32>(a, cb);
            // `next` 0: items without a link (a cell), zeroed already.
            if next != 0 { self.write_gptr(a.wrapping_add(next), addrs.get(i + 1).copied().unwrap_or(0)); }
        }
        addrs[0]
    }

    /// Free `items` of the container (none may be inserted, here or in
    /// another container that shares them); FALSE when one is not an item
    /// of `kind` or is inserted. The check and the free are under one lock
    /// (ADR-0191; code review 2026-12-12: another thread could insert a
    /// record elsewhere between them).
    fn cnr_free(&self, hwnd: u32, items: &[u32], kind: ItemKind) -> bool {
        let empty = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let elsewhere = wm.windows_by_handle().any(|(h, w)| h != hwnd
                && w.container.as_deref().is_some_and(|c| items.iter().any(|&a| c.is_inserted(a))));
            if elsewhere { return false; }
            wm.get_window_mut(hwnd).and_then(|w| w.container.as_deref_mut()).and_then(|s| {
                if items.iter().any(|&a| s.heap.item(a).is_none_or(|i| i.kind != kind)) { return None; }
                let fields: HashSet<u32> = s.fields.iter().copied().collect();
                if items.iter().any(|a| s.is_inserted(*a) || fields.contains(a)) { return None; }
                Some(items.iter().filter_map(|&a| s.heap.free(a).flatten()).collect::<Vec<u32>>())
            })
        };
        let Some(empty) = empty else { return false };
        let mut mm = self.shared.mem_mgr.lock_or_recover();
        for base in empty { mm.free(base); }
        true
    }

    /// The container whose heap allocated record `rec` (`None`: no
    /// container's).
    fn record_owner(&self, rec: u32) -> Option<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.windows_by_handle().find(|(_, w)| w.container.as_deref().is_some_and(|c| c.is_record(rec))).map(|(h, _)| h)
    }

    /// Whether a container other than `except` has record `rec` inserted.
    fn inserted_elsewhere(&self, rec: u32, except: u32) -> bool {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.windows_by_handle().any(|(h, w)| h != except && w.container.as_deref().is_some_and(|c| c.is_inserted(rec)))
    }

    /// Give the arenas of destroyed containers back to the memory manager.
    /// The stand-ins only destroyed windows kept go too (round
    /// thirty-six).
    pub(crate) fn free_pending_guest_blocks(&self) {
        self.release_kept_by_destroyed();
        self.end_lost_conversations();
        let (blocks, icons) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            (std::mem::take(&mut wm.pending_guest_frees), std::mem::take(&mut wm.pending_pointer_frees))
        };
        if !icons.is_empty() {
            let mut pointers = self.shared.pointers.lock_or_recover();
            for h in icons { pointers.destroy(h, super::pm_pointer::PROCESS_OWNER); }
            // (With the bitmaps WinQueryPointerInfo made of them.)
            let orphans = pointers.take_orphans();
            let mut wm = self.shared.window_mgr.lock_or_recover();
            for hbm in orphans { wm.delete_bitmap(hbm); }
        }
        if blocks.is_empty() { return; }
        let mut mm = self.shared.mem_mgr.lock_or_recover();
        for b in blocks { mm.free(b); }
    }

    /// A message for container `hwnd`; `None` when it is not a container
    /// or the message is not one it handles.
    pub(super) fn container_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let (style, core, mini) = self.with_cnr(hwnd, |s, style| (style, s.core_size(), s.mini))?;
        // The core at the program's width (round seven W3).
        let core = self.cnr_size(core, cnr::RECORDCORE);
        // The container keeps pointers as 32-bit words: one into a WE
        // program's reservation area as its stand-in (`we_alias.rs`,
        // ADR-0213 stage 5b), followed through `alias_ptr`. A parameter's
        // own stand-in lives as long as the message: the structure it names
        // is read while it is handled (what it names and the container
        // keeps is kept by the container). One the handling goes on with
        // in a call chain (a sort's `pStorage`) is the container's
        // (code review of round thirty-six: every message's parameters
        // were kept until the container went).
        use super::we_alias::{with_keeper, Keeper};
        let message = super::we_alias::next_call();
        let (mp1, mp2) = with_keeper(Keeper::Call(message), || (self.alias_of_message(1, mp1), self.alias_of_message(2, mp2)));
        let c = CnrCall { hwnd, msg, mp1, mp2, style, core, mini, vcpu: super::interrupt::current_vcpu() };
        // Each message is in one group only: the first that knows it answers.
        let r = self.cnr_input_message(&c)
            .or_else(|| self.cnr_record_message(&c))
            .or_else(|| self.cnr_field_message(&c))
            .or_else(|| self.cnr_scroll_message(&c))
            .or_else(|| self.cnr_view_message(&c));
        let to = match r { Some(ApiResult::Normal(_)) | None => None, Some(_) => Some(Keeper::Window(hwnd)) };
        self.shared.we_aliases.lock_or_recover().hand_over(message, to);
        r
    }

    /// [`Self::container_message`]'s messages of the pointer, the keyboard and the editing field; `None` for another.
    fn cnr_input_message(&self, c: &CnrCall) -> Option<ApiResult> {
        let CnrCall { hwnd, msg, mp1, mp2, style, .. } = *c;
        let ok = |b: bool| ApiResult::Normal(b as u32);
        Some(match msg {
            // The focus left the editing MLE other than by a click on the
            // container (Tab, another window, WinSetFocus): the edit is
            // kept, as a plain click keeps it (TODO(unverified): PM's
            // choice between keeping and discarding here).
            WM_CONTROL if mp1 & 0xFFFF == CID_MLE && mp1 >> 16 == super::constants::MLN_KILLFOCUS => {
                let mle_focused = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.find_child_by_id(hwnd, CID_MLE).is_some_and(|m| m == wm.focus_hwnd())
                };
                ok(!mle_focused && self.cnr_close_edit_keeping_focus(hwnd))
            }
            WM_BUTTON1DOWN => {
                if self.cnr_place_selected(hwnd, mp1) { return Some(ok(true)); }
                // A click ends an edit: Alt+click discards it, a plain one
                // keeps it. Alt+click on a record's text starts one.
                let alt = (mp2 >> 16) & KC_ALT != 0;
                if self.cnr_close_edit(hwnd, !alt) { return Some(ok(true)); }
                if self.cnr_split_press(hwnd, mp1) { return Some(ok(true)); }
                if alt && self.cnr_alt_click(hwnd, style, mp1) { return Some(ok(true)); }
                ok(self.cnr_click(hwnd, style, mp1, mp2))
            }
            WM_BUTTON1DBLCLK => {
                if self.cnr_place_selected(hwnd, mp1) { return Some(ok(true)); }
                self.cnr_click(hwnd, style, mp1, mp2);
                let rec = self.snapshot(hwnd).and_then(|snap| {
                    let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
                    self.record_at(hwnd, &snap, at).map(|i| snap.rows[i].0)
                }).unwrap_or(0);
                self.cnr_enter(hwnd, false, rec);
                ok(true)
            }
            WM_CHAR => ok(self.cnr_char(hwnd, style, mp1, mp2)),
            // While the split bar is dragged: it follows the pointer.
            WM_MOUSEMOVE => return self.cnr_split_drag(hwnd, mp1).then_some(ok(true)),
            WM_BUTTON1UP => {
                let held = self.with_cnr(hwnd, |c, _| c.split_drag.take()).flatten().is_some();
                if !held { return None; }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if wm.pressed_control == hwnd { wm.pressed_control = 0; }
                ok(true)
            }
            // The drag button pressed and moved over the container: the owner
            // hears CN_INITDRAG (a CNRDRAGINIT) and may start the drag.
            super::pm_drag::WM_BEGINDRAG => ok(self.cnr_init_drag(hwnd, mp1, CN_INITDRAG)),
            // Button 2 with Alt, the lazy drag's pick-up: the owner hears
            // CN_PICKUP (a CNRDRAGINIT) and builds or extends the drag set.
            super::pm_lazydrag::WM_PICKUP => ok(self.cnr_init_drag(hwnd, mp1, CN_PICKUP)),
            _ => return None,
        })
    }

    /// [`Self::container_message`]'s messages of records: allocated, inserted, removed, queried, emphasized; `None` for another.
    fn cnr_record_message(&self, c: &CnrCall) -> Option<ApiResult> {
        let CnrCall { hwnd, msg, mp1, mp2, core, .. } = *c;
        let fail = |code: u32| c.fail(self, code);
        // The answer `v` of a message whose parameters are refused.
        let invalid = |v: u32| { fail(PMERR_INVALID_PARAMETERS); Some(ApiResult::Normal(v)) };
        let ok = |b: bool| ApiResult::Normal(b as u32);
        let lo = c.mp2 & 0xFFFF;
        let hi = (c.mp2 >> 16) as u16;
        Some(match msg {
            // mp1 = cbRecordData, mp2 = number of records.
            CM_ALLOCRECORD => {
                if mp1 > MAX_RECORD_DATA || lo == 0 { return invalid(0); }
                let first = self.cnr_alloc(hwnd, ItemKind::Record, core + mp1, core, lo, self.rc(RC_NEXT));
                if first == 0 { fail(PMERR_INSUFFICIENT_MEMORY); }
                ApiResult::Normal(first)
            }
            CM_ALLOCDETAILFIELDINFO => {
                let size = self.cnr_size(FIELDINFO_SIZE, cnr::FIELDINFO);
                if mp1 & 0xFFFF == 0 { return invalid(0); }
                let first = self.cnr_alloc(hwnd, ItemKind::Field, size, size, mp1 & 0xFFFF, self.fio(FI_NEXT));
                if first == 0 { fail(PMERR_INSUFFICIENT_MEMORY); }
                ApiResult::Normal(first)
            }
            // mp1 = array of records, mp2 = count.
            CM_FREERECORD => {
                let Some(recs) = self.read_ptr_array(mp1, lo).filter(|r| !r.is_empty()) else { return invalid(0) };
                if self.with_cnr(hwnd, |s, _| recs.iter().any(|&r| s.is_inserted(r))) == Some(true)
                    || recs.iter().any(|&r| self.inserted_elsewhere(r, hwnd)) {
                    fail(PMERR_RECORD_CURRENTLY_INSERTED);
                    return Some(ok(false));
                }
                if !self.cnr_free(hwnd, &recs, ItemKind::Record) { return invalid(0); }
                ok(true)
            }
            CM_FREEDETAILFIELDINFO => {
                let Some(fis) = self.read_ptr_array(mp1, lo).filter(|f| !f.is_empty()) else { return invalid(0) };
                if self.with_cnr(hwnd, |s, _| fis.iter().any(|f| s.fields.contains(f))) == Some(true) {
                    fail(PMERR_FI_CURRENTLY_INSERTED);
                    return Some(ok(false));
                }
                if !self.cnr_free(hwnd, &fis, ItemKind::Field) { return invalid(0); }
                ok(true)
            }
            // mp1 = first record (chained), mp2 = PRECORDINSERT.
            CM_INSERTRECORD | CM_INSERTRECORDARRAY => {
                // A RECORDINSERT, at the program's width.
                let Some(ri) = self.read_cnr_words(mp2, RECORDINSERT_WORDS, cnr::RECORDINSERT) else { return invalid(0) };
                let rd = |o: u32| ri[(o / 4) as usize];
                let (order, parent, inval, n) = (rd(RI_ORDER), rd(RI_PARENT), rd(RI_INVALIDATE), rd(RI_COUNT));
                let zorder = rd(RI_ZORDER);
                let min_cb = self.cnr_size(self.with_cnr(hwnd, |s, _| s.core_size()).unwrap_or(MINIRECORDCORE_SIZE), cnr::RECORDCORE);
                let recs = if msg == CM_INSERTRECORD { self.read_chain(mp1, n, self.rc(RC_NEXT), min_cb) } else { self.read_ptr_array(mp1, n) };
                // Each a record of this container's kind: a MINIRECORDCORE
                // among full ones is read past its end.
                let of_kind = |r: &u32| self.guest_read::<u32>(*r).is_some_and(|cb| cb >= min_cb);
                let Some(recs) = recs.filter(|r| !r.is_empty() && r.iter().all(of_kind)) else { return invalid(0) };
                let shown = self.cnr_first_shown(hwnd);
                // Another container's records may be inserted here too:
                // shared, the same memory (ADR-0043 addendum 2026-12-11).
                // Their owners found and the records inserted under one
                // lock (ADR-0191; code review 2026-12-12: an owner destroyed
                // in between left this container with freed records).
                let inserted = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let own: HashSet<u32> = wm.get_window(hwnd).and_then(|w| w.container.as_deref())
                        .map(|s| recs.iter().copied().filter(|&r| s.is_record(r)).collect()).unwrap_or_default();
                    let foreign: HashMap<u32, u32> = recs.iter().filter(|r| !own.contains(r)).filter_map(|&r| {
                        wm.windows_by_handle().find(|(h, w)| *h != hwnd && w.container.as_deref().is_some_and(|c| c.is_record(r)))
                            .map(|(h, _)| (r, h))
                    }).collect();
                    wm.get_window_mut(hwnd).and_then(|w| Some((w.style, w.container.as_deref_mut()?))).map(|(style, s)| {
                        s.insert_shared(&recs, order, parent, &foreign).map(|c| {
                            self.take_views(s, style, &recs, &foreign);
                            // zOrder CMA_BOTTOM: under the others (CMA_TOP: on top).
                            if zorder == CMA_BOTTOM { s.lower(&recs); }
                            // An array's: the root records alone are counted.
                            (if msg == CM_INSERTRECORD { c } else { s.root_count() }, s.info.sort_record)
                        })
                    })
                };
                match inserted {
                    // With a sort function (CNRINFO.pSortRecord) the
                    // parent's children are sorted before the call returns.
                    Some(Ok((count, sort))) if sort != 0 => self.cnr_start_sort(hwnd, sort, 0, Some(parent), SortEnd { ret: count, keep: true, first: shown }),
                    Some(Ok((count, _))) => {
                        self.cnr_autoposition(hwnd);
                        self.cnr_show_first(hwnd, shown);
                        if inval != 0 { self.repaint_control(hwnd); }
                        ApiResult::Normal(count)
                    }
                    Some(Err(CnrError::Inserted)) => { fail(PMERR_RECORD_CURRENTLY_INSERTED); ApiResult::Normal(0) }
                    _ => return invalid(0),
                }
            }
            // mp1 = array, mp2 = MPFROM2SHORT(count (0 = all), CMA_FREE | CMA_INVALIDATE).
            CM_REMOVERECORD => {
                let all = lo == 0;
                let recs = if all { self.with_cnr(hwnd, |s, _| s.records.iter().map(|&(r, _)| r).collect::<Vec<_>>()) }
                           else { self.read_ptr_array(mp1, lo) };
                let Some(recs) = recs else { return invalid(u32::MAX) };
                if self.with_cnr(hwnd, |s, _| s.removal(&recs).is_ok()) != Some(true) { return invalid(u32::MAX); }
                // A direct edit of a record that goes ends first, discarded,
                // so nothing is written through it once it is freed; target
                // emphasis on it goes too (code review 2026-12-04).
                let shown = self.cnr_first_shown(hwnd);
                let editing = self.with_cnr(hwnd, |s, _| s.edit.as_ref().map(|e| e.rec)).flatten();
                if editing.is_some_and(|r| all || recs.contains(&r)) {
                    self.cnr_close_edit(hwnd, false);
                }
                let Some(Ok(gone)) = self.with_cnr(hwnd, |s, _| {
                    let gone = s.removal(&recs)?;
                    s.remove(&gone);
                    if matches!(s.target, Some(TargetEmph::Record(r) | TargetEmph::After(r)) if gone.contains(&r)) {
                        s.target = None;
                    }
                    Ok::<_, CnrError>(gone)
                }) else { return invalid(u32::MAX) };
                for &r in &gone {
                    let at = r.wrapping_add(RC_ATTR);
                    if let Some(a) = self.guest_read::<u32>(at) { self.write_out::<u32>(at, a & !(CRA_SELECTED | CRA_CURSORED)); }
                }
                if hi & CMA_FREE != 0 {
                    // A shared record is freed by the container that
                    // allocated it, once no container holds it.
                    let mut by_owner: HashMap<u32, Vec<u32>> = HashMap::new();
                    for &r in &gone {
                        if self.inserted_elsewhere(r, hwnd) { continue; }
                        if let Some(owner) = self.record_owner(r) { by_owner.entry(owner).or_default().push(r); }
                    }
                    for (owner, recs) in by_owner { self.cnr_free(owner, &recs, ItemKind::Record); }
                }
                self.cnr_autoposition(hwnd);
                self.cnr_show_first(hwnd, shown);
                self.cnr_clamp_top(hwnd);
                if hi & CMA_INVALIDATE != 0 { self.repaint_control(hwnd); }
                ApiResult::Normal(self.with_cnr(hwnd, |s, _| s.root_count()).unwrap_or(0))
            }
            // mp1 = reference record, mp2 = MPFROM2SHORT(cmd, order): the
            // stacking (CMA_ZORDER) is the icon view's only, else item order.
            CM_QUERYRECORD => match self.with_cnr(hwnd, |s, _| {
                let stacked = u32::from(hi) & CMA_ZORDER != 0 && view_of(s.info.window_attr) == View::Icon;
                let views = s.views.clone();
                s.query_shown(mp1, lo, stacked, &|r| views.get(&r).is_none_or(|v| v.attr & CRA_FILTERED == 0))
            }) {
                Some(Ok(r)) => ApiResult::Normal(r),
                _ => return invalid(u32::MAX),
            },
            // mp1 = start after (CMA_FIRST = from the start), mp2 = emphasis mask.
            CM_QUERYRECORDEMPHASIS => match self.with_cnr(hwnd, |s, _| s.next_with(mp1, lo)) {
                Some(Ok(r)) => ApiResult::Normal(r),
                _ => return invalid(u32::MAX),
            },
            // mp1 = record, mp2 = MPFROM2SHORT(on, emphasis).
            CM_SETRECORDEMPHASIS => {
                // The cursor goes to a record; it is not taken from all.
                if lo == 0 && u32::from(hi) & CRA_CURSORED != 0 { return invalid(0); }
                if !self.cnr_set_emphasis(hwnd, mp1, lo != 0, u32::from(hi)) { return invalid(0); }
                if u32::from(hi) & CRA_CURSORED != 0 && lo != 0 { self.cnr_follow(hwnd, mp1, ScrollBy::Program); }
                self.repaint_control(hwnd);
                ok(true)
            }
            CM_INVALIDATERECORD | CM_INVALIDATEDETAILFIELDINFO => {
                if msg == CM_INVALIDATERECORD {
                    let place = hi & (CMA_NOREPOSITION | CMA_REPOSITION | CMA_TEXTCHANGED);
                    if place.count_ones() > 1 { return invalid(0); }
                    let Some(listed) = self.cnr_listed(hwnd, mp1, lo) else { return invalid(0) };
                    // Erased records come back, and what the program wrote
                    // in the records counts.
                    self.with_cnr(hwnd, |s, style| {
                        for r in &listed { s.erased.remove(r); }
                        self.take_views(s, style, &listed, &HashMap::new());
                    });
                    if place != CMA_NOREPOSITION { self.cnr_autoposition(hwnd); }
                }
                self.cnr_clamp_top(hwnd);
                ok(self.repaint_control(hwnd))
            }
            // mp1 = array of records, mp2 = count (0 = all): they get the
            // flRecordAttr and ptlIcon they have in this container.
            CM_QUERYRECORDINFO => {
                let Some(listed) = self.cnr_listed(hwnd, mp1, lo) else { return invalid(0) };
                self.with_cnr(hwnd, |s, _| for r in listed {
                    let Some(v) = s.views.get(&r).copied() else { continue };
                    self.set_rec_attr(s, r, v.attr);
                    self.set_rec_place(s, r, v.at);
                });
                ok(true)
            }
            _ => return None,
        })
    }

    /// [`Self::container_message`]'s messages of the container's information and the details view's fields; `None` for another.
    fn cnr_field_message(&self, c: &CnrCall) -> Option<ApiResult> {
        let CnrCall { hwnd, mp1, mp2, .. } = *c;
        let fail = |code: u32| c.fail(self, code);
        let invalid = |v: u32| { fail(PMERR_INVALID_PARAMETERS); Some(ApiResult::Normal(v)) };
        let ok = |b: bool| ApiResult::Normal(b as u32);
        let lo = c.mp2 & 0xFFFF;
        let hi = (c.mp2 >> 16) as u16;
        Some(match c.msg {
            // mp1 = PCNRINFO, mp2 = bytes to copy.
            CM_QUERYCNRINFO => {
                let Some(words) = self.with_cnr(hwnd, |s, _| s.info.words(s.records.len() as u32, s.fields.len() as u32))
                else { return invalid(0) };
                let words = self.cnr_block(words.to_vec(), cnr::CNRINFO, true);
                let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                let n = (mp2 as usize).min(bytes.len());
                if mp1 == 0 || self.write_bytes_at(self.alias_ptr(mp1), &bytes[..n]).is_none() { return invalid(0); }
                ApiResult::Normal(n as u32)
            }
            // mp1 = PCNRINFO, mp2 = CMA_* flags.
            CM_SETCNRINFO => {
                let Some(raw) = self.read_cnr_words(mp1, CNRINFO_WORDS, cnr::CNRINFO) else { return invalid(0) };
                let mut w = [0u32; CNRINFO_WORDS];
                w.copy_from_slice(&raw);
                // Another view begins at its top; else what is shown stays.
                let sort = self.with_cnr(hwnd, |s, _| {
                    let before = s.info;
                    s.info.set_from(&w, mp2);
                    let shape = |attr: u32| (view_of(attr), attr & CV_FLOW);
                    if shape(before.window_attr) != shape(s.info.window_attr) { s.top = 0; }
                    (s.info.sort_record != before.sort_record).then_some(s.info.sort_record)
                }).flatten().unwrap_or(0);
                self.cnr_clamp_top(hwnd);
                // Another sort function sorts what is there at once.
                if sort != 0 { return Some(self.cnr_start_sort(hwnd, sort, 0, None, SortEnd { ret: 1, keep: true, first: None })); }
                if mp2 & (CMA_FLWINDOWATTR | CMA_CNRTITLE) != 0 { self.cnr_autoposition(hwnd); }
                self.repaint_control(hwnd);
                ok(true)
            }
            // mp1 = first field info (chained), mp2 = PFIELDINFOINSERT.
            CM_INSERTDETAILFIELDINFO => {
                let Some(fii) = self.read_cnr_words(mp2, FIELDINFOINSERT_WORDS, cnr::FIELDINFOINSERT) else { return invalid(0) };
                let rd = |o: u32| fii[(o / 4) as usize];
                let (order, inval, n) = (rd(FII_ORDER), rd(FII_INVALIDATE), rd(FII_COUNT));
                let min_cb = self.cnr_size(FIELDINFO_SIZE, cnr::FIELDINFO);
                let Some(fis) = self.read_chain(mp1, n, self.fio(FI_NEXT), min_cb) else { return invalid(0) };
                match self.with_cnr(hwnd, |s, _| s.insert_fields(&fis, order)) {
                    Some(Ok(count)) => {
                        if inval != 0 { self.repaint_control(hwnd); }
                        ApiResult::Normal(count)
                    }
                    Some(Err(CnrError::Inserted)) => { fail(PMERR_FI_CURRENTLY_INSERTED); ApiResult::Normal(0) }
                    _ => return invalid(0),
                }
            }
            CM_QUERYDETAILFIELDINFO if mp2 & 0xFFFF == QUERY_DATA_WIDTH => {
                let Some(snap) = self.snapshot(hwnd).filter(|s| s.fields.iter().any(|&(f, _)| f == mp1)) else { return invalid(u32::MAX) };
                let fl_data = self.guest_read::<u32>(mp1.wrapping_add(self.fio(FI_FLDATA))).unwrap_or(0);
                let font = Painter::new(self, 0, hwnd).font();
                ApiResult::Normal(self.column_data_width(hwnd, &snap, font, mp1, fl_data) as u32)
            }
            CM_QUERYDETAILFIELDINFO => match self.with_cnr(hwnd, |s, _| s.query_field(mp1, mp2 & 0xFFFF)) {
                Some(Ok(f)) => ApiResult::Normal(f),
                _ => return invalid(u32::MAX),
            },
            // mp1 = array, mp2 = MPFROM2SHORT(count (0 = all), CMA_FREE | CMA_INVALIDATE).
            CM_REMOVEDETAILFIELDINFO => {
                let fis = if lo == 0 { self.with_cnr(hwnd, |s, _| s.fields.clone()) } else { self.read_ptr_array(mp1, lo) };
                let Some(fis) = fis else { return invalid(u32::MAX) };
                let gone: HashSet<u32> = fis.iter().copied().collect();
                let all_there = |s: &CnrState| s.fields.iter().filter(|f| gone.contains(f)).count() == gone.len();
                if self.with_cnr(hwnd, |s, _| all_there(s)) != Some(true) { return invalid(u32::MAX); }
                // A heading or a cell of a column that goes: its edit ends
                // first, discarded, as a record's (CM_REMOVERECORD).
                let editing = self.with_cnr(hwnd, |s, _| s.edit.as_ref().map(|e| e.fi)).flatten();
                if editing.is_some_and(|f| f != 0 && gone.contains(&f)) { self.cnr_close_edit(hwnd, false); }
                let removed = self.with_cnr(hwnd, |s, _| {
                    if !all_there(s) { return false; }
                    s.fields.retain(|f| !gone.contains(f));
                    true
                });
                if removed != Some(true) { return invalid(u32::MAX); }
                if hi & CMA_FREE != 0 { self.cnr_free(hwnd, &fis, ItemKind::Field); }
                if hi & CMA_INVALIDATE != 0 { self.repaint_control(hwnd); }
                ApiResult::Normal(self.with_cnr(hwnd, |s, _| s.fields.len() as u32).unwrap_or(0))
            }
            _ => return None,
        })
    }

    /// [`Self::container_message`]'s messages of scrolling; `None` for another.
    fn cnr_scroll_message(&self, c: &CnrCall) -> Option<ApiResult> {
        let CnrCall { hwnd, mp1, mp2, .. } = *c;
        let ok = |b: bool| ApiResult::Normal(b as u32);
        let invalid = |v: u32| { c.fail(self, PMERR_INVALID_PARAMETERS); Some(ApiResult::Normal(v)) };
        Some(match c.msg {
            // mp1 = CMA_VERTICAL / CMA_HORIZONTAL, mp2 = pels, down or to
            // the right above 0.
            CM_SCROLLWINDOW => {
                let Some(snap) = self.snapshot(hwnd) else { return invalid(0) };
                let pels = i64::from(mp2 as i32);
                match (mp1 & 0xFFFF, snap.view()) {
                    (CMA_VERTICAL, View::Icon) => self.cnr_scroll_icons(hwnd, &snap, i64::from(snap.icon_scroll().0) + pels),
                    // A flowed view has no more below, only to the right.
                    (CMA_VERTICAL, _) if snap.flow() => {}
                    (CMA_VERTICAL, _) => {
                        let rows = rows_for(pels, i64::from(snap.frame().row_h));
                        self.cnr_scroll_to(hwnd, &snap, snap.top as i64 + rows, ScrollBy::Program);
                    }
                    (CMA_HORIZONTAL, View::Icon) => { self.cnr_hscroll(hwnd, &snap, 0, i64::from(snap.icon_xscroll().0) + pels); }
                    // The left (or only) pane.
                    (CMA_HORIZONTAL, View::Detail) => {
                        let pos = snap.panes().first().map_or(0, |p| p.off);
                        self.cnr_hscroll(hwnd, &snap, 0, i64::from(pos) + pels);
                    }
                    (CMA_HORIZONTAL, _) if snap.flow() => {
                        let to = self.flow_scrolled(hwnd, &snap, pels);
                        self.cnr_scroll_to(hwnd, &snap, to, ScrollBy::Program);
                    }
                    // The other views show no more to a side.
                    (CMA_HORIZONTAL, _) => {}
                    _ => return invalid(0),
                }
                ok(true)
            }
            // mp1 = CMA_LEFT / CMA_RIGHT, the pane of a split details view;
            // mp2 = pels, to the right above 0.
            CM_HORZSCROLLSPLITWINDOW => {
                let pane = match mp1 & 0xFFFF { CMA_LEFT => 0, CMA_RIGHT => 1, _ => return invalid(0) };
                let Some(snap) = self.snapshot(hwnd).filter(|s| s.view() == View::Detail) else { return invalid(0) };
                let panes = snap.panes();
                let Some(p) = panes.get(pane).filter(|_| panes.len() == 2) else { return invalid(0) };
                ok(self.cnr_hscroll(hwnd, &snap, pane, i64::from(p.off) + i64::from(mp2 as i32)))
            }
            // From a horizontal scroll bar: mp1 = its id, mp2 = MPFROM2SHORT(slider, SB_*).
            WM_HSCROLL => {
                let Some(snap) = self.snapshot(hwnd) else { return Some(ok(false)) };
                let pane = usize::from(mp1 & 0xFFFF == CID_RIGHTHSCROLL);
                let (pos, page) = match snap.view() {
                    View::Icon => (snap.icon_xscroll().0, snap.frame().rows.2),
                    _ => snap.panes().get(pane).map_or((0, 0), |p| (p.off, p.w)),
                };
                let (pos, page) = (i64::from(pos), i64::from(page.max(1)));
                let to = match mp2 >> 16 {
                    SB_LINELEFT => pos - i64::from(H_LINE),
                    SB_LINERIGHT => pos + i64::from(H_LINE),
                    SB_PAGELEFT => pos - page,
                    SB_PAGERIGHT => pos + page,
                    SB_SLIDERTRACK | SB_SLIDERPOSITION => i64::from(mp2 as u16 as i16),
                    _ => return Some(ok(false)),
                };
                ok(self.cnr_hscroll(hwnd, &snap, pane, to))
            }
            // From the vertical scroll bar: mp2 = MPFROM2SHORT(slider, SB_*).
            WM_VSCROLL => {
                let Some(snap) = self.snapshot(hwnd) else { return Some(ok(false)) };
                if snap.view() == View::Icon {
                    // The icon view scrolls by pels.
                    let (pos, page) = (i64::from(snap.icon_scroll().0), i64::from(snap.frame().rows.3.max(1)));
                    let to = match mp2 >> 16 {
                        SB_LINEUP => pos - i64::from(LINE_H),
                        SB_LINEDOWN => pos + i64::from(LINE_H),
                        SB_PAGEUP => pos - page,
                        SB_PAGEDOWN => pos + page,
                        SB_SLIDERTRACK | SB_SLIDERPOSITION => i64::from(mp2 as u16 as i16),
                        _ => return Some(ok(false)),
                    };
                    self.cnr_scroll_icons(hwnd, &snap, to);
                    return Some(ok(true));
                }
                let page = snap.frame().capacity().saturating_sub(1).max(1) as i64;
                let top = snap.top as i64;
                let to = match mp2 >> 16 {
                    SB_LINEUP => top - 1,
                    SB_LINEDOWN => top + 1,
                    SB_PAGEUP => top - page,
                    SB_PAGEDOWN => top + page,
                    SB_SLIDERTRACK | SB_SLIDERPOSITION => i64::from(mp2 as u16 as i16),
                    _ => return Some(ok(false)),
                };
                self.cnr_scroll_to(hwnd, &snap, to, ScrollBy::User);
                ok(true)
            }
            _ => return None,
        })
    }

    /// [`Self::container_message`]'s messages of sorting, editing, filtering, the tree, arrangement, the grid and the viewport; `None` for another.
    fn cnr_view_message(&self, c: &CnrCall) -> Option<ApiResult> {
        let CnrCall { hwnd, msg, mp1, mp2, style, mini, .. } = *c;
        let fail = |code: u32| c.fail(self, code);
        let invalid = |v: u32| { fail(PMERR_INVALID_PARAMETERS); Some(ApiResult::Normal(v)) };
        let ok = |b: bool| ApiResult::Normal(b as u32);
        let lo = c.mp2 & 0xFFFF;
        let hi = (c.mp2 >> 16) as u16;
        Some(match msg {
            // mp1 = comparison function, mp2 = pStorage.
            CM_SORTRECORD => {
                if mp1 == 0 || self.with_cnr(hwnd, |s, _| s.records.len()).unwrap_or(0) < 2 {
                    fail(PMERR_COMPARISON_FAILED);
                    return Some(ok(false));
                }
                self.cnr_start_sort(hwnd, mp1, mp2, None, SortEnd { ret: 1, keep: false, first: None })
            }
            // mp1 = PCNREDITDATA (pRecord, pFieldInfo, id), mp2 = 0.
            CM_OPENEDIT => {
                let Some(ced) = self.read_cnr_words(mp1, CNREDITDATA_WORDS, cnr::CNREDITDATA) else {
                    fail(PMERR_INVALID_PARAMETERS);
                    return Some(ok(false));
                };
                let rd = |o: u32| ced[(o / 4) as usize];
                let opened = self.cnr_open_edit(hwnd, style, rd(CED_RECORD), rd(CED_FIELD), rd(CED_ID));
                if !opened { fail(PMERR_INVALID_PARAMETERS); }
                ok(opened)
            }
            CM_CLOSEEDIT => ok(self.cnr_close_edit(hwnd, true)),
            // mp1 = filter function (NULL: show every record), mp2 = pStorage.
            CM_FILTER => {
                self.cnr_start_filter(hwnd, mp1, mp2)
            }
            // mp1 = record (NULL: every record).
            CM_EXPANDTREE | CM_COLLAPSETREE => {
                if !self.cnr_expand(hwnd, mp1, msg == CM_EXPANDTREE) { return invalid(0); }
                ok(true)
            }
            // mp1 = PSEARCHSTRING, mp2 = start after (CMA_FIRST = from the start).
            CM_SEARCHSTRING => match self.cnr_search(hwnd, mini, mp1, mp2) {
                Some(r) => ApiResult::Normal(r),
                None => return invalid(u32::MAX),
            },
            // mp1 = PRECTL out, mp2 = PQUERYRECORDRECT.
            CM_QUERYRECORDRECT => {
                let Some(qrr) = self.read_cnr_words(mp2, QUERYRECORDRECT_WORDS, cnr::QUERYRECORDRECT) else { return invalid(0) };
                let rd = |o: u32| qrr[(o / 4) as usize];
                let (rec, right, extent) = (rd(QRR_RECORD), rd(QRR_RIGHT) != 0, rd(QRR_EXTENT));
                let rect = self.snapshot(hwnd).and_then(|snap| self.record_rect(hwnd, &snap, rec, right, extent));
                // Of a record that is not shown: an empty one.
                let written = self.write_rectl_at(self.alias_ptr(mp1), rectl(rect.unwrap_or_default()));
                if !written || rect.is_none() { return invalid(0); }
                ok(true)
            }
            // mp1 = search after (CMA_FIRST = from the start), mp2 = PQUERYRECFROMRECT.
            CM_QUERYRECORDFROMRECT => match self.cnr_record_from_rect(hwnd, mp1, mp2) {
                Some(r) => ApiResult::Normal(r),
                None => return invalid(u32::MAX),
            },
            // mp1 = CMA_ARRANGESTANDARD, mp2 = 0 (or Warpine's own
            // CMA_ARRANGESELECTED: the selected records alone); mp1 =
            // CMA_ARRANGEGRID, mp2 = its pattern (0: CMA_TOP); mp1 =
            // CMA_ARRANGESELECTED, mp2 = CMA_HORIZONTAL or CMA_VERTICAL.
            CM_ARRANGE if mp1 == CMA_ARRANGESELECTED => {
                let placing = match mp2 {
                    CMA_HORIZONTAL => Placing::Across,
                    CMA_VERTICAL => Placing::Down,
                    _ => return invalid(0),
                };
                ok(self.cnr_ask_place(c.vcpu, hwnd, placing))
            }
            CM_ARRANGE => {
                let pattern = match (mp1, mp2) {
                    (CMA_ARRANGESTANDARD, 0 | CMA_ARRANGESELECTED) => Arrange::Standard,
                    (CMA_ARRANGEGRID, 0 | CMA_TOP) => Arrange::Top,
                    (CMA_ARRANGEGRID, CMA_BOTTOM) => Arrange::Bottom,
                    (CMA_ARRANGEGRID, CMA_LEFT) => Arrange::Left,
                    (CMA_ARRANGEGRID, CMA_RIGHT) => Arrange::Right,
                    (CMA_ARRANGEGRID, CMA_PERIMETER) => Arrange::Perimeter,
                    (CMA_ARRANGEGRID, CMA_USER) => Arrange::User,
                    _ => return invalid(0),
                };
                ok(self.cnr_arrange(hwnd, pattern, pattern == Arrange::Standard && mp2 == CMA_ARRANGESELECTED))
            }
            // mp1 = PGRIDINFO in, mp2 = bRepaint. With pGrid, its squares'
            // marks (cxGrid / cyGrid ignored); else the square cxGrid ×
            // cyGrid, Warpine's when both are 0.
            CM_SETGRIDINFO => {
                if mp1 == 0 || !self.cnr_set_grid(hwnd, mp1, mp2 != 0) { return invalid(0); }
                ok(true)
            }
            // mp1 = PGRIDINFO in / out: the square, the rows and columns of
            // the work area, their count, and with pGrid each square.
            CM_QUERYGRIDINFO => {
                if mp1 == 0 || !self.cnr_query_grid(hwnd, mp1) { return invalid(0); }
                ok(true)
            }
            // A new size: the owner hears of a grid with other rows or
            // columns (CN_GRIDRESIZED), every square available again.
            WM_SIZE => {
                self.cnr_grid_resized(hwnd);
                self.cnr_autoposition(hwnd);
                return None;
            }
            super::pm_presparam::WM_PRESPARAMCHANGED => {
                if mp1 == super::pm_presparam::PP_FONTNAMESIZE { self.cnr_autoposition(hwnd); }
                return None;
            }
            // mp1 = bVisible: of the texts beside the pictures.
            CM_SETTEXTVISIBILITY => {
                self.cnr_close_edit(hwnd, false);
                self.with_cnr(hwnd, |s, _| s.text_hidden = mp1 == 0);
                self.cnr_clamp_top(hwnd);
                ok(self.repaint_control(hwnd))
            }
            // mp1 = record: the handle of its picture in this view.
            CM_QUERYDRAGIMAGE => {
                if self.with_cnr(hwnd, |s, _| s.is_inserted(mp1) || s.is_record(mp1)) != Some(true) { return invalid(0); }
                let attr = self.with_cnr(hwnd, |s, _| s.info.window_attr).unwrap_or(0);
                ApiResult::Normal(self.record_picture(mp1, attr, mini).map_or(0, |(h, _)| h))
            }
            // mp1 = records chained by preccNextRecord, mp2 = the point of
            // the drop on the desktop.
            CM_SNAPTOGRID => {
                let at = (i32::from(mp2 as u16 as i16), i32::from((mp2 >> 16) as u16 as i16));
                if !self.cnr_snap(hwnd, mp1, at) { return invalid(0); }
                ok(true)
            }
            // mp1 = record: erased from the view until it is invalidated.
            CM_ERASERECORD => {
                if self.with_cnr(hwnd, |s, _| s.is_inserted(mp1).then(|| s.erased.insert(mp1))).flatten().is_none() { return invalid(0); }
                ok(self.repaint_control(hwnd))
            }
            // mp1 = PTREEMOVE (preccMove, preccNewParent, pRecordOrder, flMoveSiblings).
            CM_MOVETREE => {
                // At the program's width (code review: a WE program's
                // TREEMOVE was read at the 32-bit layout).
                let Some(tm) = self.read_cnr_words(mp1, TREEMOVE_WORDS, cnr::TREEMOVE) else { return invalid(0) };
                let (rec, parent, order, sibs) = (tm[0], tm[1], tm[2], tm[3]);
                let moved = self.with_cnr(hwnd, |s, _| s.move_tree(rec, parent, order, sibs != 0)) == Some(Ok(()));
                if !moved { return invalid(0); }
                // The text edited is no longer where it is edited.
                self.cnr_close_edit(hwnd, true);
                self.cnr_clamp_top(hwnd);
                self.repaint_control(hwnd);
                ok(true)
            }
            // The context-menu gesture (button 2, Shift+F10) or help (F1)
            // on the container: the owner hears it with the record under
            // the pointer, or the cursored one from the keyboard.
            WM_CONTEXTMENU | WM_HELP => {
                let rec = if msg == WM_CONTEXTMENU && mp2 != super::pm_input::MENU_BY_KEY {
                    let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
                    self.snapshot(hwnd).and_then(|snap| self.record_at(hwnd, &snap, at).map(|i| snap.rows[i].0)).unwrap_or(0)
                } else {
                    self.cnr_cursored(hwnd)
                };
                let code = if msg == WM_CONTEXTMENU { CN_CONTEXTMENU } else { CN_HELP };
                self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
                    control: hwnd, kind: OwnerCallKind::ContainerValue { code: code as u16, mp2: rec },
                });
                ok(true)
            }
            // mp1 = PRECTL out, mp2 = MPFROM2SHORT(CMA_WINDOW / CMA_WORKSPACE, right split window).
            CM_QUERYVIEWPORTRECT => {
                let Some(snap) = self.snapshot(hwnd) else { return invalid(0) };
                let workspace = lo == u32::from(CMA_WORKSPACE);
                if !workspace && lo != u32::from(CMA_WINDOW) { return invalid(0); }
                let r = self.viewport(hwnd, &snap, hi != 0, workspace);
                if !self.write_rectl_at(self.alias_ptr(mp1), rectl(r)) { return invalid(0); }
                ok(true)
            }
            _ => return None,
        })
    }

    /// `CM_SEARCHSTRING`: the next record (after `after`, or from the
    /// first with `CMA_FIRST`) whose text in the asked view starts with
    /// (`fsPrefix`), contains or is (`CV_EXACTLENGTH`) the string;
    /// `Some(0)` for none. In the tree
    /// view the records below collapsed ones are searched too; the details
    /// view is every column's text.
    fn cnr_search(&self, hwnd: u32, mini: bool, pss: u32, after: u32) -> Option<u32> {
        let ss = self.read_cnr_words(pss, SEARCHSTRING_WORDS, cnr::SEARCHSTRING)?;
        let rd = |o: u32| ss[(o / 4) as usize];
        let (psz, prefix, case, usview) = (rd(SS_PSZ), rd(SS_PREFIX), rd(SS_CASE), rd(SS_VIEW));
        if psz == 0 { return None; }
        let view = view_of(usview);
        let snap = self.snapshot(hwnd)?;
        // (record, its size, for a details cell's bounds)
        let rows: Vec<(u32, u32)> = if view == View::Tree || snap.view() == View::Tree {
            let records = self.with_cnr(hwnd, |s, _| s.records.clone())?;
            let sizes: HashMap<u32, u32> = snap.rows.iter().copied().collect();
            tree_order(&records, &|_| true, &|r| snap.attr(r) & CRA_FILTERED == 0).into_iter()
                .filter(|&(_, depth, _)| view == View::Tree || depth == 0)
                .map(|(r, _, _)| (r, sizes.get(&r).copied().unwrap_or(0))).collect()
        } else { snap.rows.clone() };
        let start = if after == CMA_FIRST { 0 } else { rows.iter().position(|&(r, _)| r == after)? + 1 };
        let fold = |t: String| if case != 0 { t } else { t.to_lowercase() };
        let needle = fold(self.cnr_text(hwnd, psz));
        let exact = usview & CV_EXACTLENGTH != 0;
        let matches = |t: String| { let t = fold(t); if exact { t == needle } else if prefix != 0 { t.starts_with(&needle) } else { t.contains(&needle) } };
        let columns: Vec<(u32, u32)> = if view != View::Detail { Vec::new() } else {
            snap.fields.iter().map(|&(fi, _)| (fi, self.guest_read::<u32>(fi.wrapping_add(self.fio(FI_FLDATA))).unwrap_or(0)))
                .filter(|&(_, fl)| fl & CFA_INVISIBLE == 0).collect()
        };
        Some(rows[start..].iter().find(|&&(r, size)| {
            if view == View::Detail { columns.iter().any(|&(fi, fl)| matches(self.field_value(hwnd, r, size, fi, fl))) }
            else { matches(self.record_text(hwnd, r, view, mini)) }
        }).map_or(0, |&(r, _)| r))
    }

    /// The first record shown, when records that come or go before it are
    /// to leave it there: in a container that asks its owner for more
    /// (`CNRINFO.cDelta`), scrolled or just asked for the ones above.
    fn cnr_first_shown(&self, hwnd: u32) -> Option<u32> {
        self.with_cnr(hwnd, |s, _| s.info.delta != 0 && (s.top > 0 || s.asked_above) && view_of(s.info.window_attr) != View::Icon)
            .filter(|&keeps| keeps)?;
        self.with_cnr(hwnd, |s, _| s.shown_rows().get(s.top).copied()).flatten()
    }

    /// Show record `first` first again, if it is still there.
    fn cnr_show_first(&self, hwnd: u32, first: Option<u32>) {
        let Some(first) = first else { return };
        let there = self.with_cnr(hwnd, |s, _| {
            let i = s.shown_rows().iter().position(|&r| r == first)?;
            s.top = i;
            Some(())
        }).flatten();
        if there.is_some() { self.cnr_clamp_top(hwnd); }
    }

    /// Keep the first shown row within the records. Only a scrolled view
    /// is measured for it.
    fn cnr_clamp_top(&self, hwnd: u32) {
        if self.with_cnr(hwnd, |s, _| s.top) == Some(0) { return; }
        let Some(max) = self.snapshot(hwnd).map(|s| s.max_top()) else { return };
        self.with_cnr(hwnd, |s, _| s.top = s.top.min(max));
    }

    /// Scroll so that row `to` (clamped) is the first shown, telling the
    /// owner (`CN_SCROLL`, a `NOTIFYSCROLL` with the pels scrolled).
    fn cnr_scroll_to(&self, hwnd: u32, snap: &Snapshot, to: i64, by: ScrollBy) {
        let top = to.clamp(0, snap.max_top() as i64) as usize;
        if top != snap.top { self.cnr_scrolled(hwnd, snap, top); }
        self.cnr_ask_for_more(hwnd, snap, by);
    }

    /// Ask the owner for more records (`CN_QUERYDELTA`) when the user came
    /// near an end of those there are ([`delta_reached`]), or went to one
    /// with Home or End; `before`: as it was before the scrolling.
    fn cnr_ask_for_more(&self, hwnd: u32, before: &Snapshot, by: ScrollBy) {
        let delta = before.info.delta as usize;
        if delta == 0 || by == ScrollBy::Program { return; }
        let what = match by {
            ScrollBy::Home => Some(CMA_DELTAHOME),
            ScrollBy::End => Some(CMA_DELTAEND),
            ScrollBy::User | ScrollBy::Program => {
                let font = Painter::new(self, 0, hwnd).font();
                let shown = |snap: &Snapshot| {
                    let (_, placed) = self.placements(hwnd, snap, font);
                    Some((placed.first()?.0, placed.last()?.0))
                };
                let Some(now) = self.snapshot(hwnd) else { return };
                let (Some(old), Some(new)) = (shown(before), shown(&now)) else { return };
                delta_reached(now.rows.len(), delta, old, new)
            }
        };
        let Some(what) = what else { return };
        self.with_cnr(hwnd, |s, _| s.asked_above = what == CMA_DELTATOP);
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerNotify { code: CN_QUERYDELTA as u16, block: [hwnd, what, 0] },
        });
    }

    /// Row `top` is the first shown now: the owner told (`CN_SCROLL`).
    fn cnr_scrolled(&self, hwnd: u32, snap: &Snapshot, top: usize) {
        self.cnr_close_edit(hwnd, false);
        self.with_cnr(hwnd, |s, _| { s.top = top; s.asked_above = false; });
        let pels = (top as i64 - snap.top as i64) * i64::from(snap.frame().row_h);
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerNotify { code: CN_SCROLL as u16, block: [hwnd, pels as i32 as u32, CMA_VERTICAL] },
        });
        self.repaint_control(hwnd);
    }

    /// Where record `rec`'s text for a direct edit is: its `ppszText`, the
    /// `CNREDITDATA.id` and the text's rectangle — `None` when it cannot
    /// be edited: a read-only container (`CCS_READONLY`) or record
    /// (`CRA_RECORDREADONLY`), a record not shown, in the details view a
    /// field info that is not an inserted, writable (`CFA_FIREADONLY`)
    /// `CFA_STRING` column. Without a record, `id` asks for the container
    /// title or a column heading ([`Self::title_edit_target`]).
    fn edit_target(&self, hwnd: u32, style: u32, rec: u32, fi: u32, id: u32) -> Option<(u32, u32, Rect)> {
        if rec == 0 { return if style & CCS_READONLY == 0 { self.title_edit_target(hwnd, fi, id) } else { None }; }
        self.cnr_follow(hwnd, rec, ScrollBy::Program);
        let snap = self.snapshot(hwnd)?;
        let (i, ppsz) = self.record_edit_text(&snap, style, rec, fi)?;
        let font = Painter::new(self, 0, hwnd).font();
        let id = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.id);
        match snap.view() {
            View::Detail => {
                let col = snap.columns().into_iter().find(|c| c.fi == fi)?;
                let (_, placed) = self.placements(hwnd, &snap, font);
                let &(_, row) = placed.iter().find(|&&(k, _)| k == i)?;
                let id = if col.pane == 1 { CID_RIGHTDVWND } else { CID_LEFTDVWND };
                Some((ppsz, id, (col.x, row.1, col.w, row.3)))
            }
            view => {
                let rect = if view == View::Icon {
                    self.icon_items(&snap, font).into_iter().find(|&(k, _, _)| k == i).map(|(_, _, t)| t)?
                } else {
                    let (_, placed) = self.placements(hwnd, &snap, font);
                    let &(_, row) = placed.iter().find(|&&(k, _)| k == i)?;
                    let inset = snap.text_inset(i);
                    (row.0 + inset, row.1, row.2 - inset, row.3)
                };
                Some((ppsz, id, rect))
            }
        }
    }

    /// The shown row of record `rec` and its text's `ppszText` in the view
    /// of `snap`, when a direct edit may change it: [`Self::edit_target`]'s
    /// checks, which change nothing.
    fn record_edit_text(&self, snap: &Snapshot, style: u32, rec: u32, fi: u32) -> Option<(usize, u32)> {
        if style & CCS_READONLY != 0 { return None; }
        let i = snap.rows.iter().position(|&(r, _)| r == rec)?;
        if snap.attr(rec) & CRA_RECORDREADONLY != 0 || snap.hides_text() { return None; }
        let view = snap.view();
        if view != View::Detail {
            return (fi == 0).then(|| (i, rec.wrapping_add(self.rc(text_offset(view, snap.mini)))));
        }
        if !snap.fields.iter().any(|&(f, _)| f == fi) { return None; }
        let fl = self.guest_read::<u32>(fi.wrapping_add(self.fio(FI_FLDATA)))?;
        if fl & CFA_STRING == 0 || fl & (CFA_FIREADONLY | CFA_INVISIBLE) != 0 { return None; }
        let off = self.guest_read::<u32>(fi.wrapping_add(self.fio(FI_OFFSTRUCT)))?;
        if off.checked_add(self.ptr_bytes()).is_none_or(|end| end > snap.rows[i].1) { return None; }
        Some((i, rec.wrapping_add(off)))
    }

    /// Where the container title (`id` `CID_CNRTITLEWND`) or the heading of
    /// details-view column `fi` (`CID_LEFTCOLTITLEWND` /
    /// `CID_RIGHTCOLTITLEWND`) is for a direct edit: its `ppszText`, the
    /// window id (the heading's pane) and the rectangle. The title must be
    /// shown and not `CA_TITLEREADONLY`; its `PSZ` is put in a guest cell
    /// of the container (`CnrState::title_cell`), whose content becomes the
    /// title when the edit is kept. A heading must be shown, a text, and
    /// not `CFA_FITITLEREADONLY`; its `ppszText` is the field info's
    /// `pTitleData`.
    fn title_edit_target(&self, hwnd: u32, fi: u32, id: u32) -> Option<(u32, u32, Rect)> {
        let snap = self.snapshot(hwnd)?;
        let f = snap.frame();
        let attr = snap.info.window_attr;
        if id == CID_CNRTITLEWND {
            let rect = f.title.filter(|_| attr & CA_TITLEREADONLY == 0)?;
            let mut cell = self.with_cnr(hwnd, |c, _| c.title_cell)?;
            if cell == 0 {
                // One item, so no link is written (code review: an 8-byte
                // link at 4 ran past the cell for a WE program).
                cell = self.cnr_alloc(hwnd, ItemKind::Cell, 8, 0, 1, 0);
                if cell == 0 { return None; }
                self.with_cnr(hwnd, |c, _| c.title_cell = cell);
            }
            // The container's own cell (8 bytes: a pointer at either width).
            self.write_gptr(cell, snap.info.title);
            return Some((cell, CID_CNRTITLEWND, rect));
        }
        if id != CID_LEFTCOLTITLEWND && id != CID_RIGHTCOLTITLEWND { return None; }
        let hd = f.header?;
        let col = snap.columns().into_iter().find(|c| c.fi == fi)?;
        if (col.fl_title | col.fl_data) & CFA_FITITLEREADONLY != 0 || col.fl_title & CFA_BITMAPORICON != 0 { return None; }
        let id = if col.pane == 1 { CID_RIGHTCOLTITLEWND } else { CID_LEFTCOLTITLEWND };
        Some((fi.wrapping_add(self.fio(FI_TITLE)), id, (col.x, hd.1, col.w, hd.3)))
    }

    /// Start a direct edit of record `rec` (`fi`: the details-view column):
    /// an MLE (`CID_MLE`) over the text holding it, all selected, with the
    /// focus; the owner hears `CN_BEGINEDIT`. An edit in progress is kept
    /// first. FALSE when the text cannot be edited.
    fn cnr_open_edit(&self, hwnd: u32, style: u32, rec: u32, fi: u32, want_id: u32) -> bool {
        // Checked before the edit in progress ends and the view scrolls: a
        // refused message changes nothing (ADR-0193).
        let may = if rec == 0 {
            style & CCS_READONLY == 0 && self.title_edit_target(hwnd, fi, want_id).is_some()
        } else {
            self.snapshot(hwnd).is_some_and(|snap| self.record_edit_text(&snap, style, rec, fi).is_some())
        };
        if !may { return false; }
        self.cnr_close_edit(hwnd, true);
        let Some((ppsz, id, (x, y, w, h))) = self.edit_target(hwnd, style, rec, fi, want_id) else { return false };
        let text = self.cnr_text_in(hwnd, ppsz);
        let mle = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some((cnr_w, hmq)) = wm.get_window(hwnd).map(|c| (c.cx, c.hmq)) else { return false };
            let mle = match wm.find_child_by_id(hwnd, CID_MLE) {
                Some(m) => m,
                None => {
                    let m = wm.create_window(super::pm_controls::CLASS_MLE.to_string(), hwnd, hmq);
                    if let Some(c) = wm.get_window_mut(m) { (c.id, c.owner) = (CID_MLE, hwnd); }
                    m
                }
            };
            let Some(m) = wm.get_window_mut(mle) else { return false };
            let cx = w.max(EDIT_MIN_W).min((cnr_w - 2 * BORDER).max(1));
            let left = x.clamp(BORDER, (cnr_w - BORDER - cx).max(BORDER));
            (m.x, m.y, m.cx, m.cy, m.visible) = (left, y, cx, h.max(LINE_H + 4), true);
            m.style |= WS_VISIBLE;
            m.edit_anchor = 0;
            m.text = super::pm_mle::joined(&text);
            m.edit_caret = m.text.chars().count();
            mle
        };
        let s = EditSession { rec, fi, ppsz, id };
        self.with_cnr(hwnd, |c, _| c.edit = Some(s));
        self.queue_edit_note(hwnd, CN_BEGINEDIT, s.block(hwnd, 0));
        self.set_focus_window(mle);
        self.repaint_control(hwnd);
        true
    }

    /// End the direct edit of container `hwnd`, if one is in progress
    /// (FALSE otherwise). Kept (`save`): the owner is asked for room for
    /// the new text (`CN_REALLOCPSZ`, `cbText` counting the NUL), which is
    /// copied into `*ppszText` when it answers TRUE; then, and when
    /// discarded at once, `CN_ENDEDIT`. The MLE is hidden and the focus
    /// goes back to the container.
    pub(crate) fn cnr_close_edit(&self, hwnd: u32, save: bool) -> bool {
        let closed = self.cnr_end_edit(hwnd, save);
        if closed { self.set_focus_window(hwnd); }
        closed
    }

    /// Keep the edit of container `hwnd` after the focus has gone
    /// elsewhere, leaving the focus where it is.
    fn cnr_close_edit_keeping_focus(&self, hwnd: u32) -> bool {
        self.cnr_end_edit(hwnd, true)
    }

    /// [`Self::cnr_close_edit`] without moving the focus.
    fn cnr_end_edit(&self, hwnd: u32, save: bool) -> bool {
        let Some((session, there)) = self.with_cnr(hwnd, |c, _| c.edit.take().map(|e| {
            (e, (e.rec == 0 || c.is_inserted(e.rec)) && (e.fi == 0 || c.fields.contains(&e.fi)))
        })).flatten() else { return false };
        // A record shared from a container that is gone went with it: there
        // is no text to put this one into.
        let save = save && there;
        let text = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let mle = wm.find_child_by_id(hwnd, CID_MLE);
            mle.and_then(|m| wm.get_window_mut(m)).map(|m| {
                m.visible = false;
                m.style &= !WS_VISIBLE;
                super::pm_mle::broken(&std::mem::take(&mut m.text))
            }).unwrap_or_default()
        };
        if save {
            let mut bytes = super::codepage::cp_encode(&text, self.window_codepage(hwnd));
            bytes.truncate(MAX_RECORD_DATA as usize);
            let cb = bytes.len() as u32 + 1;
            self.with_cnr(hwnd, |c, _| c.edit_text = Some(bytes));
            self.queue_edit_note(hwnd, CN_REALLOCPSZ, session.block(hwnd, cb));
        } else {
            self.queue_edit_note(hwnd, CN_ENDEDIT, session.block(hwnd, 0));
        }
        self.repaint_control(hwnd);
        true
    }

    /// The owner answered `CN_REALLOCPSZ` (`block`: the `CNREDITDATA` sent)
    /// with `result`: TRUE copies the new text into the string `*ppszText`
    /// points to (at most `cbText` bytes with the NUL); then `CN_ENDEDIT`.
    pub(crate) fn container_realloc_done(&self, hwnd: u32, result: u32, block: [u32; 7]) {
        let text = self.with_cnr(hwnd, |c, _| c.edit_text.take()).flatten();
        let (rec, fi, ppsz, cb) = (block[2], block[3], block[4], block[5]);
        // The owner may have removed and freed what was edited meanwhile:
        // then nothing is written through it.
        let there = self.with_cnr(hwnd, |c, _| (rec == 0 || c.is_inserted(rec)) && (fi == 0 || c.fields.contains(&fi)))
            .unwrap_or(false);
        let result = if there { result } else { 0 };
        if result != 0 && let Some(mut bytes) = text {
            // At the end of a chain: the word is kept by the container (the
            // title's), not for ever (code review of round thirty-six).
            let ptr = super::we_alias::with_keeper(super::we_alias::Keeper::Window(hwnd), || self.read_gptr(ppsz)).unwrap_or(0);
            bytes.truncate(cb.saturating_sub(1) as usize);
            bytes.push(0);
            // The owner's string, at the end of the chain: no error to give.
            // (One in the reservation area through its stand-in.)
            if ptr != 0 && self.write_bytes_at(self.alias_ptr(ptr), &bytes).is_none() {
                tracing::warn!("container: the edited text could not be written at {ptr:#x}");
            }
            // The title: the string the cell now names (the owner may
            // have given it a new one).
            if block[2] == 0 && block[6] == CID_CNRTITLEWND {
                self.with_cnr(hwnd, |c, _| c.info.title = ptr);
            }
        }
        let mut end = block;
        end[5] = if result != 0 { cb } else { 0 };
        self.queue_edit_note(hwnd, CN_ENDEDIT, end);
        self.cnr_autoposition(hwnd);
        self.repaint_control(hwnd);
    }

    fn queue_edit_note(&self, hwnd: u32, code: u32, block: [u32; 7]) {
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerEdit { code: code as u16, block },
        });
    }

    /// Alt + button 1 at container point `mp1`: edit the text of the record
    /// there (in the icon view its text, in the details view the column),
    /// or the container title or column heading there.
    fn cnr_alt_click(&self, hwnd: u32, style: u32, mp1: u32) -> bool {
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let inside = |(rx, ry, rw, rh): Rect| at.0 >= rx && at.0 < rx + rw && at.1 >= ry && at.1 < ry + rh;
        let f = snap.frame();
        if f.title.is_some_and(inside) {
            return self.cnr_open_edit(hwnd, style, 0, 0, CID_CNRTITLEWND);
        }
        if f.header.is_some_and(inside) {
            let Some(c) = snap.columns().into_iter().find(|c| at.0 >= c.x && at.0 < c.x + c.w
                && snap.panes().get(c.pane).is_some_and(|p| at.0 >= p.x && at.0 < p.x + p.w)) else { return false };
            return self.cnr_open_edit(hwnd, style, 0, c.fi, CID_LEFTCOLTITLEWND);
        }
        let Some(i) = self.record_at(hwnd, &snap, at) else { return false };
        let rec = snap.rows[i].0;
        let fi = if snap.view() == View::Detail {
            match snap.columns().into_iter().find(|c| at.0 >= c.x && at.0 < c.x + c.w
                && snap.panes().get(c.pane).is_some_and(|p| at.0 >= p.x && at.0 < p.x + p.w)) {
                Some(c) => c.fi,
                None => return false,
            }
        } else { 0 };
        self.cnr_open_edit(hwnd, style, rec, fi, 0)
    }

    /// A key for the direct-editing MLE `mle` of container `hwnd`: Esc
    /// discards the edit. `None`: the MLE handles the key.
    pub(super) fn container_edit_key(&self, hwnd: u32, mle: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let id = self.shared.window_mgr.lock_or_recover().get_window(mle).map_or(0, |w| w.id);
        let fs = mp1 & 0xFFFF;
        if id != CID_MLE || fs & KC_KEYUP != 0 || fs & KC_VIRTUALKEY == 0 || mp2 >> WM_CHAR_VKEY_SHIFT != VK_ESC {
            return None;
        }
        self.cnr_close_edit(hwnd, false).then_some(ApiResult::Normal(1))
    }

    /// Icon view: scroll so that `to` pels of workspace (clamped) are above
    /// the work area, telling the owner (`CN_SCROLL`).
    fn cnr_scroll_icons(&self, hwnd: u32, snap: &Snapshot, to: i64) {
        let (pos, max) = snap.icon_scroll();
        let new = to.clamp(0, i64::from(max)) as i32;
        if new == pos { return; }
        self.cnr_close_edit(hwnd, false);
        let delta = new - pos;
        self.with_cnr(hwnd, |s, _| s.info.origin.1 = (s.info.origin.1 as i32).saturating_sub(delta) as u32);
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerNotify { code: CN_SCROLL as u16, block: [hwnd, delta as u32, CMA_VERTICAL] },
        });
        self.repaint_control(hwnd);
    }

    /// `CM_ARRANGE`: place the shown top-level records in `pattern`, rows
    /// from the upper left of the work area by default (see
    /// [`arrange_icons`]), writing their `ptlIcon`, and scroll back to the workspace origin.
    fn cnr_arrange(&self, hwnd: u32, pattern: Arrange, selected_only: bool) -> bool {
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let mut recs: Vec<u32> = if snap.view() == View::Icon { snap.rows.iter().map(|&(r, _)| r).collect() } else {
            let all = self.with_cnr(hwnd, |s, _| s.records.clone()).unwrap_or_default();
            all.into_iter().filter(|&(r, p)| p == 0 && snap.attr(r) & CRA_FILTERED == 0).map(|(r, _)| r).collect()
        };
        if selected_only {
            recs.retain(|&r| snap.attr(r) & CRA_SELECTED != 0);
        }
        let items = self.icon_texts(hwnd, &snap, &recs);
        let icon = icon_size(&CnrInfo { window_attr: CV_ICON | (snap.info.window_attr & CV_MINI), ..snap.info }, snap.mini);
        let rows = snap.plain_frame().rows;
        let places = match pattern {
            // The available grid squares in their order, the squares past
            // the grid after them.
            Arrange::User => {
                let Some(g) = self.cnr_grid(hwnd) else { return false };
                let unavail = self.with_cnr(hwnd, |s, _| s.unavail.clone()).unwrap_or_default();
                (1u32..).filter(|n| !unavail.contains(n)).take(recs.len()).map(|n| icon_in_square(n, &g, icon)).collect()
            }
            Arrange::Standard => arrange_icons(&items, icon, rows.2 - SCROLLBAR_W, rows.3, snap.info.line_spacing as i32,
                                               snap.line_h),
            _ => {
                let square = self.with_cnr(hwnd, |s, _| s.grid).flatten().unwrap_or_else(|| default_grid(icon, snap.line_h));
                arrange_grid(pattern, recs.len(), icon, square, rows.2 - SCROLLBAR_W, rows.3)
            }
        };
        self.with_cnr(hwnd, |s, _| {
            // Still here: another thread may have removed some.
            for (&r, &at) in recs.iter().zip(&places).filter(|(r, _)| s.inserted.contains(r)).collect::<Vec<_>>() {
                self.set_rec_place(s, r, at);
            }
            s.info.origin = (0, 0);
        });
        self.repaint_control(hwnd);
        true
    }

    /// The width and the number of lines of each of `recs`' texts in the
    /// icon view.
    fn icon_texts(&self, hwnd: u32, snap: &Snapshot, recs: &[u32]) -> Vec<(i32, usize)> {
        let font = Painter::new(self, 0, hwnd).font();
        recs.iter().map(|&r| {
            let text = if snap.text_hidden { String::new() } else { self.record_text(hwnd, r, View::Icon, snap.mini) };
            let lines: Vec<&str> = text.split('\n').take(64).collect();
            (lines.iter().map(|l| crate::gui::font::text_width(l.trim_end_matches('\r'), font)).max().unwrap_or(0), lines.len())
        }).collect()
    }

    /// `CM_ARRANGE(CMA_ARRANGESELECTED)`: the container waits for button 1
    /// to say where the selected records go; until then it has the capture
    /// and its pointer shows which way they will lie. FALSE in another
    /// view than the icon view, without a selected record, and while
    /// another window has the capture.
    fn cnr_ask_place(&self, tid: Option<u32>, hwnd: u32, placing: Placing) -> bool {
        let Some(snap) = self.snapshot(hwnd).filter(|s| s.view() == View::Icon) else { return false };
        if !snap.rows.iter().any(|&(r, _)| snap.attr(r) & CRA_SELECTED != 0) { return false; }
        let Some(tid) = tid else { return false };
        if !matches!(self.win_set_capture(tid, hwnd), ApiResult::Normal(1)) { return false; }
        self.with_cnr(hwnd, |s, _| s.placing = Some(placing));
        true
    }

    /// Esc ends a container's asking for a place ([`Self::cnr_ask_place`]),
    /// whichever window the key goes to: nothing moves. Whether the key
    /// (`mp1`, `mp2` of its `WM_CHAR`) was that.
    pub(super) fn container_key_ends_placing(&self, mp1: u32, mp2: u32) -> bool {
        if mp1 & (KC_VIRTUALKEY | KC_KEYUP) != KC_VIRTUALKEY || mp2 >> WM_CHAR_VKEY_SHIFT != VK_ESC { return false; }
        let hwnd = self.shared.window_mgr.lock_or_recover().capture.hwnd();
        let asked = hwnd != 0 && self.with_cnr(hwnd, |s, _| s.placing.take()).flatten().is_some();
        if asked { self.shared.window_mgr.lock_or_recover().set_capture(0); }
        asked
    }

    /// The pointer container `hwnd` shows while it asks for a place.
    pub(super) fn container_pointer(&self, hwnd: u32) -> Option<u32> {
        if self.shared.window_mgr.lock_or_recover().capture.hwnd() != hwnd { return None; }
        self.with_cnr(hwnd, |s, _| s.placing).flatten().map(|p| match p {
            Placing::Across => super::constants::SPTR_SIZEWE,
            Placing::Down => super::constants::SPTR_SIZENS,
        })
    }

    /// Button 1 was pressed at `mp1` while container `hwnd` asks for a
    /// place ([`Self::cnr_ask_place`]): the selected records go there, in
    /// a line from that point on, or from the square of the grid under it
    /// (`CV_GRID`). Outside the work area nothing moves. Whether it asked;
    /// not any more when the capture was lost since.
    fn cnr_place_selected(&self, hwnd: u32, mp1: u32) -> bool {
        let Some(placing) = self.with_cnr(hwnd, |s, _| s.placing.take()).flatten() else { return false };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.capture.hwnd() != hwnd { return false; }
            wm.set_capture(0);
        }
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let Some(snap) = self.snapshot(hwnd).filter(|s| s.view() == View::Icon) else { return true };
        let (rows, origin) = (snap.frame().rows, snap.origin());
        let inside = (rows.0..rows.0.saturating_add(rows.2)).contains(&at.0) && (rows.1..rows.1.saturating_add(rows.3)).contains(&at.1);
        if !inside { return true; }
        let to = ((at.0 - rows.0).saturating_add(origin.0), (at.1 - rows.1).saturating_add(origin.1));
        let recs: Vec<u32> = snap.rows.iter().map(|&(r, _)| r).filter(|&r| snap.attr(r) & CRA_SELECTED != 0).collect();
        let places: Vec<(i32, i32)> = if snap.info.window_attr & CV_GRID != 0 && let Some(g) = self.cnr_grid(hwnd) {
            let unavail = self.with_cnr(hwnd, |s, _| s.unavail.clone()).unwrap_or_default();
            let step = match placing { Placing::Across => 1, Placing::Down => g.cols.max(1) as usize };
            let first = g.square_at((i64::from(to.0), i64::from(to.1)));
            (first..=u32::MAX).step_by(step).filter(|n| !unavail.contains(n)).take(recs.len()).map(|n| icon_in_square(n, &g, snap.icon())).collect()
        } else {
            line_of_icons(placing, &self.icon_texts(hwnd, &snap, &recs), snap.icon(), to, snap.info.line_spacing as i32, snap.line_h)
        };
        self.with_cnr(hwnd, |s, _| for (&r, &at) in recs.iter().zip(&places) {
            if s.is_inserted(r) { self.set_rec_place(s, r, at); }
        });
        self.repaint_control(hwnd);
        true
    }

    /// `CM_SNAPTOGRID`: the records chained from `first` into the free
    /// squares of the grid from the one under `drop` (desktop coordinates)
    /// on, in the squares' order. `false` outside the grid view
    /// (`CV_GRID`), or when one is not shown here or comes twice.
    fn cnr_snap(&self, hwnd: u32, first: u32, drop: (i32, i32)) -> bool {
        let Some(snap) = self.snapshot(hwnd).filter(|s| s.view() == View::Icon && s.info.window_attr & CV_GRID != 0) else { return false };
        let Some(g) = self.cnr_grid(hwnd) else { return false };
        let shown: HashSet<u32> = snap.rows.iter().map(|&(r, _)| r).collect();
        let (mut recs, mut seen, mut next) = (Vec::new(), HashSet::new(), first);
        while next != 0 {
            if !shown.contains(&next) || !seen.insert(next) { return false; }
            recs.push(next);
            next = self.guest_read::<u32>(next.wrapping_add(self.rc(RC_NEXT))).unwrap_or(0);
        }
        if recs.is_empty() { return false; }
        let icon = snap.icon();
        let mut taken: HashSet<u32> = self.with_cnr(hwnd, |s, _| s.unavail.iter().copied().collect()).unwrap_or_default();
        taken.extend(snap.rows.iter().zip(&snap.icons).filter(|((r, _), _)| !seen.contains(r))
            .map(|(_, (at, _))| g.square_at((i64::from(at.0) + i64::from(icon.0 / 2), i64::from(at.1) + i64::from(icon.1 / 2)))));
        let Some((wx, wy)) = self.shared.window_mgr.lock_or_recover().window_origin(hwnd) else { return false };
        let (rows, origin) = (snap.frame().rows, snap.origin());
        let start = g.square_at((i64::from(drop.0) - i64::from(wx) - i64::from(rows.0) + i64::from(origin.0),
                               i64::from(drop.1) - i64::from(wy) - i64::from(rows.1) + i64::from(origin.1)));
        self.with_cnr(hwnd, |s, _| for (&r, n) in recs.iter().zip((start..=u32::MAX).filter(|n| !taken.contains(n))) {
            if s.is_inserted(r) { self.set_rec_place(s, r, icon_in_square(n, &g, icon)); }
        });
        self.repaint_control(hwnd);
        true
    }

    /// The container's grid: its square, rows and columns over the work
    /// area, and the work area's height.
    fn cnr_grid(&self, hwnd: u32) -> Option<Grid> {
        let snap = self.snapshot(hwnd)?;
        let square = self.with_cnr(hwnd, |s, _| s.grid).flatten().unwrap_or_else(|| default_grid(snap.icon(), snap.line_h));
        let rows = snap.frame().rows;
        let (r, c) = grid_dims(square, rows.2, rows.3);
        Some(Grid { square, rows: r, cols: c, height: rows.3 })
    }

    /// `CM_SETGRIDINFO` from the `GRIDINFO` at `gi`; `repaint`: the view
    /// drawn again at once (TODO(unverified): records are not moved; the
    /// Reference names repositioning only by its absence without it).
    fn cnr_set_grid(&self, hwnd: u32, gi: u32, repaint: bool) -> bool {
        // The GRIDINFO and its squares where the program has them.
        let gi = self.alias_ptr(gi);
        let rd16 = |o: u32| self.read_at::<u16>(gi.checked_add(u64::from(o))?).map(|v| i32::from(v as i16));
        let (Some(cx), Some(cy), Some(pgrid)) = (rd16(GI_CX), rd16(GI_CY), self.ptr_at(gi, u64::from(wide_offset(GI_PGRID, cnr::GRIDINFO, self.is_we()))))
        else { return false };
        if !pgrid.is_null() {
            // One GRIDSQUARE for each square of the grid: their marks.
            let Some(g) = self.cnr_grid(hwnd) else { return false };
            // In i64: a window 2^20 wide with one-pel squares has 2^40
            // (code review 2026-12-04: the i32 product overflowed).
            let count = usize::try_from(i64::from(g.rows) * i64::from(g.cols)).unwrap_or(0).min(MAX_GRID_SQUARES);
            let mut unavail = HashSet::new();
            let squares = pgrid;
            for k in 0..count as u64 {
                let at = k * u64::from(GRIDSQUARE_SIZE);
                let (Some(number), Some(state)) = (self.u32_at(squares, at), self.u32_at(squares, at + 4))
                else { return false };
                if number == 0 || number as usize > count || ![CMA_AVAIL, CMA_UNAVAIL].contains(&state) { return false; }
                if state == CMA_UNAVAIL { unavail.insert(number); }
            }
            self.with_cnr(hwnd, |s, _| s.unavail = unavail);
        } else if cx == 0 && cy == 0 {
            self.with_cnr(hwnd, |s, _| s.grid = None);
        } else if (1..=MAX_GRID).contains(&cx) && (1..=MAX_GRID).contains(&cy) {
            self.with_cnr(hwnd, |s, _| s.grid = Some((cx, cy)));
        } else {
            return false;
        }
        // The grid as it is now, so a later size tells of a change from it.
        if let Some(g) = self.cnr_grid(hwnd) {
            self.with_cnr(hwnd, |s, _| s.grid_dims = Some((g.rows, g.cols)));
        }
        if repaint { self.repaint_control(hwnd); }
        true
    }

    /// `CM_QUERYGRIDINFO` into the `GRIDINFO` at `gi`; with its pGrid, each
    /// square (number, mark, rectangle in the container window).
    fn cnr_query_grid(&self, hwnd: u32, gi: u32) -> bool {
        let Some(g) = self.cnr_grid(hwnd) else { return false };
        let count = u32::try_from(i64::from(g.rows) * i64::from(g.cols)).unwrap_or(u32::MAX);
        // The GRIDINFO and its squares where the program has them.
        let gi = self.alias_ptr(gi);
        // Room for so many squares, says the program: the window may have
        // grown since it asked.
        let room = self.read_at::<u32>(gi.checked_add(u64::from(GI_SQUARES)).unwrap_or(gi)).unwrap_or(0);
        let Some(squares) = self.ptr_at(gi, u64::from(wide_offset(GI_PGRID, cnr::GRIDINFO, self.is_we()))) else { return false };
        let told = if squares.is_null() { 0 } else { (count.min(room) as usize).min(MAX_GRID_SQUARES) as u32 };
        // Before anything is written (ADR-0193).
        if told != 0 && !self.output_ok_at(squares, (told * GRIDSQUARE_SIZE) as usize) { return false; }
        let w16 = |o: u32, v: i32| self.write_at::<u16>(gi.checked_add(u64::from(o))?, v.clamp(0, i32::from(i16::MAX)) as u16);
        if w16(GI_CX, g.square.0).and(w16(GI_CY, g.square.1)).and(w16(GI_ROWS, g.rows)).and(w16(GI_COLS, g.cols))
            .and(self.put_u32_at(gi, u64::from(GI_SQUARES), count)).is_none() {
            return false;
        }
        if told == 0 { return true; }
        let unavail = self.with_cnr(hwnd, |s, _| s.unavail.clone()).unwrap_or_default();
        (1..=told).all(|n| {
            let at = u64::from(n - 1) * u64::from(GRIDSQUARE_SIZE);
            let (l, b, r, t) = grid_square_rect(n, g.square, g.cols, g.height);
            let state = if unavail.contains(&n) { CMA_UNAVAIL } else { CMA_AVAIL };
            [n, state, l as u32, b as u32, r as u32, t as u32].iter().enumerate()
                .all(|(i, &v)| self.put_u32_at(squares, at + i as u64 * 4, v).is_some())
        })
    }

    /// After a size change: when the grid's rows or columns changed, every
    /// square is available again and the owner hears the new ones
    /// (`CN_GRIDRESIZED`, mp2 = MPFROM2SHORT(rows, columns)).
    fn cnr_grid_resized(&self, hwnd: u32) {
        let Some(g) = self.cnr_grid(hwnd) else { return };
        let changed = self.with_cnr(hwnd, |s, _| {
            let old = s.grid_dims.replace((g.rows, g.cols));
            let changed = old.is_some_and(|o| o != (g.rows, g.cols));
            if changed { s.unavail.clear(); }
            changed
        }).unwrap_or(false);
        if changed {
            self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
                control: hwnd,
                kind: OwnerCallKind::ContainerValue { code: CN_GRIDRESIZED as u16, mp2: (g.rows as u32 & 0xFFFF) | (g.cols as u32) << 16 },
            });
        }
    }

    /// `CCS_AUTOPOSITION`: arrange the icon view after records changed.
    fn cnr_autoposition(&self, hwnd: u32) {
        let auto = self.with_cnr(hwnd, |s, style| style & CCS_AUTOPOSITION != 0 && view_of(s.info.window_attr) == View::Icon);
        if auto == Some(true) { self.cnr_arrange(hwnd, Arrange::Standard, false); }
    }

    /// `CM_QUERYRECORDRECT`: record `rec`'s rectangle, where it is or, of
    /// one scrolled out, where it would be. `extent` asks for the picture
    /// (`CMA_ICON`), the text (`CMA_TEXT`) and the expander of the tree view
    /// (`CMA_TREEICON`), or the rectangle around several; with none of
    /// them, and in the details view, the row's (`right`: in the right pane
    /// of a split one). `None`: it is not shown.
    fn record_rect(&self, hwnd: u32, snap: &Snapshot, rec: u32, right: bool, extent: u32) -> Option<Rect> {
        let i = snap.rows.iter().position(|&(r, _)| r == rec)?;
        let font = Painter::new(self, 0, hwnd).font();
        let parts: Vec<Option<Rect>> = if snap.view() == View::Icon {
            let (_, a, b) = self.icon_items(snap, font).into_iter().find(|&(k, _, _)| k == i)?;
            if extent & (CMA_ICON | CMA_TEXT) == 0 { return Some(union(a, b)); }
            vec![(extent & CMA_ICON != 0).then_some(a), (extent & CMA_TEXT != 0).then_some(b)]
        } else {
            let row = self.row_rects(hwnd, snap, font)(i);
            if snap.view() == View::Detail {
                let (x, _, w, _) = snap.pane_rect(right);
                return Some((x, row.1, w, row.3));
            }
            // Far along a wide flowed view, no further than an i32 goes.
            let part = |x: i32, (w, h): (i32, i32)| (row.0.saturating_add(x), row.1.saturating_add((row.3 - h) / 2), w, h);
            let text = snap.text_inset(i);
            vec![(extent & CMA_ICON != 0).then(|| snap.icon_inset(i).map(|x| part(x, snap.icon()))).flatten(),
                 (extent & CMA_TEXT != 0).then_some((row.0.saturating_add(text), row.1, (row.2 - text).max(0), row.3)),
                 (extent & CMA_TREEICON != 0 && snap.tree.get(i).is_some_and(|t| t.1))
                     .then(|| part(snap.expander_x(i), (snap.expander_w(), snap.expander_w()))),
                 (extent & (CMA_ICON | CMA_TEXT | CMA_TREEICON) == 0).then_some(row)]
        };
        // A part this record does not have: the row, or the icon's place.
        parts.into_iter().flatten().reduce(union).or_else(|| self.record_rect(hwnd, snap, rec, right, 0))
    }

    /// The width of each row of a flowed view.
    fn flow_widths(&self, hwnd: u32, snap: &Snapshot, font: crate::gui::font::FontSpec) -> Vec<i32> {
        snap.rows.iter().enumerate().map(|(i, &(r, _))| {
            crate::gui::font::text_width(&self.shown_text(hwnd, r, snap), font) + snap.text_inset(i)
        }).collect()
    }

    /// Where row `i` of a view of rows is, shown or scrolled out: what
    /// [`place_list`] says of those shown, carried on both ways.
    fn row_rects(&self, hwnd: u32, snap: &Snapshot, font: crate::gui::font::FontSpec) -> impl Fn(usize) -> Rect {
        let f = snap.frame();
        let top = snap.top.min(snap.rows.len().saturating_sub(1)) as i64;
        let cap = f.capacity() as i64;
        let flow = snap.flow();
        let widths = if flow { self.flow_widths(hwnd, snap, font) } else { Vec::new() };
        move |i: usize| {
            let (rx, ry, rw, rh) = f.rows;
            let y = |k: i64| sat32(i64::from(ry) + i64::from(rh) - (k + 1) * i64::from(f.row_h));
            let k = i as i64 - top;
            if !flow { return (rx, y(k), rw, f.row_h); }
            let col = k.div_euclid(cap);
            let col_w = |c: i64| flow_column_width(&widths, top + c * cap, cap);
            let across = |c: i64| i64::from(col_w(c)) + i64::from(COLUMN_GAP);
            let x = if col >= 0 { (0..col).map(across).sum::<i64>() } else { -(col..0).map(across).sum::<i64>() };
            (sat32(i64::from(rx) + x), y(k.rem_euclid(cap)), col_w(col), f.row_h)
        }
    }

    /// The first row of flowed view `snap` scrolled by `pels` to the right
    /// (below 0: to the left), whole columns, one at least.
    fn flow_scrolled(&self, hwnd: u32, snap: &Snapshot, pels: i64) -> i64 {
        let widths = self.flow_widths(hwnd, snap, Painter::new(self, 0, hwnd).font());
        let cap = snap.frame().capacity() as i64;
        let (mut top, mut left) = (snap.top as i64, pels.abs());
        while left > 0 {
            let next = top + pels.signum() * cap;
            if next <= -cap || next >= widths.len() as i64 { break; }
            left -= i64::from(flow_column_width(&widths, top.min(next), cap) + COLUMN_GAP);
            top = next;
        }
        top
    }

    /// `CM_QUERYVIEWPORTRECT`: the rows' area of `snap` (of a split details
    /// view the right pane's with `right`, else the left one's), in window
    /// coordinates or (`workspace`) in the workspace's: there the icon view
    /// is at its `ptlOrigin`, and a view of rows at (0, 0) while its first
    /// row is at the top, below 0 and to the right of it when scrolled down
    /// and to the right.
    fn viewport(&self, hwnd: u32, snap: &Snapshot, right: bool, workspace: bool) -> Rect {
        let pane = snap.pane_rect(right);
        if !workspace { return pane; }
        let (x, y) = match snap.view() {
            View::Icon => snap.origin(),
            _ if snap.rows.is_empty() => (0, 0),
            view => {
                let (rx, ry, _, rh) = snap.frame().rows;
                let first = self.row_rects(hwnd, snap, Painter::new(self, 0, hwnd).font())(0);
                let panes = if view == View::Detail { snap.panes() } else { Vec::new() };
                let off = panes.get(usize::from(right)).or(panes.first()).map_or(rx.saturating_sub(first.0), |p| p.off);
                (off, if snap.flow() { 0 } else { (ry + rh).saturating_sub(first.1.saturating_add(first.3)) })
            }
        };
        (x, y, pane.2, pane.3)
    }

    /// `CM_QUERYRECORDFROMRECT`: the next shown record (after `after`, or
    /// from the first with `CMA_FIRST`) lying partly (`CMA_PARTIAL`) or
    /// wholly (`CMA_COMPLETE`) in the `QUERYRECFROMRECT`'s rectangle, in
    /// item order or, in the icon view with `CMA_ZORDER`, from the topmost
    /// (the last drawn). The rectangle's x is ignored in the details view.
    /// `Some(0)` for none.
    fn cnr_record_from_rect(&self, hwnd: u32, after: u32, pq: u32) -> Option<u32> {
        let pq = self.alias_ptr(pq);
        let rd = |o: u32| self.u32_at(pq, u64::from(o)).map(|v| v as i32);
        let (l, b, r, t) = (rd(QRFR_RECT)?, rd(QRFR_RECT + 4)?, rd(QRFR_RECT + 8)?, rd(QRFR_RECT + 12)?);
        let search = rd(QRFR_SEARCH)? as u32;
        let snap = self.snapshot(hwnd)?;
        let font = Painter::new(self, 0, hwnd).font();
        let (_, mut placed) = self.placements(hwnd, &snap, font);
        let stacked = snap.view() == View::Icon && search & CMA_ZORDER != 0;
        if stacked { placed.reverse(); } else { placed.sort_by_key(|p| p.0); }
        let detail = snap.view() == View::Detail;
        let complete = search & CMA_COMPLETE != 0;
        let hit = |(x, y, w, h): Rect| {
            let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
            let (l, b, r, t) = (i64::from(l), i64::from(b), i64::from(r), i64::from(t));
            let x_ok = detail || if complete { x >= l && x + w <= r } else { x < r && x + w > l };
            let y_ok = if complete { y >= b && y + h <= t } else { y < t && y + h > b };
            x_ok && y_ok
        };
        let after = if after == CMA_FIRST { None } else { Some(snap.rows.iter().position(|&(r, _)| r == after)?) };
        // A record scrolled out has its place in the order too.
        let start = match after {
            None => 0,
            Some(a) if stacked => placed.iter().position(|p| p.0 == a)? + 1,
            Some(a) => placed.partition_point(|p| p.0 <= a),
        };
        Some(placed[start..].iter().find(|&&(_, rect)| hit(rect)).map_or(0, |&(i, _)| snap.rows[i].0))
    }

    /// Expand (or collapse) record `rec` — every record with children for
    /// 0 — and tell the owner (`CN_EXPANDTREE` / `CN_COLLAPSETREE`, mp2 =
    /// the record). A collapse moves the cursor out of the hidden subtree.
    fn cnr_expand(&self, hwnd: u32, rec: u32, expand: bool) -> bool {
        let code = if expand { CN_EXPANDTREE } else { CN_COLLAPSETREE };
        {
            // One step under the lock, linear in the records.
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.get_window_mut(hwnd).and_then(|w| w.container.as_deref_mut()) else { return false };
            let targets: Vec<u32> = if rec == 0 {
                let parents: HashSet<u32> = s.records.iter().map(|&(_, p)| p).filter(|&p| p != 0).collect();
                s.records.iter().map(|&(r, _)| r).filter(|r| parents.contains(r)).collect()
            } else if s.is_inserted(rec) {
                vec![rec]
            } else { return false };
            let mut changed = Vec::new();
            for r in targets {
                let a = s.attr(r);
                let new = if expand { (a | CRA_EXPANDED) & !CRA_COLLAPSED } else { (a | CRA_COLLAPSED) & !CRA_EXPANDED };
                if new == a { continue; }
                self.set_rec_attr(s, r, new);
                changed.push(r);
            }
            // The cursor leaves what is hidden now, for the outermost
            // record that hides it.
            let hides = if expand || changed.is_empty() { None } else {
                let parent: HashMap<u32, u32> = s.records.iter().copied().collect();
                let closed: HashSet<u32> = changed.iter().copied().collect();
                let cursor = s.records.iter().map(|&(r, _)| r).find(|&r| s.attr(r) & CRA_CURSORED != 0);
                std::iter::successors(cursor.and_then(|c| parent.get(&c)), |p| parent.get(p)).filter(|p| closed.contains(p)).last().copied()
            };
            if let Some(h) = hides { self.change_emphasis(&mut wm, hwnd, &[(h, true)], CRA_CURSORED); }
            for r in changed {
                wm.queue_owner_call(OwnerCall { control: hwnd, kind: OwnerCallKind::ContainerValue { code: code as u16, mp2: r } });
            }
        }
        self.cnr_clamp_top(hwnd);
        self.repaint_control(hwnd);
        true
    }

    /// Start sorting the records (`only`: the children of one parent) with
    /// the application's function `pfn`: a call chain asking for each
    /// comparison, then `ret` (`keep`: also when the records changed
    /// meanwhile and the order was left alone).
    fn cnr_start_sort(&self, hwnd: u32, pfn: u32, storage: u32, only: Option<u32>, SortEnd { ret, keep, first }: SortEnd) -> ApiResult {
        let started = self.with_cnr(hwnd, |s, _| {
            let id = s.new_sort_id();
            let mut job = SortJob::new(id, pfn, storage, s.sibling_groups(only));
            job.first = first;
            match job.step(None) {
                Some(pair) => { s.sort = Some(job); Some((id, pair)) }
                None => { s.sort = None; s.apply_sorted(&job.into_groups()); None }
            }
        });
        match started {
            None => ApiResult::Normal(0),
            Some(None) => {
                self.cnr_autoposition(hwnd);
                self.cnr_show_first(hwnd, first);
                self.repaint_control(hwnd);
                ApiResult::Normal(ret)
            }
            Some(Some((job, (a, b)))) => self.start_chain(sort_chain(super::interrupt::own_vcpu().unwrap_or(0), (hwnd, job), (pfn, storage), (a, b), ret, keep)),
        }
    }

    /// Sort or filter `job` of container `hwnd` was left by an exception
    /// in its function (or its thread ended): dropped, the records as
    /// they were.
    pub(crate) fn container_job_left(&self, hwnd: u32, job: u32) {
        // best effort: a container that is gone has no job to drop.
        let first = self.with_cnr(hwnd, |s, _| {
            let first = s.sort.take_if(|j| j.id == job).and_then(|j| j.first);
            if s.filter.as_ref().is_some_and(|f| f.id == job) { s.filter = None; }
            first
        }).flatten();
        self.cnr_show_first(hwnd, first);
    }

    /// A comparison of sort `job` returned `result` (a `SHORT`): the chain
    /// asking for the next one, or the end of the sort with its result (of
    /// thread `tid`'s message).
    pub(crate) fn container_sort_step(&self, tid: u32, hwnd: u32, job: u32, ret: u32, keep: bool, result: u32) -> ChainEnd {
        // What the message answers when the order was left alone.
        let left_alone = || ChainEnd::Return(if keep { ret } else { self.pm_fail_value(tid, PMERR_COMPARISON_FAILED, 0) });
        enum Next { Ask(u32, u32, (u32, u32)), Done(bool, Option<u32>) }
        let next = self.with_cnr(hwnd, |s, _| {
            let j = s.sort.as_mut().filter(|j| j.id == job)?;
            let (pfn, storage) = (j.pfn, j.storage);
            Some(match j.step(Some(result as u16 as i16)) {
                // One was taken out, and may be freed: the order is left
                // alone, as it is when the sort ends with other records.
                Some((a, b)) if !s.inserted.contains(&a) || !s.inserted.contains(&b) => {
                    let first = s.sort.take().and_then(|j| j.first);
                    Next::Done(false, first)
                }
                Some(pair) => Next::Ask(pfn, storage, pair),
                None => {
                    let first = j.first;
                    let groups = s.sort.take().map(SortJob::into_groups).unwrap_or_default();
                    Next::Done(s.apply_sorted(&groups), first)
                }
            })
        }).flatten();
        match next {
            Some(Next::Ask(pfn, storage, pair)) => ChainEnd::Next(Box::new(sort_chain(tid, (hwnd, job), (pfn, storage), pair, ret, keep))),
            Some(Next::Done(applied, first)) => {
                self.cnr_autoposition(hwnd);
                self.cnr_show_first(hwnd, first);
                self.repaint_control(hwnd);
                if applied { ChainEnd::Return(ret) } else { left_alone() }
            }
            // The container is gone or another sort replaced this one.
            None => left_alone(),
        }
    }

    /// `CM_FILTER`: ask the application's function `pfn` about every
    /// record (a call chain, ADR-0026); those it answers FALSE get
    /// `CRA_FILTERED`. Without a function every record is shown again.
    fn cnr_start_filter(&self, hwnd: u32, pfn: u32, storage: u32) -> ApiResult {
        let Some((id, recs)) = self.with_cnr(hwnd, |s, _| {
            let id = s.new_sort_id();
            let recs = s.all_records();
            s.filter = (pfn != 0 && !recs.is_empty()).then(|| FilterJob { id, pfn, storage, left: recs.iter().rev().copied().collect(), asked: 0, answers: Vec::new() });
            (id, recs)
        }) else { return ApiResult::Normal(0) };
        if pfn == 0 || recs.is_empty() {
            self.with_cnr(hwnd, |s, _| for r in recs {
                let a = s.attr(r);
                if a & CRA_FILTERED != 0 { self.set_rec_attr(s, r, a & !CRA_FILTERED); }
            });
            self.cnr_autoposition(hwnd);
            self.cnr_clamp_top(hwnd);
            self.repaint_control(hwnd);
            // Without records there is none to leave out.
            if pfn != 0 { self.message_error(PMERR_NO_FILTERED_ITEMS); }
            return ApiResult::Normal(u32::from(pfn == 0));
        }
        let first = self.with_cnr(hwnd, |s, _| s.filter_next(super::interrupt::own_vcpu().unwrap_or(0), hwnd, id)).flatten();
        first.map_or(ApiResult::Normal(0), |chain| self.start_chain(chain))
    }

    /// Filter `job` of container `hwnd` got the answer `result` about the
    /// record it asked about: ask about the next one that is there still,
    /// then mark the records and show the rest. FALSE
    /// (`PMERR_NO_FILTERED_ITEMS`) when none was left out.
    pub(crate) fn container_filter_step(&self, tid: u32, hwnd: u32, job: u32, result: u32) -> ChainEnd {
        let next = self.with_cnr(hwnd, |s, _| {
            let j = s.filter.as_mut().filter(|j| j.id == job)?;
            j.answers.push((j.asked, result));
            s.filter_next(tid, hwnd, job)
        }).flatten();
        if let Some(next) = next { return ChainEnd::Next(Box::new(next)); }
        let Some(recs) = self.with_cnr(hwnd, |s, _| s.filter.take_if(|j| j.id == job).map(|j| {
            j.answers.into_iter().filter(|&(r, _)| s.is_inserted(r)).collect::<Vec<_>>()
        })).flatten() else { return ChainEnd::Return(0) };
        let left_out = recs.iter().any(|&(_, keep)| keep == 0);
        self.with_cnr(hwnd, |s, _| for (r, keep) in recs {
            let a = s.attr(r);
            let new = if keep != 0 { a & !CRA_FILTERED } else { a | CRA_FILTERED };
            if new != a && s.is_inserted(r) { self.set_rec_attr(s, r, new); }
        });
        self.cnr_autoposition(hwnd);
        self.cnr_clamp_top(hwnd);
        self.repaint_control(hwnd);
        ChainEnd::Return(if left_out { 1 } else { self.pm_fail_value(tid, PMERR_NO_FILTERED_ITEMS, 0) })
    }

    /// Scroll so that record `rec` is shown.
    fn cnr_follow(&self, hwnd: u32, rec: u32, by: ScrollBy) {
        let Some(snap) = self.snapshot(hwnd) else { return };
        let Some(cursor) = snap.rows.iter().position(|&(r, _)| r == rec) else { return };
        let font = Painter::new(self, 0, hwnd).font();
        if snap.view() == View::Icon {
            let Some((_, a, b)) = self.icon_items(&snap, font).into_iter().find(|&(i, _, _)| i == cursor) else { return };
            let (_, ib, _, ih) = union(a, b);
            let (_, ry, _, rh) = snap.frame().rows;
            let pos = i64::from(snap.icon_scroll().0);
            let (ib, ih, ry, rh) = (i64::from(ib), i64::from(ih), i64::from(ry), i64::from(rh));
            if ib < ry { self.cnr_scroll_icons(hwnd, &snap, pos + (ry - ib)); }
            else if ib + ih > ry + rh { self.cnr_scroll_icons(hwnd, &snap, pos - (ib + ih - ry - rh)); }
            return;
        }
        let (f, placed) = self.placements(hwnd, &snap, font);
        let flow = snap.flow();
        let top = scroll_to(snap.top, cursor, f.capacity(), flow, &placed, f.rows.0 + f.rows.2);
        self.cnr_scroll_to(hwnd, &snap, top as i64, by);
    }

    /// The shown record at container point `local`, or 0 (white space).
    pub(crate) fn container_record_at(&self, hwnd: u32, local: (i32, i32)) -> u32 {
        self.snapshot(hwnd).and_then(|snap| self.record_at(hwnd, &snap, local).map(|i| snap.rows[i].0)).unwrap_or(0)
    }

    /// What the owner of container `hwnd` is told of a drag at container
    /// point `local`: the notification (`CN_DRAGOVER`, or `CN_DRAGAFTER`
    /// with `CA_ORDEREDTARGETEMPH` / `CA_MIXEDTARGETEMPH` in the name, text
    /// and details views), its record (after which the drop goes for
    /// `CN_DRAGAFTER`; `CMA_FIRST` before the first), and the emphasis
    /// drawn if the owner accepts.
    pub(crate) fn container_drag_target(&self, hwnd: u32, local: (i32, i32)) -> (u32, u32, TargetEmph) {
        let Some(snap) = self.snapshot(hwnd) else { return (CN_DRAGOVER, 0, TargetEmph::Whole) };
        let attr = snap.info.window_attr;
        let ordered = attr & (CA_ORDEREDTARGETEMPH | CA_MIXEDTARGETEMPH) != 0
            && matches!(snap.view(), View::Name | View::Text | View::Detail);
        if !ordered {
            let rec = self.record_at(hwnd, &snap, local).map_or(0, |i| snap.rows[i].0);
            return (CN_DRAGOVER, rec, if rec == 0 { TargetEmph::Whole } else { TargetEmph::Record(rec) });
        }
        let font = Painter::new(self, 0, hwnd).font();
        let (_, placed) = self.placements(hwnd, &snap, font);
        // A flowed view: the column of rows under the pointer.
        let in_column = |r: &Rect| local.0 >= r.0 && local.0 < r.0 + r.2;
        let column = placed.iter().any(|(_, r)| in_column(r));
        let mut rows: Vec<(usize, i32, i32)> = placed.iter().filter(|(_, r)| !column || in_column(r))
            .map(|&(i, r)| (i, r.1, r.3)).collect();
        rows.sort_by_key(|r| r.0);
        match ordered_spot(&rows, local.1, attr & CA_MIXEDTARGETEMPH != 0) {
            Ok(i) => (CN_DRAGOVER, snap.rows[i].0, TargetEmph::Record(snap.rows[i].0)),
            Err(Some(i)) => (CN_DRAGAFTER, snap.rows[i].0, TargetEmph::After(snap.rows[i].0)),
            Err(None) => (CN_DRAGAFTER, CMA_FIRST, TargetEmph::After(CMA_FIRST)),
        }
    }

    /// Show target emphasis `t` in container `hwnd` (`None`: take it away).
    pub(crate) fn set_container_target(&self, hwnd: u32, t: Option<TargetEmph>) {
        if self.with_cnr(hwnd, |s, _| std::mem::replace(&mut s.target, t) != t) == Some(true) {
            self.repaint_control(hwnd);
        }
    }

    /// `CN_INITDRAG` (`code`; or `CN_PICKUP` for a lazy drag) for a drag
    /// starting at container point `mp1`: the record there (or NULL), the
    /// pointer in desktop coordinates and its offset to the record's origin.
    fn cnr_init_drag(&self, hwnd: u32, mp1: u32, code: u32) -> bool {
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let font = Painter::new(self, 0, hwnd).font();
        let (_, placed) = self.placements(hwnd, &snap, font);
        let hit = placed.iter().find(|&&(_, (x, y, w, h))| at.0 >= x && at.0 < x + w && at.1 >= y && at.1 < y + h);
        let (rec, origin) = hit.map_or((0, at), |&(i, (x, y, _, _))| (snap.rows[i].0, (x, y)));
        let (ox, oy) = self.shared.window_mgr.lock_or_recover().window_origin(hwnd).unwrap_or((0, 0));
        let block = [hwnd, rec, (ox + at.0) as u32, (oy + at.1) as u32,
                     (origin.0 - at.0) as u32, (origin.1 - at.1) as u32];
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::InitDrag { code, block },
        });
        true
    }

    /// `CN_ENTER` with a `NOTIFYRECORDENTER` (`fKey`: from the keyboard).
    fn cnr_enter(&self, hwnd: u32, key: bool, rec: u32) {
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerNotify { code: CN_ENTER as u16, block: [hwnd, key as u32, rec] },
        });
    }

    /// Whether the record or the column whose text an edit notification
    /// (`block`: its `CNREDITDATA`) is about has left container `hwnd`.
    fn edited_left(&self, hwnd: u32, block: &[u32; 7]) -> bool {
        let (rec, fi) = (block[2], block[3]);
        self.with_cnr(hwnd, |s, _| rec != 0 && !s.is_inserted(rec) || fi != 0 && !s.fields.contains(&fi)) == Some(true)
    }

    /// Edit notification `code` with `block` of container `hwnd` as its
    /// owner gets it now: once the record or the column is gone, and may be
    /// freed, no edit begins, a text has nowhere to go, and the end names
    /// neither.
    pub(super) fn edit_note_now(&self, hwnd: u32, code: u16, mut block: [u32; 7]) -> Option<[u32; 7]> {
        if !self.edited_left(hwnd, &block) { return Some(block); }
        block[2..6].fill(0);
        match u32::from(code) {
            CN_ENDEDIT => Some(block),
            CN_REALLOCPSZ => { self.container_realloc_done(hwnd, 0, block); None }
            _ => None,
        }
    }

    /// Whether the record a queued notification of container `hwnd` names
    /// has left it: the owner removed (and may have freed) it while it
    /// handled an earlier one, so it is not told of it.
    pub(super) fn container_record_left(&self, hwnd: u32, kind: OwnerCallKind) -> bool {
        let rec = match kind {
            OwnerCallKind::ContainerNotify { code, block } => match u32::from(code) {
                CN_EMPHASIS => block[1],
                CN_ENTER => block[2],
                _ => 0,
            },
            OwnerCallKind::ContainerValue { code, mp2 }
                if matches!(u32::from(code), CN_CONTEXTMENU | CN_HELP | CN_EXPANDTREE | CN_COLLAPSETREE) => mp2,
            OwnerCallKind::InitDrag { code: CN_INITDRAG | CN_PICKUP, block } => block[1],
            OwnerCallKind::DropHelp { code: CN_DROPHELP, block } => block[1],
            _ => 0,
        };
        rec != 0 && self.with_cnr(hwnd, |s, _| !s.is_inserted(rec)) == Some(true)
    }

    /// The selection mode of container `hwnd` (of `style`) in its view.
    fn cnr_sel_mode(&self, hwnd: u32, style: u32) -> SelMode {
        sel_mode_in(style, self.with_cnr(hwnd, |s, _| view_of(s.info.window_attr)).unwrap_or(View::Icon))
    }

    /// Make shown row `i` the cursored record and select as the style and
    /// keys `kc` ask (`toggle`: the multiple-selection Space / click).
    fn cnr_pick(&self, hwnd: u32, style: u32, rows: &[(u32, u32)], i: usize, kc: u32, toggle: bool) {
        self.cnr_choose(hwnd, style, rows, i, kc, toggle);
        self.cnr_follow(hwnd, rows[i].0, ScrollBy::User);
        self.repaint_control(hwnd);
    }

    /// [`Self::cnr_pick`] before the view follows.
    fn cnr_choose(&self, hwnd: u32, style: u32, rows: &[(u32, u32)], i: usize, kc: u32, toggle: bool) {
        let rec = rows[i].0;
        let mode = self.cnr_sel_mode(hwnd, style);
        let (shift, ctrl) = (kc & KC_SHIFT != 0, kc & KC_CTRL != 0);
        // Records gone since `rows` was made are passed over.
        let select = |mut sets: Vec<(u32, bool)>| {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.get_window(hwnd).and_then(|w| w.container.as_deref()) else { return };
            sets.retain(|&(r, _)| s.is_inserted(r));
            self.change_emphasis(&mut wm, hwnd, &sets, CRA_SELECTED);
        };
        if self.rec_attr(hwnd, rec) & CRA_DISABLED == 0 {
            match mode {
                SelMode::Single => { self.cnr_set_emphasis(hwnd, rec, true, CRA_SELECTED); }
                SelMode::Multiple => if toggle {
                    let on = self.rec_attr(hwnd, rec) & CRA_SELECTED == 0;
                    self.cnr_set_emphasis(hwnd, rec, on, CRA_SELECTED);
                },
                SelMode::Extended => {
                    let anchor = self.with_cnr(hwnd, |s, _| s.anchor).flatten()
                        .and_then(|a| rows.iter().position(|&(r, _)| r == a));
                    if shift && let Some(a) = anchor {
                        let (lo, hi) = (a.min(i), a.max(i));
                        select(rows.iter().enumerate().map(|(k, &(r, _))| (r, (lo..=hi).contains(&k))).collect());
                    } else if ctrl {
                        if toggle {
                            let on = self.rec_attr(hwnd, rec) & CRA_SELECTED == 0;
                            self.cnr_set_emphasis(hwnd, rec, on, CRA_SELECTED);
                        }
                    } else {
                        select(rows.iter().map(|&(r, _)| (r, false)).filter(|&(r, _)| r != rec).chain([(rec, true)]).collect());
                    }
                    if !shift { self.with_cnr(hwnd, |s, _| s.anchor = Some(rec)); }
                }
            }
        }
        self.cnr_set_emphasis(hwnd, rec, true, CRA_CURSORED);
    }

    fn cnr_click(&self, hwnd: u32, style: u32, mp1: u32, mp2: u32) -> bool {
        if style & WS_DISABLED != 0 { return false; }
        self.set_focus_window(hwnd);
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        if let Some(i) = self.record_at(hwnd, &snap, at) {
            // A tree record's expander box opens or closes it.
            if snap.view() == View::Tree && snap.tree[i].1 {
                let ex = BORDER + snap.expander_x(i);
                if (ex - 2..=ex + snap.expander_w() + 1).contains(&at.0) {
                    let open = self.rec_attr(hwnd, snap.rows[i].0) & CRA_EXPANDED != 0;
                    return self.cnr_expand(hwnd, snap.rows[i].0, !open);
                }
            }
            self.cnr_pick(hwnd, style, &snap.rows, i, mp2 >> 16, true);
        } else {
            self.repaint_control(hwnd);
        }
        true
    }

    /// Keys for a focused container: Up / Down (Left / Right by a column in
    /// a flowed view), PageUp / PageDown, Home / End move the cursor (and
    /// the selection in single and extended mode); Space toggles in
    /// multiple and extended mode; Enter sends `CN_ENTER`.
    fn cnr_char(&self, hwnd: u32, style: u32, mp1: u32, mp2: u32) -> bool {
        let fs = mp1 & 0xFFFF;
        if fs & KC_KEYUP != 0 || style & WS_DISABLED != 0 { return false; }
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let cur = snap.rows.iter().position(|&(r, _)| snap.attr(r) & CRA_CURSORED != 0);
        if snap.view() == View::Tree && let Some(i) = cur && let Some(done) = self.cnr_tree_key(hwnd, style, &snap, i, fs, mp2) {
            return done;
        }
        if fs & KC_VIRTUALKEY == 0 { return false; }
        let vk = mp2 >> WM_CHAR_VKEY_SHIFT;
        if matches!(vk, VK_ENTER | VK_NEWLINE) {
            self.cnr_enter(hwnd, true, cur.map_or(0, |i| snap.rows[i].0));
            return true;
        }
        if snap.rows.is_empty() { return matches!(vk, VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PAGEUP | VK_PAGEDOWN); }
        let f = snap.frame();
        let flow = snap.flow();
        let (cap, last, c) = (f.capacity(), snap.rows.len() - 1, cur.unwrap_or(0));
        let target = match vk {
            VK_SPACE => {
                if let Some(i) = cur && sel_mode_in(style, snap.view()) != SelMode::Single {
                    let on = self.rec_attr(hwnd, snap.rows[i].0) & CRA_SELECTED == 0;
                    self.cnr_set_emphasis(hwnd, snap.rows[i].0, on, CRA_SELECTED);
                    self.repaint_control(hwnd);
                }
                return true;
            }
            VK_UP => c.saturating_sub(usize::from(cur.is_some())),
            VK_DOWN => if cur.is_some() { (c + 1).min(last) } else { 0 },
            VK_LEFT if flow => c.saturating_sub(cap),
            VK_RIGHT if flow => (c + cap).min(last),
            // The icon view moves through the items in order.
            VK_LEFT if snap.view() == View::Icon => c.saturating_sub(usize::from(cur.is_some())),
            VK_RIGHT if snap.view() == View::Icon => if cur.is_some() { (c + 1).min(last) } else { 0 },
            VK_PAGEUP => c.saturating_sub(cap.saturating_sub(1).max(1)),
            VK_PAGEDOWN => (c + cap.saturating_sub(1).max(1)).min(last),
            VK_HOME => 0,
            VK_END => last,
            _ => return false,
        };
        // To an end of all there is, which the owner may have more of.
        // Asked for last: the owner may then free the records it was told of.
        let by = match vk {
            VK_HOME if snap.info.delta != 0 => ScrollBy::Home,
            VK_END if snap.info.delta != 0 => ScrollBy::End,
            _ => ScrollBy::User,
        };
        let kc = fs & (KC_SHIFT | KC_CTRL);
        // Arrow keys move the selection with the cursor except with Ctrl
        // (extended) or in multiple selection.
        let mode = sel_mode_in(style, snap.view());
        let moves_selection = mode == SelMode::Single || (mode == SelMode::Extended && kc & KC_CTRL == 0);
        if moves_selection {
            self.cnr_choose(hwnd, style, &snap.rows, target, kc, false);
        } else {
            self.cnr_set_emphasis(hwnd, snap.rows[target].0, true, CRA_CURSORED);
        }
        self.cnr_follow(hwnd, snap.rows[target].0, by);
        self.repaint_control(hwnd);
        true
    }

    /// Tree keys on the cursored row `i`: `+` / Right expand (Right on an
    /// expanded record goes to its first child), `-` / Left collapse (Left
    /// on a collapsed or childless record goes to its parent). `None` for
    /// other keys.
    fn cnr_tree_key(&self, hwnd: u32, style: u32, snap: &Snapshot, i: usize, fs: u32, mp2: u32) -> Option<bool> {
        let rec = snap.rows[i].0;
        let (depth, kids) = snap.tree[i];
        let open = self.rec_attr(hwnd, rec) & CRA_EXPANDED != 0;
        let ch = if fs & KC_CHAR != 0 { mp2 & 0xFFFF } else { 0 };
        let vk = if fs & KC_VIRTUALKEY != 0 { mp2 >> WM_CHAR_VKEY_SHIFT } else { 0 };
        let expand = ch == u32::from(b'+') || vk == VK_RIGHT;
        let collapse = ch == u32::from(b'-') || vk == VK_LEFT;
        if expand {
            if kids && !open { return Some(self.cnr_expand(hwnd, rec, true)); }
            if kids && vk == VK_RIGHT && i + 1 < snap.rows.len() {
                self.cnr_pick(hwnd, style, &snap.rows, i + 1, 0, false);
            }
            return Some(true);
        }
        if collapse {
            if kids && open { return Some(self.cnr_expand(hwnd, rec, false)); }
            if vk == VK_LEFT && depth > 0
                && let Some(p) = (0..i).rev().find(|&k| snap.tree[k].0 < depth) {
                self.cnr_pick(hwnd, style, &snap.rows, p, 0, false);
            }
            return Some(true);
        }
        None
    }

    /// Show, place and set the vertical scroll bar of container `hwnd` for
    /// `snap`, or hide it; it paints itself over the container afterwards.
    fn cnr_sync_scrollbar(&self, hwnd: u32, snap: &Snapshot) {
        self.cnr_sync_hscrollbars(hwnd, snap);
        let f = snap.frame();
        let bar = snap.bar();
        let n = snap.rows.len();
        let cap = f.capacity();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(sb) = wm.find_child_by_id(hwnd, CID_VSCROLL) else { return };
        let Some(w) = wm.get_window_mut(sb) else { return };
        w.visible = bar;
        if !bar { return; }
        (w.x, w.y, w.cx, w.cy) = (snap.cx - BORDER - SCROLLBAR_W, f.rows.1, SCROLLBAR_W, f.rows.3);
        if snap.view() == View::Icon {
            // Pels: the slider shows the work area's share of the workspace.
            let (pos, max) = snap.icon_scroll();
            let (lo, hi) = snap.extent();
            let c16 = |v: i32| v.clamp(0, i32::from(i16::MAX)) as i16;
            w.scrollbar.set_range(c16(pos), 0, c16(max));
            w.scrollbar.thumb_size = Some((c16(f.rows.3) as u16, c16(hi - lo) as u16));
            wm.invalidate_window_only(sb);
            return;
        }
        let clamp = |v: usize| v.min(i16::MAX as usize) as i16;
        w.scrollbar.set_range(clamp(snap.top), 0, clamp(snap.max_top()));
        w.scrollbar.thumb_size = Some((cap.min(u16::MAX as usize) as u16, n.min(u16::MAX as usize) as u16));
        wm.invalidate_window_only(sb);
    }

    /// Show, place and set the horizontal scroll bars: one under each
    /// pane of the details view, one under the icon view's work area.
    fn cnr_sync_hscrollbars(&self, hwnd: u32, snap: &Snapshot) {
        let shown = snap.bars().1;
        let f = snap.frame();
        let c16 = |v: i32| v.clamp(0, i32::from(i16::MAX)) as i16;
        // (x, width, position, most, content) of each bar.
        let spans: Vec<(i32, i32, i32, i32, i32)> = match snap.view() {
            _ if !shown => Vec::new(),
            View::Detail => snap.panes().iter().map(|p| (p.x, p.w, p.off, (p.content - p.w).max(0), p.content)).collect(),
            View::Icon => {
                let (pos, max) = snap.icon_xscroll();
                vec![(f.rows.0, f.rows.2, pos, max, max + f.rows.2)]
            }
            _ => Vec::new(),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        for (k, id) in [CID_HSCROLL, CID_RIGHTHSCROLL].into_iter().enumerate() {
            let Some(sb) = wm.find_child_by_id(hwnd, id) else { continue };
            let Some(w) = wm.get_window_mut(sb) else { continue };
            w.visible = k < spans.len();
            let Some(&(x, width, pos, max, content)) = spans.get(k) else { continue };
            (w.x, w.y, w.cx, w.cy) = (x, BORDER, width, SCROLLBAR_W);
            w.scrollbar.set_range(c16(pos), 0, c16(max));
            w.scrollbar.thumb_size = Some((c16(width) as u16, c16(content) as u16));
            wm.invalidate_window_only(sb);
        }
    }

    /// The cursored record (`CRA_CURSORED`) among the shown ones, or 0.
    fn cnr_cursored(&self, hwnd: u32) -> u32 {
        self.snapshot(hwnd).and_then(|snap| snap.rows.iter().map(|&(r, _)| r)
            .find(|&r| snap.attr(r) & CRA_CURSORED != 0)).unwrap_or(0)
    }

    /// Button 1 pressed at container point `mp1`: on the split bar it is
    /// taken, to be dragged until the button is released.
    fn cnr_split_press(&self, hwnd: u32, mp1: u32) -> bool {
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let Some((sx, sy, sw, sh)) = self.snapshot(hwnd).and_then(|s| s.split_rect()) else { return false };
        if !(at.0 >= sx && at.0 < sx + sw && at.1 >= sy && at.1 < sy + sh) { return false; }
        self.with_cnr(hwnd, |c, _| c.split_drag = Some(at.0 - sx));
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.pressed_control = hwnd;
        wm.drag_pointer = at;
        true
    }

    /// The pointer moved to container point `mp1` while the split bar is
    /// held: move it there (`CNRINFO.xVertSplitbar`, from the rows' left
    /// edge, kept within the rows). FALSE when the bar is not held.
    fn cnr_split_drag(&self, hwnd: u32, mp1: u32) -> bool {
        let at = ((mp1 & 0xFFFF) as i16 as i32, (mp1 >> 16) as i16 as i32);
        let Some(Some(grab)) = self.with_cnr(hwnd, |c, _| c.split_drag) else { return false };
        if self.shared.window_mgr.lock_or_recover().pressed_control != hwnd { return false; }
        let Some(snap) = self.snapshot(hwnd) else { return false };
        let f = snap.frame();
        // At least MIN_PANE: 0 and below would mean "the middle".
        let x = split_x((at.0 - grab - f.rows.0).max(MIN_PANE), f.rows.2);
        self.with_cnr(hwnd, |c, _| c.info.split_bar = x as u32);
        self.repaint_control(hwnd);
        true
    }

    /// Details view: scroll pane `pane` so that `to` pels (clamped) are
    /// left of it; icon view (pane 0): the work area across. The owner
    /// hears `CN_SCROLL` (`CMA_HORIZONTAL`, the pels scrolled).
    fn cnr_hscroll(&self, hwnd: u32, snap: &Snapshot, pane: usize, to: i64) -> bool {
        let (pos, max) = match snap.view() {
            View::Detail => match snap.panes().get(pane) {
                Some(p) => (p.off, (p.content - p.w).max(0)),
                None => return false,
            },
            View::Icon if pane == 0 => snap.icon_xscroll(),
            _ => return false,
        };
        let new = to.clamp(0, i64::from(max)) as i32;
        if new == pos { return true; }
        self.cnr_close_edit(hwnd, false);
        let delta = new - pos;
        self.with_cnr(hwnd, |s, _| {
            if view_of(s.info.window_attr) == View::Icon {
                s.info.origin.0 = (s.info.origin.0 as i32).saturating_add(delta) as u32;
            } else {
                s.hscroll[pane] = new;
            }
        });
        self.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall {
            control: hwnd, kind: OwnerCallKind::ContainerNotify { code: CN_SCROLL as u16, block: [hwnd, delta as u32, CMA_HORIZONTAL] },
        });
        self.repaint_control(hwnd);
        true
    }

    /// Draw handle `h` (a bitmap, else an icon) stretched to `rect`
    /// (surface coordinates `(x, y, cx, cy)`).
    fn paint_picture(&self, p: &Painter, h: u32, bitmap: bool, rect: Rect) {
        if bitmap { self.paint_bitmap_handle(p, rect, h, true); } else { self.paint_icon_handle(p, rect, h, true); }
    }

    /// Draw record `rec`'s picture (see [`picture_fields`]) in `rect`.
    fn paint_record_picture(&self, p: &Painter, rec: u32, snap: &Snapshot, rect: Rect) {
        if snap.attr(rec) & CRA_INUSE != 0 { paint_in_use(p, rect); }
        if let Some((h, bitmap)) = self.record_picture(rec, snap.info.window_attr, snap.mini) { self.paint_picture(p, h, bitmap, rect); }
    }

    /// The handle of record `rec`'s picture in a view with attributes
    /// `attr`, and whether it is a bitmap (see [`picture_fields`]).
    fn record_picture(&self, rec: u32, attr: u32, mini: bool) -> Option<(u32, bool)> {
        let (fields, bitmap) = picture_fields(attr, mini);
        fields.iter().map(|&o| self.guest_read::<u32>(rec.wrapping_add(self.rc(o))).unwrap_or(0)).find(|&h| h != 0).map(|h| (h, bitmap))
    }

    /// The handle a `CFA_BITMAPORICON` field info `fi` finds in record
    /// `rec` of `size` bytes (none outside the record, or 0).
    fn field_handle(&self, rec: u32, size: u32, fi: u32) -> Option<u32> {
        let off = self.guest_read::<u32>(fi.wrapping_add(self.fio(FI_OFFSTRUCT)))?;
        if off.checked_add(4).is_none_or(|end| end > size) { return None; }
        self.guest_read::<u32>(rec.wrapping_add(off)).filter(|&h| h != 0)
    }

    /// Paint container `hwnd` at `(x, y, cx, cy)` in its frame's surface.
    /// Items the owner draws (`CA_OWNERDRAW`: every record's icon and
    /// text; `CFA_OWNER`: the cells of that details column) get their
    /// background and are queued as owner calls (`WM_DRAWITEM`).
    /// With `CA_OWNERPAINTBACKGROUND` a subclassed container is asked to
    /// paint the background first (`CM_PAINTBACKGROUND`, an owner call).
    pub(super) fn paint_container(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32)) {
        self.paint_container_parts(p, hwnd, rect, None);
        let (attr, subclassed) = {
            let attr = self.with_cnr(hwnd, |s, _| s.info.window_attr).unwrap_or(0);
            let wm = self.shared.window_mgr.lock_or_recover();
            (attr, wm.get_window(hwnd).is_some_and(|w| w.pfn_wp != 0))
        };
        if attr & CA_OWNERPAINTBACKGROUND != 0 && subclassed {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let pending = |c: &OwnerCall| c.control == hwnd && matches!(c.kind, OwnerCallKind::ContainerBackground);
            if !wm.owner_calls.iter().any(pending) {
                // Before the items the owner draws, so they land on it.
                let at = wm.owner_calls.iter().position(|c| c.control == hwnd).unwrap_or(wm.owner_calls.len());
                wm.owner_calls.insert(at, OwnerCall { control: hwnd, kind: OwnerCallKind::ContainerBackground });
            }
        }
    }

    /// How to send `CM_PAINTBACKGROUND` to container `hwnd`: to its own
    /// (subclassed) procedure, mp1 = an `OWNERBACKGROUND` for the whole
    /// window (`idWindow` = the container's id; TODO(unverified): a split
    /// details view is asked once, not per pane).
    pub(crate) fn container_background_setup(&self, hwnd: u32) -> super::pm_owner::OwnerSetup {
        let Some((wnd_proc, id, cx, cy)) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .map(|w| (w.pfn_wp, w.id, w.cx, w.cy)) else { return super::pm_owner::OwnerSetup::Skip };
        if wnd_proc == 0 { return super::pm_owner::OwnerSetup::Skip; }
        let hps = self.owner_ps(hwnd);
        let block = vec![hwnd, hps, 0, 0, cx as u32, cy as u32, id];
        super::pm_owner::OwnerSetup::Call { wnd_proc, owner: hwnd, msg: CM_PAINTBACKGROUND, mp1: 0, mp2: 0, block, hps }
    }

    /// The container answered `CM_PAINTBACKGROUND`: TRUE (`painted`) puts
    /// its contents back over the program's background; FALSE keeps the
    /// container's own.
    pub(crate) fn container_background_done(&self, hwnd: u32, painted: bool) {
        if !painted { return; }
        let (frame, rect) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.find_frame_for_hwnd(hwnd), wm.get_abs_rect_in_frame(hwnd))
        };
        let p = Painter::new(self, frame, hwnd).clipped_to(rect);
        self.paint_container_contents(&p, hwnd, rect);
    }

    /// Paint one part of record `rec` (`fi`: its details-view column,
    /// `part`: `CMA_ICON` / `CMA_TEXT`) as the container draws it: what an
    /// owner left to the container by answering FALSE to `WM_DRAWITEM`.
    pub(crate) fn paint_container_item(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32), rec: u32, fi: u32, part: u32) {
        self.paint_container_parts(p, hwnd, rect, Some((rec, fi, part)));
    }

    /// Paint the whole container, or with `only` just that item part
    /// (see [`Self::paint_container_item`]).
    fn paint_container_parts(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32),
                             only: Option<(u32, u32, u32)>) {
        self.paint_container_with(p, hwnd, rect, only, true);
    }

    /// Everything but the background (over a program's
    /// `CM_PAINTBACKGROUND`).
    fn paint_container_contents(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32)) {
        self.paint_container_with(p, hwnd, rect, None, false);
    }

    fn paint_container_with(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32),
                            only: Option<(u32, u32, u32)>, background: bool) {
        let Some(snap) = self.snapshot(hwnd) else { return };
        let full = only.is_none();
        let want = |rec: u32, fi: u32, part: u32| only.is_none_or(|o| o == (rec, fi, part));
        let font = p.font();
        let attr = snap.info.window_attr;
        let view = view_of(attr);
        let owner_all = full && attr & CA_OWNERDRAW != 0;
        let mut owner_items: Vec<(u32, u32, u32)> = Vec::new();
        let bg = p.own_bg.unwrap_or(FIELD_COLOR);
        // The separators and the split bar's edges (PP_BORDERCOLOR).
        let separator = self.shared.window_mgr.lock_or_recover()
            .pres_color_or(hwnd, super::pm_presparam::PP_BORDERCOLOR, SEPARATOR_COLOR);
        let at = |(rx, ry, rw, rh): (i32, i32, i32, i32)| (x + rx, y + ry, x + rx + rw - 1, y + ry + rh - 1);
        if full {
            // The scroll bars first: a bar this paint hides must not keep
            // its place out of the painting.
            self.cnr_sync_scrollbar(hwnd, &snap);
            if background { self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), bg, true); }
            // The border.
            p.fill((x, y, x + cx - 1, y), BORDER_COLOR);
            p.fill((x, y + cy - 1, x + cx - 1, y + cy - 1), BORDER_COLOR);
            p.fill((x, y, x, y + cy - 1), BORDER_COLOR);
            p.fill((x + cx - 1, y, x + cx - 1, y + cy - 1), BORDER_COLOR);
        }
        let (f, placed) = self.placements(hwnd, &snap, font);
        let fg = p.fg;
        let aligned = |l: i32, r: i32, w: i32, fl: u32| {
            if fl & CFA_RIGHT != 0 { r - CELL_PAD - w } else if fl & CFA_CENTER != 0 { l + (r - l + 1 - w) / 2 } else { l + CELL_PAD }
        };
        // The container title.
        let title_only = only == Some((0, 0, CMA_CNRTITLE));
        if let Some(t) = f.title.filter(|_| owner_all) {
            if attr & CA_TITLESEPARATOR != 0 { let (l, b, r, _) = at(t); p.fill((l, b, r, b), separator); }
            owner_items.push((0, 0, CMA_CNRTITLE));
        } else if let Some(t) = f.title.filter(|_| full || title_only) {
            let title = self.cnr_text(hwnd, snap.info.title);
            let (l, b, r, _) = at(t);
            let w = crate::gui::font::text_width(&title, font);
            let tx = if attr & CA_TITLELEFT != 0 { l + CELL_PAD }
                     else if attr & CA_TITLERIGHT != 0 { r - CELL_PAD - w } else { l + (r - l + 1 - w) / 2 };
            let sep = (attr & CA_TITLESEPARATOR != 0) as i32;
            p.text(tx, b + sep + ROW_PAD, &title, fg);
            if sep != 0 { p.fill((l, b, r, b), separator); }
        }
        let focused = self.shared.window_mgr.lock_or_recover().focus_hwnd() == hwnd;
        // Whether handles of the details view are of bit maps.
        let bitmaps = attr & CA_DRAWBITMAP != 0 && attr & CA_DRAWICON == 0;
        let columns = if view == View::Detail { snap.columns() } else { Vec::new() };
        let panes = if view == View::Detail { snap.panes() } else { Vec::new() };
        // A column's cell from `l` to `r` (surface x), cut to its pane;
        // `None` when none of it shows.
        let in_pane = |c: &Column, l: i32, r: i32| -> Option<(i32, i32)> {
            let pn = panes.get(c.pane)?;
            let (pl, pr) = (l.max(x + pn.x), r.min(x + pn.x + pn.w - 1));
            (pl <= pr).then_some((pl, pr))
        };
        // Detail column titles.
        if let Some(hd) = f.header.filter(|_| full) {
            let (l, b, r, _) = at(hd);
            for c in &columns {
                let (cl, cr) = (x + c.x, x + c.x + c.w - 1);
                let Some((vl, vr)) = in_pane(c, cl, cr + 1) else { continue };
                let cp = p.clone_clipped((vl, b, (vr.min(cr) - vl + 1).max(0), hd.3));
                let title = c.fi.wrapping_add(self.fio(FI_TITLE));
                // Over the separator, as high as a line of text: every
                // vertical justification is the same.
                if c.fl_title & CFA_BITMAPORICON == 0 {
                    let title = self.cnr_text_in(hwnd, title);
                    cp.text(aligned(cl, cr, crate::gui::font::text_width(&title, font), c.fl_title), b + 1 + ROW_PAD, &title, fg);
                } else if let Some(h) = self.guest_read::<u32>(title).filter(|&h| h != 0) {
                    let side = LINE_H.min(c.w);
                    self.paint_picture(&cp, h, bitmaps, (aligned(cl, cr, side, c.fl_title), b + 1 + ROW_PAD, side, side));
                }
                if c.fl_data & CFA_SEPARATOR != 0 && vr > cr { p.fill((cr + 1, y + f.rows.1, cr + 1, b + hd.3 - 1), separator); }
            }
            if columns.iter().any(|c| (c.fl_title | c.fl_data) & CFA_HORZSEPARATOR != 0) || !columns.is_empty() {
                p.fill((l, b, r, b), separator);
            }
        }
        // The records.
        let rows_clip = at(f.rows);
        let rp = p.clone_clipped((rows_clip.0, rows_clip.1, f.rows.2, f.rows.3));
        if view == View::Icon {
            // Icons at their places, each text centred under its icon.
            let surf = |(rx, ry, rw, rh): Rect| (x + rx, y + ry, rw, rh);
            for (i, ir, tr) in self.icon_items(&snap, font) {
                let rec = snap.rows[i].0;
                if only.is_some_and(|o| o.0 != rec) || snap.erased.contains(&rec) { continue; }
                let a = snap.attr(rec);
                let selected = a & CRA_SELECTED != 0;
                let color = if selected { p.hilite_fg } else if a & CRA_DISABLED != 0 { DISABLED_TEXT_COLOR } else { fg };
                // Without its text the picture is what is marked.
                let hidden = snap.hides_text();
                let (l, b, r, t) = at(if hidden { ir } else { tr });
                if owner_all {
                    if selected { rp.fill((l, b, r, t), p.hilite_bg); }
                    // Only what shows is asked for.
                    let shows = |(rx, ry, rw, rh): Rect| {
                        let (ax, ay, aw, ah) = f.rows;
                        rx < ax.saturating_add(aw) && rx.saturating_add(rw) > ax && ry < ay.saturating_add(ah) && ry.saturating_add(rh) > ay
                    };
                    owner_items.extend([(ir, CMA_ICON), (tr, CMA_TEXT)].into_iter()
                        .filter(|&(r, part)| shows(r) && !(hidden && part == CMA_TEXT)).map(|(_, part)| (rec, 0, part)));
                    continue;
                }
                if want(rec, 0, CMA_ICON) {
                    if hidden && selected { rp.fill((l, b, r, t), p.hilite_bg); }
                    self.paint_record_picture(&rp, rec, &snap, surf(ir));
                    if hidden && focused && a & CRA_CURSORED != 0 { super::pm_button::focus_mark(&rp, (l, b, r, t), color); }
                }
                if hidden || !want(rec, 0, CMA_TEXT) { continue; }
                if selected { rp.fill((l, b, r, t), p.hilite_bg); }
                for (k, line) in snap.icons[i].1.iter().enumerate() {
                    let lw = crate::gui::font::text_width(line, font);
                    rp.text(l + (r - l + 1 - lw) / 2, t + 1 - ROW_PAD - (k as i32 + 1) * snap.line_h, line, color);
                }
                if focused && a & CRA_CURSORED != 0 { super::pm_button::focus_mark(&rp, (l, b, r, t), color); }
            }
        }
        // Tree lines (CA_TREELINE), cxTreeLine pels wide (1 by default).
        let line_w = match snap.info.tree_line as i32 { w if w < 0 => 1, w => w.min(8) };
        let lines = if full && view == View::Tree && attr & CA_TREELINE != 0 && line_w > 0 {
            tree_lines(&snap.tree.iter().map(|t| t.0).collect::<Vec<_>>())
        } else { Vec::new() };
        // Details view: the column that stands for the object, which alone
        // shows that it is in use (CNRINFO.pFieldInfoObject; the leftmost).
        let object = if columns.iter().any(|c| c.fi == snap.info.field_object) { snap.info.field_object }
                     else { columns.first().map_or(0, |c| c.fi) };
        let ew = snap.expander_w();
        for &(i, r) in placed.iter().filter(|_| view != View::Icon) {
            let (rec, size) = snap.rows[i];
            if only.is_some_and(|o| o.0 != rec) || snap.erased.contains(&rec) { continue; }
            if let Some(&(mask, has_next)) = lines.get(i) {
                let (l, b, _, t) = at(r);
                let depth = i32::from(snap.tree[i].0.min(63));
                let level_x = |k: i32| l + k * snap.indent() + CELL_PAD + ew / 2;
                let y_mid = b + r.3 / 2;
                let vline = |x: i32, lo: i32, hi: i32| rp.fill((x, lo, x + line_w - 1, hi), SEPARATOR_COLOR);
                for k in 0..depth.saturating_sub(1) {
                    if mask & (1 << k) != 0 { vline(level_x(k), b, t); }
                }
                if depth > 0 {
                    let x = level_x(depth - 1);
                    vline(x, if has_next { b } else { y_mid }, t);
                    let end = l + snap.expander_x(i) + if snap.tree[i].1 { -1 } else { ew - 1 };
                    rp.fill((x, y_mid, end.max(x), y_mid + line_w - 1), SEPARATOR_COLOR);
                }
            }
            let a = snap.attr(rec);
            let (l, b, rr, t) = at(r);
            let selected = a & CRA_SELECTED != 0;
            let color = if selected { p.hilite_fg } else if a & CRA_DISABLED != 0 { DISABLED_TEXT_COLOR } else { fg };
            if view == View::Detail {
                let mut right = l;
                for c in &columns {
                    let (cl, cr) = (x + c.x, x + c.x + c.w - 1);
                    let Some((vl, vr)) = in_pane(c, cl, cr) else { continue };
                    right = right.max(vr);
                    if !want(rec, c.fi, CMA_TEXT) { continue; }
                    if selected { rp.fill((vl, b, vr, t), p.hilite_bg); }
                    if full && (owner_all || c.fl_data & CFA_OWNER != 0) {
                        owner_items.push((rec, c.fi, CMA_TEXT));
                        continue;
                    }
                    let cell = (vl, b, vr - vl + 1, r.3);
                    if c.fl_data & CFA_BITMAPORICON != 0 {
                        // An icon (or bitmap) handle in the record, drawn
                        // in a square the height of a line.
                        if let Some(h) = self.field_handle(rec, size, c.fi) {
                            let cp = rp.clone_clipped(cell);
                            let side = LINE_H.min(c.w);
                            let pic = (aligned(cl, cr, side, c.fl_data), upright(b, r.3, side, c.fl_data), side, side);
                            if a & CRA_INUSE != 0 && c.fi == object { paint_in_use(&cp, pic); }
                            self.paint_picture(&cp, h, bitmaps, pic);
                        }
                        continue;
                    }
                    let v = self.field_value(hwnd, rec, size, c.fi, c.fl_data);
                    let cp = rp.clone_clipped(cell);
                    cp.text(aligned(cl, cr, crate::gui::font::text_width(&v, font), c.fl_data),
                            upright(b, r.3, snap.line_h, c.fl_data), &v, color);
                }
                if full && focused && a & CRA_CURSORED != 0 { super::pm_button::focus_mark(&rp, (l, b, right, t), color); }
            } else {
                let text = self.shown_text(hwnd, rec, &snap);
                let row_l = l;
                let hidden = snap.hides_text();
                // The owner draws the expander too, but in the tree name
                // view, where the picture is to show the state.
                let owner_expander = owner_all && attr & CV_NAME == 0;
                if owner_expander && view == View::Tree && snap.tree[i].1 { owner_items.push((rec, 0, CMA_TREEICON)); }
                if let Some(ix) = snap.icon_inset(i) {
                    let (iw, ih) = snap.icon();
                    let (il, ib) = (row_l + ix, b + (r.3 - ih) / 2);
                    let whole = (il, ib, il + iw - 1, ib + ih - 1);
                    if hidden && selected && want(rec, 0, CMA_ICON) { rp.fill(whole, p.hilite_bg); }
                    if owner_all {
                        owner_items.push((rec, 0, CMA_ICON));
                    } else if want(rec, 0, CMA_ICON) {
                        self.paint_record_picture(&rp, rec, &snap, (il, ib, iw, ih));
                        if hidden && focused && a & CRA_CURSORED != 0 { super::pm_button::focus_mark(&rp, whole, color); }
                    }
                }
                let l = l + snap.text_inset(i);
                let ty = if snap.pictures() { b + (r.3 - snap.line_h) / 2 } else { b + ROW_PAD };
                let expander = view == View::Tree && snap.tree[i].1 && !owner_expander && want(rec, 0, CMA_TREEICON);
                if expander && let Some((h, bitmap)) = snap.tree_pics.get(i).copied().flatten() {
                    // The expander as the record's (or CNRINFO's) picture.
                    let ex = row_l + snap.expander_x(i);
                    self.paint_picture(&rp, h, bitmap, (ex, b + (r.3 - ew) / 2, ew, ew));
                } else if expander {
                    // The expander: a box with a minus, or a plus when closed.
                    let ex = row_l + snap.expander_x(i) + (ew - EXPANDER) / 2;
                    draw_expander(&rp, (ex, b + (r.3 - EXPANDER) / 2), a & CRA_EXPANDED != 0, fg);
                }
                let w = crate::gui::font::text_width(&text, font) + 2 * CELL_PAD;
                let right = (l + w - 1).min(rr);
                if hidden { continue; }
                if owner_all {
                    if selected { rp.fill((l, b, rr, t), p.hilite_bg); }
                    owner_items.push((rec, 0, CMA_TEXT));
                    continue;
                }
                if !want(rec, 0, CMA_TEXT) { continue; }
                if selected { rp.fill((l, b, right, t), p.hilite_bg); }
                rp.text(l + CELL_PAD, ty, &text, color);
                if focused && a & CRA_CURSORED != 0 { super::pm_button::focus_mark(&rp, (l, b, right, t), color); }
            }
        }
        if !full { return; }
        // Column separators through the rows.
        for c in columns.iter().filter(|c| c.fl_data & CFA_SEPARATOR != 0) {
            let cr = x + c.x + c.w;
            if in_pane(c, cr, cr).is_some() { rp.fill((cr, rows_clip.1, cr, rows_clip.3), separator); }
        }
        // Target emphasis: the drag's (when its owner accepts) and records
        // with CRA_TARGET, an outline; CN_DRAGAFTER's, a line.
        let outline = |(l, b, r, t): (i32, i32, i32, i32)| {
            for edge in [(l, b, r, b), (l, t, r, t), (l, b, l, t), (r, b, r, t)] { rp.fill(edge, TARGET_COLOR); }
        };
        let target = self.with_cnr(hwnd, |s, _| s.target).flatten();
        for &(i, r) in &placed {
            let rec = snap.rows[i].0;
            let a = snap.attr(rec);
            if target == Some(TargetEmph::Record(rec)) || a & CRA_TARGET != 0 { outline(at(r)); }
            else if a & CRA_SOURCE != 0 { super::pm_button::focus_mark(&rp, at(r), fg); }
            let (l, b, rr, t) = at(r);
            match target {
                Some(TargetEmph::After(a)) if a == rec => rp.fill((l, b, rr, b + TARGET_LINE - 1), TARGET_COLOR),
                Some(TargetEmph::After(CMA_FIRST)) if i == 0 => rp.fill((l, t - TARGET_LINE + 1, rr, t), TARGET_COLOR),
                _ => {}
            }
        }
        if target == Some(TargetEmph::Whole) { outline(rows_clip); }
        // The split bar between the panes.
        if let Some(sr) = snap.split_rect() {
            let (l, b, r, t) = at(sr);
            p.fill((l, b, r, t), p.face_color());
            p.fill((l, b, l, t), separator);
            p.fill((r, b, r, t), separator);
        }
        // The owner draws its items now, before the call that painted
        // returns (the drawing so far stays when it answers FALSE). Without any, those
        // that wait from a paint before go.
        self.shared.window_mgr.lock_or_recover()
            .queue_owner_draws(hwnd, |k| matches!(k, OwnerCallKind::ContainerDrawItem { .. }),
                               owner_items.into_iter().map(|(rec, fi, part)| OwnerCallKind::ContainerDrawItem { rec, fi, part }));
    }

    /// Where part `part` (`CMA_ICON` / `CMA_TEXT` / `CMA_TREEICON`) of
    /// shown record `rec` (`fi`: its details-view cell), or without a
    /// record the title (`CMA_CNRTITLE`), is, in container coordinates, right
    /// and top exclusive, cut to the rows' area (and the cell's pane).
    pub(crate) fn container_item_rect(&self, hwnd: u32, rec: u32, fi: u32, part: u32) -> Option<(i32, i32, i32, i32)> {
        let snap = self.snapshot(hwnd)?;
        let f = snap.frame();
        if (rec, part) == (0, CMA_CNRTITLE) {
            let (x, y, w, h) = f.title?;
            let sep = i32::from(snap.info.window_attr & CA_TITLESEPARATOR != 0);
            return (w > 0 && h > sep).then_some((x, y + sep, x + w, y + h));
        }
        let i = snap.rows.iter().position(|&(r, _)| r == rec)?;
        let font = Painter::new(self, 0, hwnd).font();
        let r: Rect = match snap.view() {
            View::Icon => {
                let (_, ir, tr) = self.icon_items(&snap, font).into_iter().find(|&(k, _, _)| k == i)?;
                if part == CMA_ICON { ir } else { tr }
            }
            view => {
                let (_, placed) = self.placements(hwnd, &snap, font);
                let &(_, row) = placed.iter().find(|&&(k, _)| k == i)?;
                if view == View::Detail {
                    let c = snap.columns().into_iter().find(|c| c.fi == fi)?;
                    let pn = snap.panes().get(c.pane).copied()?;
                    let (l, rr) = (c.x.max(pn.x), (c.x + c.w).min(pn.x + pn.w));
                    (l, row.1, rr - l, row.3)
                } else if part == CMA_ICON {
                    let (iw, ih) = snap.icon();
                    (row.0 + snap.icon_inset(i)?, row.1 + (row.3 - ih) / 2, iw, ih)
                } else if part == CMA_TREEICON {
                    let ew = snap.expander_w();
                    (row.0 + snap.expander_x(i), row.1 + (row.3 - ew) / 2, ew, ew)
                } else {
                    let inset = snap.text_inset(i);
                    (row.0 + inset, row.1, row.2 - inset, row.3)
                }
            }
        };
        let (rx, ry, rw, rh) = f.rows;
        let (l, b) = (r.0.max(rx), r.1.max(ry));
        let (rr, t) = ((r.0 + r.2).min(rx + rw), (r.1 + r.3).min(ry + rh));
        (l < rr && b < t).then_some((l, b, rr, t))
    }

    /// The `flRecordAttr` of record `rec` in container `hwnd` (0: of none).
    pub(crate) fn container_record_attr(&self, hwnd: u32, rec: u32) -> u32 { self.rec_attr(hwnd, rec) }
}


/// In-use emphasis (`CRA_INUSE`): a diagonal hatch in the dark shadow
/// colour behind the picture in `rect` (unverified: the PM Reference names
/// the emphasis, not its look; this is Warp's).
fn paint_in_use(p: &Painter, (x, y, w, h): Rect) {
    use crate::gui::surface::{AreaFill, DrawOp, Mix, Pattern};
    let rows = super::pm_shapes::pattern_rows(super::constants::PATSYM_DIAG1).unwrap_or(Pattern::SOLID_ROWS);
    let pattern = Pattern { rows, fg: p.sys_color(super::constants::SYSCLR_BUTTONDARK), bg: 0, origin: (0, 0) };
    p.op(DrawOp::Shape {
        points: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], closed: true,
        fill: Some(AreaFill { pattern, mix: Mix::Overpaint, back_mix: None }), stroke: None,
    });
}

/// `v` within i32 (saturated).
fn sat32(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
/// A tree's expander, [`EXPANDER`] pels a side, with its bottom left at
/// `(x, y)`: a box with a minus when `open`, else with a plus.
pub(super) fn draw_expander(p: &Painter, (x, y): (i32, i32), open: bool, fg: u32) {
    let (right, top) = (x + EXPANDER - 1, y + EXPANDER - 1);
    let (mid_x, mid_y) = (x + EXPANDER / 2, y + EXPANDER / 2);
    for edge in [(x, y, right, y), (x, top, right, top), (x, y, x, top), (right, y, right, top)] {
        p.fill(edge, SEPARATOR_COLOR);
    }
    p.fill((x + 2, mid_y, right - 2, mid_y), fg);
    if !open { p.fill((mid_x, y + 2, mid_x, top - 2), fg); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::pm_types::OS2Message;
    use crate::loader::pm_hook::CallStep;


    struct Fx {
        loader: Loader,
        hmq: u32,
        cnr: u32,
    }

    const ID: u32 = 70;
    /// Scratch guest memory for structures and arrays.
    const BUF: u32 = 0x3000;

    /// A 300 × 200 container of `style` at (10, 10) in a client.
    fn fixture(style: u32) -> Fx {
        let loader = Loader::new_mock();
        let (hmq, cnr) = {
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
            let h = wm.create_window(CLASS_CONTAINER.into(), client, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.id, w.owner, w.visible) =
                (10, 10, 300, 200, WS_VISIBLE | style, ID, client, true);
            wm.build_container(h);
            (hmq, h)
        };
        Fx { loader, hmq, cnr }
    }

    impl Fx {
        fn send(&self, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(self.cnr, msg, mp1, mp2) {
                ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        fn rd(&self, a: u32) -> u32 { self.loader.guest_read::<u32>(a).unwrap() }
        /// Another container beside this one, owned by the same window.
        fn second(&self) -> u32 {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let client = wm.get_window(self.cnr).unwrap().parent;
            let h = wm.create_window(CLASS_CONTAINER.into(), client, self.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.cx, w.cy, w.visible, w.owner) = (300, 200, true, client);
            wm.build_container(h);
            h
        }
        /// Set the view attributes (`CM_SETCNRINFO` `CMA_FLWINDOWATTR`).
        fn set_view(&self, attr: u32) {
            for i in 0..23 { self.wr(BUF + 0x600 + 4 * i, 0); }
            self.wr(BUF + 0x600 + 20, attr);
            assert_eq!(self.send(CM_SETCNRINFO, BUF + 0x600, CMA_FLWINDOWATTR), 1);
        }
        fn wr(&self, a: u32, v: u32) { self.loader.guest_write::<u32>(a, v).unwrap(); }
        /// Allocate `n` records with `extra` bytes; their addresses.
        fn alloc(&self, n: u32, extra: u32) -> Vec<u32> {
            let first = self.send(CM_ALLOCRECORD, extra, n);
            assert_ne!(first, 0);
            let mut out = vec![first];
            while out.len() < n as usize {
                out.push(self.rd(out.last().unwrap() + RC_NEXT));
            }
            out
        }
        /// Insert the chain from `first` (`n` records) at `order`.
        fn insert(&self, first: u32, n: u32, order: u32, parent: u32) -> u32 {
            for (o, v) in [(0, 24), (RI_ORDER, order), (RI_PARENT, parent), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, n)] {
                self.wr(BUF + o, v);
            }
            self.send(CM_INSERTRECORD, first, BUF)
        }
        fn array(&self, recs: &[u32]) -> u32 {
            for (i, &r) in recs.iter().enumerate() { self.wr(BUF + 0x100 + 4 * i as u32, r); }
            BUF + 0x100
        }
        fn emphasis_notes(&self) -> Vec<(u32, u32)> {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let calls = std::mem::take(&mut wm.owner_calls);
            calls.into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_EMPHASIS => Some((block[1], block[2])),
                _ => None,
            }).collect()
        }
        fn enter_notes(&self) -> Vec<[u32; 3]> {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let calls: Vec<OwnerCall> = std::mem::take(&mut wm.owner_calls).into();
            calls.into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_ENTER => Some(block),
                _ => None,
            }).collect()
        }
        fn key(&self, vk: u32, extra: u32) -> u32 {
            self.send(WM_CHAR, KC_VIRTUALKEY | extra, vk << WM_CHAR_VKEY_SHIFT)
        }
        fn at(x: i32, y: i32) -> u32 { (x as u32 & 0xFFFF) | ((y as u32 & 0xFFFF) << 16) }
        fn posted(&self) -> Vec<(u32, u32)> {
            let wm = self.loader.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(self.hmq).unwrap();
            let msgs: Vec<OS2Message> = mq.lock_or_recover().messages.drain(..).collect();
            msgs.into_iter().filter(|m| m.msg == WM_CONTROL).map(|m| (m.mp1 >> 16, m.mp2)).collect()
        }
    }

    #[test]
    fn records_are_allocated_zeroed_chained_and_sized() {
        let f = fixture(0);
        let r = f.alloc(3, 10);
        assert_eq!(r[1] - r[0], (RECORDCORE_SIZE + 10).next_multiple_of(4), "core plus the application's bytes");
        assert_eq!(f.rd(r[0]), RECORDCORE_SIZE, "cb is the core size");
        assert_eq!((f.rd(r[0] + RC_ATTR), f.rd(r[2] + RC_NEXT), f.rd(r[0] + RC_PSZTEXT)), (0, 0, 0));
        let mini = fixture(CCS_MINIRECORDCORE);
        let m = mini.alloc(2, 0);
        assert_eq!((mini.rd(m[0]), m[1] - m[0]), (MINIRECORDCORE_SIZE, MINIRECORDCORE_SIZE));
        assert_eq!(f.send(CM_ALLOCRECORD, MAX_RECORD_DATA + 1, 1), 0, "too much application data");
        assert_eq!(f.send(CM_ALLOCRECORD, 0, 0), 0, "no records");
        let fi = f.send(CM_ALLOCDETAILFIELDINFO, 2, 0);
        assert_eq!((f.rd(fi), f.rd(f.rd(fi + FI_NEXT)), f.rd(f.rd(fi + FI_NEXT) + FI_NEXT)), (FIELDINFO_SIZE, FIELDINFO_SIZE, 0));
    }

    #[test]
    fn many_single_records_share_an_arena() {
        let f = fixture(0);
        let before = f.loader.shared.mem_mgr.lock_or_recover().next_free;
        let recs: Vec<u32> = (0..500).map(|_| f.send(CM_ALLOCRECORD, 8, 1)).collect();
        let used = f.loader.shared.mem_mgr.lock_or_recover().next_free - before;
        assert_eq!(used, CNR_ARENA_BYTES, "500 records of 64 bytes in one arena");
        assert!(recs.windows(2).all(|w| w[1] == w[0] + 64));
        // Freeing them all gives the arena back.
        assert_eq!(f.send(CM_FREERECORD, f.array(&recs[..100]), 100), 1);
        for chunk in recs[100..].chunks(100) {
            assert_eq!(f.send(CM_FREERECORD, f.array(chunk), chunk.len() as u32), 1);
        }
        assert_eq!(f.loader.shared.mem_mgr.lock_or_recover().next_free, before);
    }

    /// Button 2 with Alt (`WM_PICKUP`, mp1 the pointer in the container)
    /// tells the owner CN_PICKUP with a CNRDRAGINIT, as CN_INITDRAG: the
    /// record under the pointer, or NULL over white space (PM Reference;
    /// ADR-0045 addendum). CRA_PICKED is an emphasis the owner sets.
    #[test]
    fn a_pickup_tells_the_owner_cn_pickup() {
        let f = fixture(0);
        let r = f.alloc(1, 0);
        assert_eq!(f.insert(r[0], 1, CMA_END, 0), 1);
        let on = (0..200).step_by(2).flat_map(|y| (0..300).step_by(2).map(move |x| (x, y)))
            .find(|&p| f.loader.container_record_at(f.cnr, p) == r[0]).expect("the record is shown");
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!(f.send(super::super::pm_lazydrag::WM_PICKUP, Fx::at(on.0, on.1), 0), 1);
        assert_eq!(f.send(super::super::pm_lazydrag::WM_PICKUP, Fx::at(295, 5), 0), 1);
        let picks: Vec<(u32, u32, u32)> = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter_map(|c| match c.kind {
                OwnerCallKind::InitDrag { code, block } => Some((code, block[0], block[1])),
                _ => None,
            }).collect();
        assert_eq!(picks, vec![(CN_PICKUP, f.cnr, r[0]), (CN_PICKUP, f.cnr, 0)]);
        f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_PICKED << 16);
        assert_eq!(f.send(CM_QUERYRECORDEMPHASIS, CMA_FIRST, CRA_PICKED), r[0]);
    }

    /// A record of one container inserted into a second is the same
    /// record (ADR-0043 addendum 2026-12-11): it cannot be freed while
    /// either holds it, CMA_FREE frees it only at the last removal, and
    /// it leaves the second when the first is destroyed.
    #[test]
    fn records_are_shared_between_containers() {
        let f = fixture(0);
        let second = f.second();
        let send2 = |msg, mp1, mp2| match f.loader.dispatch_builtin_control(second, msg, mp1, mp2) {
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        };
        let r = f.alloc(2, 0);
        assert_eq!(f.insert(r[0], 2, CMA_END, 0), 2);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 1)] {
            f.wr(BUF + o, v);
        }
        assert_eq!(send2(CM_INSERTRECORD, r[1], BUF), 1, "the first container's record, inserted into the second");
        assert_eq!(send2(CM_QUERYRECORD, 0, CMA_FIRST), r[1]);
        // Removed from the first with CMA_FREE: still in the second, so kept.
        assert_eq!(f.send(CM_REMOVERECORD, f.array(&[r[1]]), 1 | u32::from(CMA_FREE) << 16), 1);
        assert_eq!(f.send(CM_FREERECORD, f.array(&[r[1]]), 1), 0, "inserted in the second: not freed");
        // Removed from the second with CMA_FREE: the last holder, freed.
        assert_eq!(send2(CM_REMOVERECORD, f.array(&[r[1]]), 1 | u32::from(CMA_FREE) << 16), 0);
        assert!(f.loader.shared.window_mgr.lock_or_recover().get_window(f.cnr).unwrap()
            .container.as_deref().unwrap().heap.item(r[1]).is_none(), "freed by its owner");
        // The owner destroyed: its record leaves the second container.
        assert_eq!(send2(CM_INSERTRECORD, r[0], BUF), 1);
        assert!(f.loader.shared.window_mgr.lock_or_recover().destroy_window(f.cnr));
        assert_eq!(send2(CM_QUERYRECORD, 0, CMA_FIRST), 0, "nothing left");
    }

    /// A record in two containers has its attributes and icon place in
    /// each. The record itself shows the last change, or the state of the
    /// container asked with `CM_QUERYRECORDINFO`; what a program writes in
    /// it counts where it is invalidated.
    #[test]
    fn a_shared_record_has_its_state_in_each_container() {
        let f = fixture(0);
        let second = f.second();
        let send2 = |msg, mp1, mp2| match f.loader.dispatch_builtin_control(second, msg, mp1, mp2) {
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        };
        let r = f.alloc(1, 0)[0];
        f.wr(r + RC_PTLX, 40);
        f.insert(r, 1, CMA_END, 0);
        f.wr(r + RC_PTLX, 70);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 1)] { f.wr(BUF + o, v); }
        assert_eq!(send2(CM_INSERTRECORD, r, BUF), 1);
        assert_eq!(f.send(CM_SETRECORDEMPHASIS, r, 1 | CRA_SELECTED << 16), 1);
        let selected = |s: u32| s & CRA_SELECTED != 0;
        assert_eq!((f.send(CM_QUERYRECORDEMPHASIS, CMA_FIRST, CRA_SELECTED), send2(CM_QUERYRECORDEMPHASIS, CMA_FIRST, CRA_SELECTED)), (r, 0));
        assert!(selected(f.rd(r + RC_ATTR)), "the last change shows in the record");
        assert_eq!(send2(CM_QUERYRECORDINFO, f.array(&[r]), 1), 1);
        assert_eq!((selected(f.rd(r + RC_ATTR)), f.rd(r + RC_PTLX)), (false, 70));
        assert_eq!(f.send(CM_QUERYRECORDINFO, 0, 0), 1, "every record");
        assert_eq!((selected(f.rd(r + RC_ATTR)), f.rd(r + RC_PTLX)), (true, 40));
        f.wr(r + RC_PTLX, 90);
        let x = |cnr: u32| f.loader.with_cnr(cnr, |s, _| s.views[&r].at.0);
        assert_eq!((x(f.cnr), x(second)), (Some(40), Some(70)), "not invalidated yet");
        assert_eq!(send2(CM_INVALIDATERECORD, f.array(&[r]), 1), 1);
        assert_eq!((x(f.cnr), x(second)), (Some(40), Some(90)));
    }

    /// `CM_QUERYDETAILFIELDINFO` with 0x0200, whatever the program calls
    /// it: how wide a column's data is.
    #[test]
    fn a_columns_data_width_is_asked_for() {
        let f = fixture(0);
        let fis = detail(&f, [200, 0, 0], 0, 2);
        let font = Painter::new(&f.loader, 0, f.cnr).font();
        let wide = crate::gui::font::text_width("value", font) as u32;
        assert!(wide > 0);
        assert_eq!(f.send(CM_QUERYDETAILFIELDINFO, fis[0], QUERY_DATA_WIDTH), wide, "not the column's own width");
        assert_eq!(f.loader.message_failure(|| f.send(CM_QUERYDETAILFIELDINFO, 0x1234, QUERY_DATA_WIDTH)), (u32::MAX, PMERR_INVALID_PARAMETERS));
    }

    /// The container `second` holds a record of `f`'s container, whose text
    /// it edits; then `f`'s container goes, and the record with it, also
    /// what `second` put under it.
    #[test]
    fn an_edit_of_a_shared_record_ends_with_the_container_that_made_it() {
        let f = fixture(0);
        let second = f.second();
        let r = f.named(&["shared"], 0);
        let own = Fx { loader: f.loader, hmq: f.hmq, cnr: second };
        let mine = own.alloc(1, 0);
        own.insert(r[0], 1, CMA_END, 0);
        assert_eq!(own.insert(mine[0], 1, CMA_END, r[0]), 2);
        own.set_view(CV_TEXT);
        own.wr(BUF + 0x480, 28);
        own.wr(BUF + 0x488, r[0]);
        own.wr(BUF + 0x48C, 0);
        assert_eq!(own.send(CM_OPENEDIT, BUF + 0x480, 0), 1);
        own.notes();
        assert!(own.loader.shared.window_mgr.lock_or_recover().destroy_window(f.cnr));
        assert_eq!(own.send(CM_CLOSEEDIT, 0, 0), 1);
        assert_eq!(own.notes().iter().map(|n| n.0).collect::<Vec<_>>(), [CN_ENDEDIT],
                   "nobody is asked for room at a freed record's text");
        assert_eq!(own.loader.with_cnr(second, |s, _| s.records.len()), Some(0), "nor is a child left without its parent");
        assert_eq!(own.send(CM_FREERECORD, own.array(&[mine[0]]), 1), 1);
    }

    /// The bounds check of a cell's data asks the heap the record lies in.
    #[test]
    fn a_shared_records_cells_show_their_data() {
        let f = fixture(0);
        detail(&f, [0; 3], 0, 1);
        let second = f.second();
        let rec = f.loader.snapshot(f.cnr).unwrap().rows[0].0;
        let own = Fx { loader: f.loader, hmq: f.hmq, cnr: second };
        let fi = own.send(CM_ALLOCDETAILFIELDINFO, 1, 0);
        own.wr(fi + FI_FLDATA, CFA_STRING);
        own.wr(fi + FI_OFFSTRUCT, RECORDCORE_SIZE);
        for (o, v) in [(0, 16), (4, CMA_END), (8, 1), (12, 1)] { own.wr(BUF + 0x500 + o, v); }
        own.send(CM_INSERTDETAILFIELDINFO, fi, BUF + 0x500);
        own.insert(rec, 1, CMA_END, 0);
        own.set_view(CV_DETAIL);
        let (rec, size) = own.loader.snapshot(second).unwrap().rows[0];
        assert_eq!(own.loader.field_value(second, rec, size, fi, CFA_STRING), "value");
    }

    /// `CM_INSERTRECORDARRAY` looks at each record's `cb` as
    /// `CM_INSERTRECORD` does.
    #[test]
    fn a_smaller_record_is_not_inserted_among_full_ones() {
        let f = fixture(0);
        let mini = {
            let h = f.second();
            f.loader.with_cnr(h, |s, _| s.mini = true);
            Fx { loader: f.loader, hmq: f.hmq, cnr: h }
        };
        let r = mini.alloc(1, 0);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 1)] { mini.wr(BUF + o, v); }
        let array = mini.array(&r);
        let full = |msg, mp1| match mini.loader.dispatch_builtin_control(f.cnr, msg, mp1, BUF) { ApiResult::Normal(v) => v, o => panic!("{o:?}") };
        assert_eq!((full(CM_INSERTRECORD, r[0]), full(CM_INSERTRECORDARRAY, array)), (0, 0));
        assert_eq!(mini.send(CM_INSERTRECORDARRAY, array, BUF), 1, "among its like it is");
    }

    /// What is refused changes nothing: neither the edit in progress nor
    /// the rows shown (ADR-0193).
    #[test]
    fn a_refused_message_leaves_the_edit() {
        let f = fixture(0);
        let names: Vec<String> = (0..40).map(|i| format!("r{i}")).collect();
        let r = f.named(&names.iter().map(String::as_str).collect::<Vec<_>>(), 0);
        f.set_view(CV_TEXT);
        let open = |rec: u32| {
            for (o, v) in [(0, 28), (8, rec), (12, 0)] { f.wr(BUF + 0x480 + o, v); }
            f.send(CM_OPENEDIT, BUF + 0x480, 0)
        };
        assert_eq!(open(r[0]), 1);
        f.notes();
        let a = f.rd(r[39] + RC_ATTR);
        f.wr(r[39] + RC_ATTR, a | CRA_RECORDREADONLY);
        f.changed(r[39]);
        assert_eq!((open(r[39]), open(0x1234)), (0, 0));
        for (o, v) in [(0, r[1]), (4, 0), (8, 0x1234), (12, 0)] { f.wr(BUF + 0x300 + o, v); }
        assert_eq!(f.send(CM_MOVETREE, BUF + 0x300, 0), 0);
        assert!(f.notes().is_empty());
        assert_eq!(f.loader.with_cnr(f.cnr, |s, _| (s.top, s.edit.map(|e| e.rec))), Some((0, Some(r[0]))));
    }

    /// What each message refuses, with the error its page names, and that
    /// nothing changed.
    #[test]
    fn refused_messages_say_why() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        let kid = f.alloc(1, 0)[0];
        f.insert(kid, 1, CMA_END, r[0]);
        let loose = f.alloc(1, 0)[0];
        let fi = f.send(CM_ALLOCDETAILFIELDINFO, 1, 0);
        const NONE: u32 = 0x1234;
        const BAD: u32 = 0xFFFF_F000;
        const M1: u32 = u32::MAX;
        let one = |v: u32| { f.wr(BUF + 0x700, v); BUF + 0x700 };
        let block = |words: &[u32]| { for (i, &w) in words.iter().enumerate() { f.wr(BUF + 0x740 + 4 * i as u32, w); } BUF + 0x740 };
        let refused = |msg: u32, mp1: u32, mp2: u32| f.loader.message_failure(|| f.send(msg, mp1, mp2));
        let before = f.loader.with_cnr(f.cnr, |s, _| (s.records.clone(), s.fields.clone())).unwrap();
        // (message, mp1, mp2, its failure value)
        let cases = |rows: &[(u32, u32, u32, u32)]| for &(msg, mp1, mp2, value) in rows {
            assert_eq!(refused(msg, mp1, mp2), (value, PMERR_INVALID_PARAMETERS), "{msg:#x} {mp1:#x} {mp2:#x}");
        };
        cases(&[
            (CM_ALLOCRECORD, MAX_RECORD_DATA + 1, 1, 0), (CM_ALLOCRECORD, 0, 0, 0), (CM_ALLOCDETAILFIELDINFO, 0, 0, 0),
            (CM_FREERECORD, one(loose), 0, 0), (CM_FREERECORD, BAD, 1, 0), (CM_FREEDETAILFIELDINFO, one(fi), 0, 0),
        ]);
        cases(&[(CM_FREERECORD, one(NONE), 1, 0), (CM_FREEDETAILFIELDINFO, one(NONE), 1, 0), (CM_REMOVERECORD, one(loose), 1, M1),
                (CM_REMOVERECORD, BAD, 1, M1), (CM_REMOVEDETAILFIELDINFO, one(NONE), 1, M1)]);
        // An array read, one record of it not inserted.
        cases(&[(CM_INVALIDATERECORD, one(NONE), 1, 0), (CM_INVALIDATERECORD, BAD, 1, 0), (CM_QUERYRECORDINFO, one(loose), 1, 0)]);
        cases(&[(CM_INVALIDATERECORD, one(r[0]), 1 | u32::from(CMA_NOREPOSITION | CMA_TEXTCHANGED) << 16, 0)]);
        cases(&[
            (CM_INSERTRECORD, loose, BAD, 0), (CM_INSERTRECORDARRAY, BAD, BAD, 0), (CM_INSERTDETAILFIELDINFO, fi, BAD, 0),
            (CM_QUERYCNRINFO, 0, 92, 0), (CM_QUERYCNRINFO, BAD, 92, 0), (CM_SETCNRINFO, BAD, CMA_DELTA, 0),
            (CM_QUERYDETAILFIELDINFO, NONE, CMA_NEXT, M1), (CM_QUERYDETAILFIELDINFO, 0, 0x7777, M1),
            (CM_QUERYRECORD, NONE, CMA_NEXT, M1), (CM_QUERYRECORD, 0, 0x7777, M1),
            (CM_QUERYRECORDEMPHASIS, NONE, CRA_SELECTED, M1),
            (CM_SETRECORDEMPHASIS, 0, 1 | CRA_SELECTED << 16, 0), (CM_SETRECORDEMPHASIS, loose, 1 | CRA_SELECTED << 16, 0),
            (CM_SETRECORDEMPHASIS, r[0], CRA_CURSORED << 16, 0),
            (CM_EXPANDTREE, NONE, 0, 0), (CM_COLLAPSETREE, loose, 0, 0), (CM_ERASERECORD, loose, 0, 0),
            (CM_SCROLLWINDOW, 0x1111, 5, 0), (CM_ARRANGE, 7, 0, 0), (CM_ARRANGE, CMA_ARRANGEGRID, 3, 0), (CM_ARRANGE, CMA_ARRANGESELECTED, 0, 0), (CM_ARRANGE, CMA_ARRANGESELECTED, CMA_TOP, 0),
            (CM_SETGRIDINFO, 0, 0, 0), (CM_QUERYGRIDINFO, 0, 0, 0), (CM_QUERYGRIDINFO, BAD, 0, 0),
            (CM_QUERYVIEWPORTRECT, BUF, 0, 0), (CM_QUERYVIEWPORTRECT, BAD, u32::from(CMA_WINDOW), 0),
            (CM_MOVETREE, BAD, 0, 0), (CM_SEARCHSTRING, BAD, CMA_FIRST, M1), (CM_OPENEDIT, BAD, 0, 0),
            (CM_QUERYRECORDRECT, BUF, BAD, 0), (CM_QUERYRECORDFROMRECT, CMA_FIRST, BAD, M1),
        ]);
        cases(&[(CM_SEARCHSTRING, block(&[20, 0, 0, 0, CV_TEXT]), CMA_FIRST, M1)]);
        cases(&[(CM_QUERYRECORDFROMRECT, NONE, block(&[24, 0, 0, 9, 9, CMA_PARTIAL]), M1)]);
        for i in 0..4 { f.wr(BUF + 4 * i, 77); }
        cases(&[(CM_QUERYRECORDRECT, BUF, block(&[16, loose, 0, CMA_TEXT]), 0)]);
        assert_eq!((f.rd(BUF), f.rd(BUF + 12)), (0, 0), "an empty rectangle");
        // Moves (record, new parent, order, siblings too).
        for w in [[r[0], 0, CMA_LAST, 1], [r[2], kid, CMA_LAST, 1], [r[0], kid, CMA_FIRST, 0], [r[1], r[0], r[2], 0], [r[1], 0, kid, 0]] {
            cases(&[(CM_MOVETREE, block(&w), 0, 0)]);
        }
        // Inserted already, or still.
        assert_eq!(refused(CM_FREERECORD, one(r[0]), 1), (0, PMERR_RECORD_CURRENTLY_INSERTED));
        block(&[24, CMA_END, 0, 0, 0, 1]);
        assert_eq!(refused(CM_INSERTRECORD, r[0], BUF + 0x740), (0, PMERR_RECORD_CURRENTLY_INSERTED));
        assert_eq!(f.loader.with_cnr(f.cnr, |s, _| (s.records.clone(), s.fields.clone())).unwrap(), before);
        assert_eq!(f.send(CM_FREERECORD, one(loose), 1), 1);
    }

    /// A record as `pRecordOrder` brings its parent; an array's count is of
    /// the root records; the last place is `CMA_LAST` to `CM_MOVETREE`.
    #[test]
    fn records_go_after_a_record_wherever_it_is() {
        let f = fixture(0);
        let r = f.named(&["a", "b"], 0);
        let k = f.alloc(4, 0);
        assert_eq!(f.insert(k[0], 1, CMA_END, r[0]), 3);
        assert_eq!(f.insert(k[1], 1, k[0], 0), 4, "after a child, no parent named");
        assert_eq!(f.send(CM_QUERYRECORD, k[1], u32::from(CMA_PARENT)), r[0]);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_FIRST), (RI_PARENT, r[1]), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 1)] { f.wr(BUF + o, v); }
        assert_eq!(f.send(CM_INSERTRECORDARRAY, f.array(&[k[2]]), BUF), 2, "two at the root level");
        assert_eq!(f.send(CM_REMOVERECORD, f.array(&[k[2]]), 1), 2, "and so when one is removed");
        for (o, v) in [(0, k[0]), (4, 0), (8, CMA_LAST), (12, 0)] { f.wr(BUF + 0x300 + o, v); }
        assert_eq!(f.send(CM_MOVETREE, BUF + 0x300, 0), 1);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_LAST), k[0]);
    }

    /// The stacking walked by `CM_QUERYRECORD` with `CMA_ZORDER`: the last
    /// is drawn last. In another view the order is the items'.
    #[test]
    fn the_stacking_is_walked_in_the_icon_view() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        f.loader.with_cnr(f.cnr, |s, _| s.lower(&[r[2]]));
        let z = CMA_ZORDER << 16;
        let walk = || {
            let mut out = vec![f.send(CM_QUERYRECORD, 0, CMA_FIRST | z)];
            while let n @ 1.. = f.send(CM_QUERYRECORD, *out.last().unwrap(), CMA_NEXT | z) { out.push(n); }
            out
        };
        assert_eq!(walk(), [r[2], r[0], r[1]]);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_LAST | z), r[1]);
        f.loader.with_cnr(f.cnr, |s, _| s.lower(&[r[1]]));
        assert_eq!(walk(), [r[1], r[2], r[0]], "after a change");
        f.set_view(CV_TEXT);
        assert_eq!(walk(), r);
    }

    /// The rectangles of records scrolled out go on where the shown ones
    /// end, in rows and in flowed columns; a search goes on after them.
    #[test]
    fn records_scrolled_out_have_their_places() {
        let f = fixture(0);
        let names: Vec<String> = (0..60).map(|i| format!("record {i}")).collect();
        let r = f.named(&names.iter().map(String::as_str).collect::<Vec<_>>()[..], 0);
        let rect = |rec: u32| {
            for (o, v) in [(0, 16), (4, rec), (8, 0), (12, 0)] { f.wr(BUF + 0x700 + o, v); }
            assert_eq!(f.send(CM_QUERYRECORDRECT, BUF + 0x780, BUF + 0x700), 1);
            [0, 4, 8, 12].map(|o| f.rd(BUF + 0x780 + o) as i32)
        };
        for attr in [CV_TEXT, CV_TEXT | CV_FLOW, CV_TREE] {
            f.set_view(attr);
            let (all, flow) = (r.iter().map(|&x| rect(x)).collect::<Vec<_>>(), attr & CV_FLOW != 0);
            let row_h = f.loader.snapshot(f.cnr).unwrap().frame().row_h;
            if !flow { assert!(all.windows(2).all(|w| w[0][1] - w[1][1] == row_h && w[1][3] == w[0][1])); }
            // Scrolled, every one moves alike.
            f.send(CM_SCROLLWINDOW, if flow { CMA_HORIZONTAL } else { CMA_VERTICAL }, 1);
            let top = f.loader.snapshot(f.cnr).unwrap().top;
            assert_eq!(top, if flow { f.loader.snapshot(f.cnr).unwrap().frame().capacity() } else { 1 }, "a row or column at least");
            let moved: Vec<_> = r.iter().map(|&x| rect(x)).collect();
            let by = |a: [i32; 4], b: [i32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
            let first = by(moved[0], all[0]);
            assert!(first != [0; 4] && all.iter().zip(&moved).all(|(a, m)| by(*m, *a) == first), "{attr:#x} {first:?}");
        }
        f.set_view(CV_TEXT);
        f.send(CM_SCROLLWINDOW, CMA_VERTICAL, 100_000);
        for (o, v) in [(0, 24), (4, 0), (8, 0), (12, 300), (16, 200), (20, CMA_PARTIAL)] { f.wr(BUF + 0x700 + o, v); }
        let top = f.loader.snapshot(f.cnr).unwrap().top;
        assert_eq!(f.send(CM_QUERYRECORDFROMRECT, r[3], BUF + 0x700), r[top], "the first one shown after it");
        assert_eq!(f.send(CM_QUERYRECORDFROMRECT, r[59], BUF + 0x700), 0);
    }

    /// `CM_SEARCHSTRING` finds what is below a collapsed record and, in the
    /// details view, what any column shows.
    #[test]
    fn a_search_looks_everywhere() {
        let f = fixture(0);
        let fis = detail(&f, [0; 3], 0, 2);
        let rows: Vec<u32> = f.loader.snapshot(f.cnr).unwrap().rows.iter().map(|r| r.0).collect();
        f.loader.guest_write_bytes(BUF + 0xE00, b"needle\0").unwrap();
        f.wr(rows[1] + RECORDCORE_SIZE + 8, BUF + 0xE00);
        let find = |view: u32, after: u32| {
            for (o, v) in [(0, 20), (4, BUF + 0xE00), (8, 0), (12, 0), (16, view)] { f.wr(BUF + 0x700 + o, v); }
            f.send(CM_SEARCHSTRING, BUF + 0x700, after)
        };
        assert_eq!((find(CV_DETAIL, CMA_FIRST), find(CV_DETAIL, rows[1])), (rows[1], 0), "the third column");
        f.wr(fis[2] + FI_FLDATA, CFA_STRING | CFA_INVISIBLE);
        assert_eq!(find(CV_DETAIL, CMA_FIRST), 0, "a column nobody sees");
        let kid = f.alloc(1, 12)[0];
        f.wr(kid + RC_PSZTREE, BUF + 0xE00);
        f.insert(kid, 1, CMA_END, rows[0]);
        f.set_view(CV_TREE);
        assert_eq!(f.rd(rows[0] + RC_ATTR) & CRA_EXPANDED, 0);
        assert_eq!(find(CV_TREE, CMA_FIRST), kid);
    }

    /// The patterns of the grid, for five icons on 3 rows of 4 squares.
    #[test]
    fn icons_are_arranged_in_each_pattern() {
        let at = |p: Arrange| (0..5).map(|k| pattern_square(p, k, 3, 4)).collect::<Vec<_>>();
        assert_eq!(at(Arrange::Top), [(0, 0), (1, 0), (2, 0), (3, 0), (0, 1)]);
        assert_eq!(at(Arrange::Bottom), [(0, 2), (1, 2), (2, 2), (3, 2), (0, 1)]);
        assert_eq!(at(Arrange::Left), [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1)]);
        assert_eq!(at(Arrange::Right), [(3, 0), (3, 1), (3, 2), (2, 0), (2, 1)]);
        assert_eq!(at(Arrange::Perimeter), [(0, 0), (1, 0), (2, 0), (3, 0), (0, 1)]);
        assert_eq!((5..8).map(|k| pattern_square(Arrange::Perimeter, k, 3, 4)).collect::<Vec<_>>(), [(3, 1), (0, 2), (3, 2)], "the middle stays free");
        let f = fixture(0);
        let r = f.named(&["a", "b"], 0);
        let mut seen = Vec::new();
        for p in [CMA_TOP, CMA_BOTTOM, CMA_RIGHT] {
            assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGEGRID, p), 1);
            seen.push((f.ptl(r[0]), f.ptl(r[1])));
        }
        let [(top, _), (bottom, next), (right, under)] = seen[..] else { panic!() };
        assert!(bottom.1 < top.1 && bottom.0 == top.0 && next.0 > bottom.0, "{seen:?}");
        assert!(right.0 > top.0 && right.1 == top.1 && under.0 == right.0 && under.1 < right.1, "{seen:?}");
    }

    /// `CMA_ARRANGESELECTED`: the container takes the capture and shows
    /// which way the records will lie, until button 1 says where.
    #[test]
    fn the_user_shows_where_the_selected_icons_go() {
        use crate::loader::constants::{SPTR_SIZENS, SPTR_SIZEWE};
        let f = fixture(CCS_EXTENDSEL);
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            if wm.thread_queue(0).is_none() { let q = wm.create_mq(437); wm.tid_to_hmq.insert(0, q); }
        }
        let r = f.named(&["a", "b", "c"], 0);
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGESTANDARD, 0), 1);
        let ask = |flags| {
            crate::loader::interrupt::begin_call(crate::loader::threads::MAIN_TID, false);
            let done = f.send(CM_ARRANGE, CMA_ARRANGESELECTED, flags);
            crate::loader::interrupt::end_call();
            done
        };
        for &rec in &r { f.send(CM_SETRECORDEMPHASIS, rec, CRA_SELECTED << 16); }
        assert_eq!(ask(CMA_VERTICAL), 0, "nothing is selected");
        for rec in [r[0], r[2]] { f.send(CM_SETRECORDEMPHASIS, rec, 1 | CRA_SELECTED << 16); }
        let before = f.ptl(r[1]);
        let has_it = || f.loader.shared.window_mgr.lock_or_recover().capture.hwnd() == f.cnr;
        assert_eq!(ask(CMA_VERTICAL), 1);
        assert!(has_it());
        assert_eq!(f.loader.container_pointer(f.cnr), Some(SPTR_SIZENS));
        f.send(WM_BUTTON1DOWN, Fx::at(60, 150), 0);
        assert!(!has_it() && f.loader.container_pointer(f.cnr).is_none());
        let (a, c) = (f.ptl(r[0]), f.ptl(r[2]));
        let ih = f.loader.snapshot(f.cnr).unwrap().icon().1;
        let inset = f.loader.snapshot(f.cnr).unwrap().frame().rows;
        assert_eq!(a, (60 - inset.0, 150 - inset.1 - ih), "the first at the point");
        assert!(c.0 == a.0 && c.1 < a.1, "the next below it: {a:?} {c:?}");
        assert_eq!(f.ptl(r[1]), before, "what is not selected stays");
        // Side by side; the pointer outside the work area: nothing moves.
        assert_eq!(ask(CMA_HORIZONTAL), 1);
        assert_eq!(f.loader.container_pointer(f.cnr), Some(SPTR_SIZEWE));
        f.send(WM_BUTTON1DOWN, Fx::at(-5, 150), 0);
        assert!(!has_it() && f.ptl(r[0]) == a && f.ptl(r[2]) == c);
        assert_eq!(ask(CMA_HORIZONTAL), 1);
        f.send(WM_BUTTON1DOWN, Fx::at(20, 100), 0);
        let (a, c) = (f.ptl(r[0]), f.ptl(r[2]));
        assert!(c.1 == a.1 && c.0 > a.0, "{a:?} {c:?}");
        // On the grid: from the square under the point.
        f.set_view(CV_ICON | CV_GRID);
        assert_eq!(ask(CMA_HORIZONTAL), 1);
        f.send(WM_BUTTON1DOWN, Fx::at(20, 150), 0);
        let g = f.loader.cnr_grid(f.cnr).unwrap();
        let icon = f.loader.snapshot(f.cnr).unwrap().icon();
        let first = g.square_at((i64::from(20 - inset.0), i64::from(150 - inset.1)));
        assert_eq!((f.ptl(r[0]), f.ptl(r[2])), (icon_in_square(first, &g, icon), icon_in_square(first + 1, &g, icon)));
        // Esc ends it, and only then is a key taken.
        let was = f.ptl(r[0]);
        assert_eq!(ask(CMA_VERTICAL), 1);
        let key = |vk: u32, up: u32| {
            let (mp1, mp2) = (KC_VIRTUALKEY | up, vk << 16);
            let mut msg = crate::loader::OS2Message { hwnd: f.cnr, msg: WM_CHAR, mp1, mp2, time: 0, x: 0, y: 0, wide: None };
            f.loader.menu_mode_message(&mut msg);
            msg.msg
        };
        assert_eq!((key(VK_DOWN, 0), key(VK_ESC, KC_KEYUP), has_it()), (WM_CHAR, WM_CHAR, true));
        assert_eq!((key(VK_ESC, 0), has_it()), (WM_NULL, false));
        assert!(f.loader.container_pointer(f.cnr).is_none());
        assert_eq!(key(VK_ESC, 0), WM_CHAR, "the program's again");
        f.send(WM_BUTTON1DOWN, Fx::at(20, 20), 0);
        assert_eq!(f.ptl(r[0]), was);
        // The press may be the second of a double click.
        for rec in [r[0], r[2]] { f.send(CM_SETRECORDEMPHASIS, rec, 1 | CRA_SELECTED << 16); }
        assert_eq!(ask(CMA_HORIZONTAL), 1);
        f.send(WM_BUTTON1DBLCLK, Fx::at(20, 150), 0);
        assert!(!has_it());
        for rec in [r[0], r[2]] { f.send(CM_SETRECORDEMPHASIS, rec, 1 | CRA_SELECTED << 16); }
        // Another window took the capture: the press is a click again.
        assert_eq!(ask(CMA_VERTICAL), 1);
        f.loader.shared.window_mgr.lock_or_recover().set_capture(0);
        let a = f.ptl(r[0]);
        f.send(WM_BUTTON1DOWN, Fx::at(20, 20), 0);
        assert_eq!(f.ptl(r[0]), a);
        // Only in the icon view.
        f.set_view(CV_TEXT);
        assert_eq!(ask(CMA_VERTICAL), 0);
    }

    /// The function of `CNRINFO.pSortRecord` sorts what is there when it is
    /// set, and only when it is another; setting anything else leaves the
    /// rows shown where they are.
    #[test]
    fn a_new_sort_function_sorts_at_once() {
        let f = fixture(0);
        let r = keyed(&f, &[3, 1, 2]);
        let set = |fl: u32, pfn: u32| {
            for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
            f.wr(BUF + 0x604, pfn);
            f.loader.dispatch_builtin_control(f.cnr, CM_SETCNRINFO, BUF + 0x600, fl)
        };
        let cmp = |a: u32, b: u32| (f.rd(a + RECORDCORE_SIZE) as i32 - f.rd(b + RECORDCORE_SIZE) as i32) as i16;
        let (ret, asked) = run_sort_with(&f, set(CMA_PSORTRECORD, SORT_PROC), 0, &cmp);
        assert!(ret == 1 && asked >= 2);
        assert_eq!(order(&f), [r[1], r[2], r[0]]);
        assert!(matches!(set(CMA_PSORTRECORD, SORT_PROC), ApiResult::Normal(1)), "the same function: nothing to do");
        // Not the top again.
        assert!(matches!(set(CMA_PSORTRECORD, 0), ApiResult::Normal(1)));
        let many = f.alloc(60, 0);
        f.insert(many[0], 60, CMA_END, 0);
        f.set_view(CV_TEXT);
        f.send(CM_SCROLLWINDOW, CMA_VERTICAL, 200);
        let top = f.loader.snapshot(f.cnr).unwrap().top;
        assert!(top > 0);
        assert!(matches!(set(CMA_DELTA, 0), ApiResult::Normal(1)));
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().top, top);
    }

    /// Keys scroll as the scroll bar does: the owner hears `CN_SCROLL`. The
    /// tree view selects one record, whatever the style.
    #[test]
    fn keys_tell_of_scrolling_and_a_tree_selects_one() {
        let f = fixture(CCS_EXTENDSEL);
        let n = 40;
        let r = f.alloc(n, 0);
        f.insert(r[0], n, CMA_END, 0);
        f.set_view(CV_TREE);
        f.key(VK_HOME, 0);
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        f.key(VK_END, KC_SHIFT);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        let scrolled: Vec<u32> = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter().filter_map(|c| match c.kind {
            OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_SCROLL => Some(block[1]),
            _ => None,
        }).collect();
        assert_eq!(scrolled, [snap.top as u32 * snap.frame().row_h as u32]);
        assert_eq!(r.iter().filter(|&&x| f.rd(x + RC_ATTR) & CRA_SELECTED != 0).count(), 1);
    }

    #[test]
    fn the_threshold_is_reached_once_from_each_side() {
        // 100 records, 10 from an end, 5 rows shown.
        let r = |old: usize, new: usize| delta_reached(100, 10, (old, old + 4), (new, new + 4));
        assert_eq!((r(50, 9), r(10, 9), r(9, 8), r(9, 0), r(12, 10)), (Some(CMA_DELTATOP), Some(CMA_DELTATOP), None, Some(CMA_DELTATOP), None));
        assert_eq!((r(50, 86), r(86, 87), r(87, 95), r(50, 85), r(86, 50)), (Some(CMA_DELTABOT), None, Some(CMA_DELTABOT), None, None));
        // More than there are: at the ends themselves; none: never.
        assert_eq!(delta_reached(10, 50, (0, 4), (5, 9)), Some(CMA_DELTABOT));
        assert_eq!(delta_reached(10, 0, (5, 9), (0, 4)), None);
    }

    /// The owner of a container with a threshold is asked for more records
    /// when the user comes near an end, not when the program scrolls; those
    /// inserted before the shown ones leave these where they are.
    #[test]
    fn the_owner_is_asked_for_more_records() {
        let f = fixture(0);
        let r = f.alloc(60, 0);
        f.insert(r[0], 60, CMA_END, 0);
        f.set_view(CV_TEXT);
        let asked = || std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into_iter().filter_map(|c| match c.kind {
            OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_QUERYDELTA => Some((block[0] == f.cnr, block[1])),
            _ => None,
        }).collect::<Vec<_>>();
        let top = || f.loader.snapshot(f.cnr).unwrap().top;
        let first = || { let s = f.loader.snapshot(f.cnr).unwrap(); s.rows[s.top].0 };
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16 | 45);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16);
        assert_eq!(asked(), [], "no threshold");
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 32, 10);
        assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, CMA_DELTA), 1);
        f.send(CM_SCROLLWINDOW, CMA_VERTICAL, 100_000);
        assert_eq!(asked(), [], "the program scrolled");
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16 | 20);
        assert_eq!(asked(), []);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16 | 9);
        assert_eq!(asked(), [(true, CMA_DELTATOP)]);
        // Ten more in front, ten gone at the end: the same record is first.
        let more = f.alloc(10, 0);
        assert_eq!(f.insert(more[0], 10, CMA_FIRST, 0), 70);
        assert_eq!((first(), top()), (r[9], 19));
        assert_eq!(f.send(CM_REMOVERECORD, f.array(&more[..5]), 5), 65);
        assert_eq!((first(), top()), (r[9], 14));
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16);
        assert_eq!(asked(), [(true, CMA_DELTATOP)]);
        let more = f.alloc(5, 0);
        f.insert(more[0], 5, CMA_FIRST, 0);
        assert_eq!(top(), 5, "the ones asked for are above");
        // Home and End ask for the ends of all there is, moved or not.
        f.key(VK_HOME, 0);
        f.key(VK_HOME, 0);
        f.key(VK_END, 0);
        assert_eq!(asked(), [(true, CMA_DELTAHOME), (true, CMA_DELTAHOME), (true, CMA_DELTAEND)]);
        f.key(VK_HOME, 0);
        let more = f.alloc(5, 0);
        f.insert(more[0], 5, CMA_FIRST, 0);
        assert_eq!(first(), more[0], "at the start of the list");
        // Sorted into their places: the same record is first.
        f.wr(BUF + 0x600 + 4, SORT_PROC);
        f.wr(BUF + 0x600 + 32, 10);
        let by_place = |a: u32, b: u32| if a < b { -1 } else { 1 };
        run_sort_any_storage(&f, f.loader.dispatch_builtin_control(f.cnr, CM_SETCNRINFO, BUF + 0x600, CMA_PSORTRECORD), &by_place);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_SLIDERPOSITION << 16 | 30);
        let (was, at) = (first(), top());
        f.send(CM_REMOVERECORD, f.array(&r[..2]), 2);
        assert_eq!((first(), top()), (was, at - 2));
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 1)] { f.wr(BUF + o, v); }
        for x in [r[1], r[0]] {
            run_sort_any_storage(&f, f.loader.dispatch_builtin_control(f.cnr, CM_INSERTRECORD, x, BUF), &by_place);
        }
        assert_eq!((first(), top()), (was, at));
    }

    #[test]
    fn each_split_window_is_scrolled_by_message() {
        let f = fixture(0);
        let fis = detail(&f, [100, 200, 200], CA_DETAILSVIEWTITLES, 3);
        let bad = |mp1: u32| f.loader.message_failure(|| f.send(CM_HORZSCROLLSPLITWINDOW, mp1, 5));
        assert_eq!(bad(CMA_RIGHT), (0, PMERR_INVALID_PARAMETERS), "not split");
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x608, fis[0]);
        f.wr(BUF + 0x600 + 88, 60);
        f.send(CM_SETCNRINFO, BUF + 0x600, CMA_PFIELDINFOLAST | CMA_XVERTSPLITBAR);
        assert_eq!(bad(CMA_TOP), (0, PMERR_INVALID_PARAMETERS));
        let at = || f.loader.snapshot(f.cnr).unwrap().hscroll;
        assert_eq!((f.send(CM_HORZSCROLLSPLITWINDOW, CMA_LEFT, 20), at()), (1, [20, 0]));
        assert_eq!((f.send(CM_HORZSCROLLSPLITWINDOW, CMA_RIGHT, 30), at()), (1, [20, 30]));
        assert_eq!((f.send(CM_HORZSCROLLSPLITWINDOW, CMA_RIGHT, -100i32 as u32), at()), (1, [20, 0]));
    }

    #[test]
    fn a_records_drag_image_is_the_views_picture() {
        let f = fixture(0);
        let r = f.named(&["a"], 0x11)[0];
        for (o, v) in [(RC_HPTRMINIICON, 0x12), (RC_HBMBITMAP, 0x21), (RC_HBMMINIBITMAP, 0x22)] { f.wr(r + o, v); }
        for (attr, want) in [(CV_ICON, 0x11), (CV_ICON | CV_MINI, 0x12), (CV_NAME | CA_DRAWBITMAP, 0x21), (CV_ICON | CV_MINI | CA_DRAWBITMAP, 0x22)] {
            f.set_view(attr);
            assert_eq!(f.send(CM_QUERYDRAGIMAGE, r, 0), want, "{attr:#x}");
        }
        let bare = f.alloc(1, 0)[0];
        assert_eq!(f.loader.message_failure(|| f.send(CM_QUERYDRAGIMAGE, bare, 0)), (0, 0), "no image");
        assert_eq!(f.loader.message_failure(|| f.send(CM_QUERYDRAGIMAGE, 0x1234, 0)), (0, PMERR_INVALID_PARAMETERS));
    }

    /// `CM_SETTEXTVISIBILITY`: no texts beside pictures, and none to edit;
    /// the text views and the details keep theirs. What is selected shows
    /// on the picture.
    #[test]
    fn texts_can_be_hidden() {
        use crate::gui::surface::DrawOp;
        let f = fixture(0);
        let r = f.named(&["alpha", "beta"], FOLDER);
        let texts = |f: &Fx| f.paint_ops().iter().filter(|o| match o {
            DrawOp::Text { text, .. } | DrawOp::TextFont { text, .. } => text == "alpha",
            _ => false,
        }).count();
        for (attr, hides) in [(CV_ICON, true), (CV_NAME, true), (CV_TREE, true), (CV_TREE | CV_NAME, true), (CV_TEXT, false), (CV_TREE | CV_TEXT, false)] {
            f.set_view(attr);
            assert_eq!(f.send(CM_SETTEXTVISIBILITY, 1, 0), 1);
            assert_eq!(texts(&f), 1, "{attr:#x}");
            let pictures = f.blits().len();
            assert_eq!(f.send(CM_SETTEXTVISIBILITY, 0, 0), 1);
            assert_eq!((texts(&f), f.blits().len()), (usize::from(!hides), pictures), "{attr:#x}");
        }
        f.set_view(CV_ICON);
        f.send(CM_ARRANGE, CMA_ARRANGESTANDARD, 0);
        for (i, v) in [28, f.cnr, r[0], 0, 0, 0, 0].into_iter().enumerate() { f.wr(BUF + 4 * i as u32, v); }
        assert_eq!(f.send(CM_OPENEDIT, BUF, 0), 0, "no text to edit");
        f.send(CM_SETRECORDEMPHASIS, r[1], 1 | CRA_SELECTED << 16);
        let hilite = Painter::new(&f.loader, 0, f.cnr).hilite_bg;
        let icon = f.loader.snapshot(f.cnr).unwrap().icon().0;
        assert!(f.paint_ops().iter().any(|o| matches!(o, DrawOp::Box { x1, x2, color, .. } if *color == hilite && x2 - x1 + 1 == icon)));
        f.send(CM_SETTEXTVISIBILITY, 1, 0);
        assert_eq!(texts(&f), 1);
    }

    /// `CM_SNAPTOGRID`: the chained records into the free squares from the
    /// one dropped on.
    #[test]
    fn dropped_icons_snap_to_the_grid() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c", "d"], 0);
        f.wr(BUF + 0x380, 20);
        f.loader.guest_write::<i16>(BUF + 0x384, 60).unwrap();
        f.loader.guest_write::<i16>(BUF + 0x386, 50).unwrap();
        assert_eq!(f.send(CM_SETGRIDINFO, BUF + 0x380, 0), 1);
        f.send(CM_ARRANGE, CMA_ARRANGEGRID, CMA_TOP);
        let at: Vec<_> = r.iter().map(|&x| f.ptl(x)).collect();
        // d and c, in this order, dropped on the second square (b's).
        f.wr(r[3] + RC_NEXT, r[2]);
        f.wr(r[2] + RC_NEXT, 0);
        let (x, y) = f.loader.shared.window_mgr.lock_or_recover().window_origin(f.cnr).unwrap();
        let rows = f.loader.snapshot(f.cnr).unwrap().frame().rows;
        let drop = |sx: i32, sy: i32| ((x + rows.0 + sx) as u32 & 0xFFFF) | ((y + rows.1 + rows.3 - 1 - sy) as u32) << 16;
        let refused = |rec: u32| f.loader.message_failure(|| f.send(CM_SNAPTOGRID, rec, drop(65, 5)));
        assert_eq!(refused(r[3]), (0, PMERR_INVALID_PARAMETERS), "not the grid view");
        f.set_view(CV_ICON | CV_GRID);
        assert_eq!(f.send(CM_SNAPTOGRID, r[3], drop(65, 5)), 1);
        assert_eq!([f.ptl(r[0]), f.ptl(r[1])], at[..2], "the others stay");
        assert_eq!((f.ptl(r[3]), f.ptl(r[2])), (at[2], at[3]), "past the square taken");
        // Past the last square, over the edges, and lists that are none.
        assert_eq!(f.send(CM_SNAPTOGRID, r[3], drop(-500, 9000)), 1);
        assert_eq!(f.ptl(r[3]).0, at[0].0);
        f.wr(r[2] + RC_NEXT, r[3]);
        assert_eq!((refused(r[3]), refused(0), refused(f.alloc(1, 0)[0])),
                   ((0, PMERR_INVALID_PARAMETERS), (0, PMERR_INVALID_PARAMETERS), (0, PMERR_INVALID_PARAMETERS)));
    }

    /// `CCS_AUTOPOSITION` follows the window's size, font and title too.
    #[test]
    fn automatic_positioning_follows_the_window() {
        let f = fixture(CCS_AUTOPOSITION);
        let r = f.named(&["a", "b", "c", "d", "e"], 0);
        let placed = || r.iter().map(|&x| f.ptl(x)).collect::<Vec<_>>();
        let set = placed();
        let moved = |by: &dyn Fn()| { for &x in &r { f.place(x, 7, 7); } by(); placed() };
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        assert_eq!(moved(&|| { f.send(WM_SIZE, 0, 0); }), set);
        assert_eq!(moved(&|| { f.send(super::super::pm_presparam::WM_PRESPARAMCHANGED, super::super::pm_presparam::PP_FONTNAMESIZE, 0); }), set);
        assert_eq!(moved(&|| { f.send(CM_SETCNRINFO, BUF + 0x600, CMA_CNRTITLE); }), set);
        assert_eq!(moved(&|| { f.send(CM_SETCNRINFO, BUF + 0x600, CMA_DELTA); }), [(7, 7); 5]);
    }

    /// `CA_OWNERDRAW` asks for the title and the expanders of parents too,
    /// and draws what the owner leaves.
    #[test]
    fn the_owner_draws_titles_and_expanders() {
        let f = fixture(0);
        let r = f.named(&["a", "b"], 0);
        let kid = f.alloc(1, 0)[0];
        f.insert(kid, 1, CMA_END, r[0]);
        f.loader.guest_write_bytes(BUF + 0xE00, b"Title\0").unwrap();
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x610, BUF + 0xE00);
        let kinds = |attr: u32| {
            f.wr(BUF + 0x614, attr | CA_OWNERDRAW | CA_CONTAINERTITLE | CA_TITLESEPARATOR);
            f.send(CM_SETCNRINFO, BUF + 0x600, CMA_FLWINDOWATTR | CMA_CNRTITLE);
            f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
            f.paint_ops();
            std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerDrawItem { rec, fi: 0, part } => Some((rec, part)), _ => None,
            }).collect::<Vec<_>>()
        };
        assert_eq!(kinds(CV_TREE | CV_TEXT), [(0, CMA_CNRTITLE), (r[0], CMA_TREEICON), (r[0], CMA_TEXT), (r[1], CMA_TEXT)]);
        assert_eq!(kinds(CV_TREE | CV_NAME).iter().filter(|k| k.1 == CMA_TREEICON).count(), 0, "the name view's is in the picture");
        assert_eq!(kinds(CV_TREE)[..3], [(0, CMA_CNRTITLE), (r[0], CMA_TREEICON), (r[0], CMA_ICON)]);
        let (l, b, rr, t) = f.loader.container_item_rect(f.cnr, r[0], 0, CMA_TREEICON).unwrap();
        assert_eq!((rr - l, t - b), (EXPANDER, EXPANDER));
        assert!(f.loader.container_item_rect(f.cnr, 0, 0, CMA_CNRTITLE).is_some_and(|(l, b, r, t)| r > l && t > b));
        f.send(CM_SETTEXTVISIBILITY, 0, 0);
        assert!(!kinds(CV_NAME).iter().any(|k| k.1 == CMA_TEXT), "hidden texts are not asked for");
    }

    /// Every record of a large selection is told, and one told twice is
    /// told twice.
    #[test]
    fn a_large_selection_is_told_whole() {
        let f = fixture(CCS_EXTENDSEL);
        f.set_view(CV_TEXT);
        let n = 5000;
        let r = f.alloc(n, 0);
        f.insert(r[0], n, CMA_END, 0);
        f.key(VK_HOME, 0);
        f.emphasis_notes();
        f.key(VK_END, KC_SHIFT);
        let on = f.emphasis_notes().iter().filter(|n| n.1 & CRA_SELECTED != 0).count();
        assert_eq!(on, n as usize - 1, "all but the one selected before");
        f.key(VK_HOME, 0);
        assert_eq!(f.emphasis_notes().iter().filter(|n| n.1 & CRA_SELECTED != 0).count(), n as usize - 1);
        for on in [1, 0, 1, 0] { f.send(CM_SETRECORDEMPHASIS, r[9], on | CRA_INUSE << 16); }
        assert_eq!(f.emphasis_notes(), [(r[9], CRA_INUSE); 4]);
    }

    /// Walking the records takes a step for each, not a search: 100,000,
    /// the most a container takes, in well under a second (they took
    /// minutes).
    #[test]
    fn walking_many_records_is_linear() {
        let mut s = CnrState::new(0);
        s.heap.add_arena(0x10_0000, MAX_CNR_ITEMS as u32 * 64);
        let r = s.heap.carve(ItemKind::Record, 64, MAX_CNR_ITEMS as u32).unwrap();
        s.insert(&r, CMA_END, 0).unwrap();
        let start = std::time::Instant::now();
        let mut at = s.query(0, CMA_FIRST).unwrap();
        let mut seen = 0;
        while at != 0 {
            at = s.query(at, CMA_NEXT).unwrap();
            seen += 1;
        }
        assert_eq!(seen, r.len());
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        // The families follow every change.
        s.remove(&r[1..3]);
        assert_eq!(s.query(r[0], CMA_NEXT), Ok(r[3]));
        s.move_tree(r[3], r[0], CMA_FIRST, false).unwrap();
        assert_eq!((s.query(r[0], CMA_NEXT), s.query(r[3], u32::from(CMA_PARENT))), (Ok(r[4]), Ok(r[0])));
        s.insert(&r[1..2], r[0], 0).unwrap();
        assert_eq!(s.query(r[0], CMA_NEXT), Ok(r[1]));
        let mut top = s.sibling_groups(Some(0));
        top[0].1.reverse();
        assert!(s.apply_sorted(&top));
        assert_eq!(s.query(0, CMA_LAST), Ok(r[0]));
    }

    /// Everything collapsed at once: the cursor goes to the outermost
    /// record that hides it, told before the collapses.
    #[test]
    fn collapsing_all_takes_the_cursor_to_the_outermost() {
        let (f, r) = tree_fixture();
        f.set_view(CV_TREE | CV_TEXT);
        f.send(CM_EXPANDTREE, 0, 0);
        f.send(CM_SETRECORDEMPHASIS, r[4], 1 | CRA_CURSORED << 16);
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!(f.send(CM_COLLAPSETREE, 0, 0), 1);
        assert_eq!(f.loader.cnr_cursored(f.cnr), r[0]);
        let told: Vec<OwnerCallKind> = std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls)
            .into_iter().map(|c| c.kind).collect();
        let note = |rec| OwnerCallKind::ContainerNotify { code: CN_EMPHASIS as u16, block: [f.cnr, rec, CRA_CURSORED] };
        let shut = |rec| OwnerCallKind::ContainerValue { code: CN_COLLAPSETREE as u16, mp2: rec };
        assert_eq!(told, [note(r[4]), note(r[0]), shut(r[0]), shut(r[3])]);
    }

    #[test]
    fn insert_query_remove_and_free() {
        let f = fixture(0);
        let r = f.alloc(4, 0);
        assert_eq!(f.insert(r[0], 3, CMA_END, 0), 3);
        assert_eq!(f.insert(r[3], 1, CMA_FIRST, 0), 4, "the chain stops at the count");
        assert_eq!(f.insert(r[0], 1, CMA_END, 0), 0, "inserted already");
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_FIRST), r[3]);
        assert_eq!(f.send(CM_QUERYRECORD, r[3], CMA_NEXT), r[0]);
        assert_eq!(f.send(CM_QUERYRECORD, 0x4444, CMA_NEXT), u32::MAX);
        assert_eq!(f.send(CM_FREERECORD, f.array(&[r[1]]), 1), 0, "inserted records cannot be freed");
        // Remove two and free them; two remain.
        assert_eq!(f.send(CM_REMOVERECORD, f.array(&[r[1], r[2]]), 2 | u32::from(CMA_FREE) << 16), 2);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_LAST), r[0]);
        assert_eq!(f.insert(r[1], 1, CMA_END, 0), 0, "freed: no longer a record");
        // Remove all.
        assert_eq!(f.send(CM_REMOVERECORD, 0, 0), 0);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_FIRST), 0);
    }

    #[test]
    fn single_selection_moves_and_notifies() {
        let f = fixture(0);
        let r = f.alloc(3, 0);
        f.insert(r[0], 3, CMA_END, 0);
        f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_SELECTED << 16);
        assert_eq!(f.emphasis_notes(), vec![(r[0], CRA_SELECTED)]);
        f.send(CM_SETRECORDEMPHASIS, r[2], 1 | CRA_SELECTED << 16);
        assert_eq!(f.emphasis_notes(), vec![(r[0], CRA_SELECTED), (r[2], CRA_SELECTED)], "the old one loses it");
        assert_eq!(f.rd(r[0] + RC_ATTR) & CRA_SELECTED, 0);
        assert_eq!(f.send(CM_QUERYRECORDEMPHASIS, CMA_FIRST, CRA_SELECTED), r[2]);
        assert_eq!(f.send(CM_QUERYRECORDEMPHASIS, r[2], CRA_SELECTED), 0);
        assert_eq!(f.send(CM_SETRECORDEMPHASIS, 0x5555, 1 | CRA_SELECTED << 16), 0, "not a record");
    }

    #[test]
    fn clicks_and_keys_select_and_enter() {
        let f = fixture(CCS_EXTENDSEL);
        let r = f.alloc(4, 0);
        f.insert(r[0], 4, CMA_END, 0);
        f.send(CM_SETCNRINFO, {
            for i in 0..23 { f.wr(BUF + 0x200 + 4 * i, 0); }
            f.wr(BUF + 0x200 + 20, CV_TEXT);
            BUF + 0x200
        }, CMA_FLWINDOWATTR);
        // Rows from the top: 200 - 1 border, 18 pels each; row 1 is y 163..180.
        f.send(WM_BUTTON1DOWN, Fx::at(20, 170), 0);
        let attr = |i: usize| f.rd(r[i] + RC_ATTR);
        assert_eq!(attr(1) & (CRA_SELECTED | CRA_CURSORED), CRA_SELECTED | CRA_CURSORED);
        assert_eq!(f.posted(), vec![(CN_SETFOCUS, f.cnr)]);
        // Shift+Down twice extends the range from the anchor.
        f.key(VK_DOWN, KC_SHIFT);
        f.key(VK_DOWN, KC_SHIFT);
        let selected: Vec<bool> = (0..4).map(|i| attr(i) & CRA_SELECTED != 0).collect();
        assert_eq!(selected, vec![false, true, true, true]);
        assert_ne!(attr(3) & CRA_CURSORED, 0);
        f.emphasis_notes();
        // Enter reports the cursored record from the keyboard; a double
        // click the one under the pointer.
        f.key(VK_NEWLINE, 0);
        assert_eq!(f.enter_notes(), vec![[f.cnr, 1, r[3]]]);
        f.send(WM_BUTTON1DBLCLK, Fx::at(20, 190), 0);
        assert_eq!(f.enter_notes(), vec![[f.cnr, 0, r[0]]]);
    }

    /// Each click chooses a record or lets it go, whatever else is chosen.
    #[test]
    fn a_click_toggles_a_record_of_several() {
        for (style, after) in [(CCS_MULTIPLESEL, [vec![1], vec![0, 1], vec![0]]), (CCS_EXTENDSEL, [vec![1], vec![0], vec![1]])] {
            let f = fixture(style);
            let r = f.alloc(4, 0);
            f.insert(r[0], 4, CMA_END, 0);
            for i in 0..23 { f.wr(BUF + 0x200 + 4 * i, 0); }
            f.wr(BUF + 0x200 + 20, CV_TEXT);
            f.send(CM_SETCNRINFO, BUF + 0x200, CMA_FLWINDOWATTR);
            for (y, want) in [170, 190, 170].into_iter().zip(after) {
                f.send(WM_BUTTON1DOWN, Fx::at(20, y), 0);
                f.send(WM_BUTTON1UP, Fx::at(20, y), 0);
                let chosen: Vec<i32> = (0..4).filter(|&i| f.rd(r[i as usize] + RC_ATTR) & CRA_SELECTED != 0).collect();
                assert_eq!(chosen, want, "{style:#x}");
            }
        }
    }

    #[test]
    fn cnrinfo_and_detail_fields_through_messages() {
        let f = fixture(0);
        for i in 0..23 { f.wr(BUF + 4 * i, 0); }
        f.wr(BUF + 20, CV_DETAIL | CA_DETAILSVIEWTITLES);
        f.wr(BUF + 16, 0x7000);
        assert_eq!(f.send(CM_SETCNRINFO, BUF, CMA_FLWINDOWATTR | CMA_CNRTITLE), 1);
        let fi = f.send(CM_ALLOCDETAILFIELDINFO, 2, 0);
        let fi2 = f.rd(fi + FI_NEXT);
        for (o, v) in [(0, 16), (FII_ORDER, CMA_END), (FII_INVALIDATE, 1), (FII_COUNT, 2)] { f.wr(BUF + 0x80 + o, v); }
        assert_eq!(f.send(CM_INSERTDETAILFIELDINFO, fi, BUF + 0x80), 2);
        assert_eq!(f.send(CM_QUERYDETAILFIELDINFO, fi, CMA_NEXT), fi2);
        assert_eq!(f.send(CM_FREEDETAILFIELDINFO, f.array(&[fi]), 1), 0, "inserted");
        let r = f.alloc(1, 0);
        f.insert(r[0], 1, CMA_END, 0);
        assert_eq!(f.send(CM_QUERYCNRINFO, BUF + 0x400, CNRINFO_SIZE), CNRINFO_SIZE);
        assert_eq!((f.rd(BUF + 0x400 + 16), f.rd(BUF + 0x400 + 20), f.rd(BUF + 0x400 + 36), f.rd(BUF + 0x400 + 84)),
                   (0x7000, CV_DETAIL | CA_DETAILSVIEWTITLES, 1, 2));
        assert_eq!(f.send(CM_QUERYCNRINFO, BUF + 0x400, 8), 8, "only what fits");
        assert_eq!(f.send(CM_REMOVEDETAILFIELDINFO, f.array(&[fi]), 1 | u32::from(CMA_FREE) << 16), 1);
        assert_eq!(f.send(CM_QUERYDETAILFIELDINFO, 0, CMA_FIRST), fi2);
    }

    #[test]
    fn field_values_stay_inside_their_record() {
        let f = fixture(0);
        let r = f.alloc(1, 12)[0];
        let fi = f.send(CM_ALLOCDETAILFIELDINFO, 1, 0);
        let size = RECORDCORE_SIZE + 12;
        f.wr(fi + FI_OFFSTRUCT, RECORDCORE_SIZE);
        f.wr(r + RECORDCORE_SIZE, 4096);
        assert_eq!(f.loader.field_value(f.cnr, r, size, fi, CFA_ULONG), "4,096");
        f.wr(fi + FI_OFFSTRUCT, RECORDCORE_SIZE + 4);
        f.loader.guest_write_bytes(r + RECORDCORE_SIZE + 4, &[9, 3, 0xEA, 0x07]).unwrap();
        assert_eq!(f.loader.field_value(f.cnr, r, size, fi, CFA_DATE).len(), 10);
        f.wr(fi + FI_OFFSTRUCT, size - 2);
        assert_eq!(f.loader.field_value(f.cnr, r, size, fi, CFA_ULONG), "", "past the record's end");
        f.wr(fi + FI_OFFSTRUCT, u32::MAX - 1);
        assert_eq!(f.loader.field_value(f.cnr, r, size, fi, CFA_ULONG), "");
    }

    #[test]
    fn destroying_the_container_gives_its_arenas_back() {
        let f = fixture(0);
        let before = f.loader.shared.mem_mgr.lock_or_recover().next_free;
        let r = f.alloc(2, 0);
        f.insert(r[0], 2, CMA_END, 0);
        assert!(f.loader.shared.mem_mgr.lock_or_recover().next_free > before);
        f.loader.shared.window_mgr.lock_or_recover().destroy_window(f.cnr);
        f.loader.free_pending_guest_blocks();
        assert_eq!(f.loader.shared.mem_mgr.lock_or_recover().next_free, before);
    }

    #[test]
    fn search_finds_by_prefix_or_substring() {
        let f = fixture(0);
        let r = f.alloc(3, 0);
        f.insert(r[0], 3, CMA_END, 0);
        for (i, t) in ["Alpha", "beta", "Gamma alpha"].iter().enumerate() {
            let at = BUF + 0x600 + 0x20 * i as u32;
            f.loader.guest_write_bytes(at, format!("{t}\0").as_bytes()).unwrap();
            f.wr(r[i] + RC_PSZTEXT, at);
        }
        f.loader.guest_write_bytes(BUF + 0x700, b"alpha\0").unwrap();
        for (o, v) in [(0, 20), (SS_PSZ, BUF + 0x700), (SS_PREFIX, 1), (SS_CASE, 0), (SS_VIEW, CV_TEXT)] { f.wr(BUF + 0x780 + o, v); }
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, CMA_FIRST), r[0]);
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, r[0]), 0, "no other prefix match");
        f.wr(BUF + 0x780 + SS_PREFIX, 0);
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, r[0]), r[2], "substring");
        f.wr(BUF + 0x780 + SS_CASE, 1);
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, CMA_FIRST), r[2], "case-sensitive");
        // CV_EXACTLENGTH: the whole text.
        f.wr(BUF + 0x780 + SS_CASE, 0);
        f.wr(BUF + 0x780 + SS_VIEW, CV_TEXT | CV_EXACTLENGTH);
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, CMA_FIRST), r[0]);
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, r[0]), 0, "\"Gamma alpha\" is more");
    }


    /// Run sort `r` (a call chain or an immediate result) to its end,
    /// answering each comparison as `cmp` says; the result and how many
    /// comparisons were asked.
    fn run_sort(f: &Fx, r: ApiResult, cmp: &dyn Fn(u32, u32) -> i16) -> (u32, usize) { run_sort_with(f, r, SORT_STORAGE, cmp) }

    /// [`run_sort`] with the function's third argument `storage`.
    fn run_sort_with(f: &Fx, r: ApiResult, storage: u32, cmp: &dyn Fn(u32, u32) -> i16) -> (u32, usize) {
        use crate::loader::pm_hook::ChainEnd;
        let mut chain = match r {
            ApiResult::Normal(v) => return (v, 0),
            ApiResult::CallChain(c) => c,
            other => panic!("{other:?}"),
        };
        let mut asked = 0;
        loop {
            let CallStep::Guest { proc_addr, args, .. } = chain.steps.pop_front().unwrap() else { panic!() };
            assert_eq!((proc_addr, args.len(), args[2]), (SORT_PROC, 3, storage));
            asked += 1;
            chain.returned(cmp(args[0], args[1]) as u16 as u32, false);
            match f.loader.finish_chain(&chain) {
                ChainEnd::Next(next) => chain = next,
                ChainEnd::Return(v) => return (v, asked),
                other => panic!("{other:?}"),
            }
        }
    }

    const SORT_PROC: u32 = 0x0050_0000;
    const SORT_STORAGE: u32 = 0x1234;

    fn order(f: &Fx) -> Vec<u32> {
        let mut out = Vec::new();
        let mut r = f.send(CM_QUERYRECORD, 0, CMA_FIRST);
        while r != 0 && r != u32::MAX {
            out.push(r);
            r = f.send(CM_QUERYRECORD, r, CMA_NEXT);
        }
        out
    }

    #[test]
    fn the_sort_job_is_a_stable_merge_sort() {
        let keys: Vec<u32> = vec![5, 3, 9, 3, 1, 8, 2, 7, 3, 0, 6];
        // Records 100.. carry keys; equal keys keep their order.
        let recs: Vec<u32> = (0..keys.len() as u32).map(|i| 100 + i).collect();
        let key = |r: u32| keys[(r - 100) as usize];
        let mut job = SortJob::new(1, 0, 0, vec![(0, recs.clone()), (7, vec![200]), (8, vec![])]);
        let mut answer = None;
        let mut asked = 0;
        while let Some((a, b)) = job.step(answer) {
            asked += 1;
            answer = Some(key(a).cmp(&key(b)) as i16);
        }
        assert!(asked <= keys.len() * 4, "n log n comparisons, got {asked}");
        let groups = job.into_groups();
        let mut want = recs.clone();
        want.sort_by_key(|&r| key(r));
        assert_eq!(groups.iter().find(|g| g.0 == 0).unwrap().1, want);
        assert_eq!(groups.len(), 3, "short groups pass through");
        let mut empty = SortJob::new(2, 0, 0, vec![(0, vec![1])]);
        assert_eq!(empty.step(None), None);
    }

    #[test]
    fn tree_order_follows_expansion_and_filters() {
        let records = [(1, 0), (2, 0), (11, 1), (12, 1), (111, 11), (21, 2)];
        let all = tree_order(&records, &|_| true, &|_| true);
        assert_eq!(all, vec![(1, 0, true), (11, 1, true), (111, 2, false), (12, 1, false), (2, 0, true), (21, 1, false)]);
        let closed = tree_order(&records, &|r| r == 1, &|r| r != 12);
        assert_eq!(closed, vec![(1, 0, true), (11, 1, true), (2, 0, true)], "11 and 2 closed, 12 filtered");
    }

    #[test]
    fn sorted_groups_go_back_into_their_places() {
        let (mut s, r) = heap_with(5);
        s.insert(&r[0..3], CMA_END, 0).unwrap();
        s.insert(&r[3..5], CMA_END, r[0]).unwrap();
        let groups = s.sibling_groups(None);
        assert_eq!(groups, vec![(0, r[0..3].to_vec()), (r[0], r[3..5].to_vec())]);
        assert!(s.apply_sorted(&[(0, vec![r[2], r[0], r[1]]), (r[0], vec![r[4], r[3]])]));
        assert_eq!(s.records, vec![(r[2], 0), (r[0], 0), (r[1], 0), (r[4], r[0]), (r[3], r[0])]);
        assert!(!s.apply_sorted(&[(0, vec![r[0], r[1]])]), "a group that changed");
        assert_eq!(s.sibling_groups(Some(r[0])), vec![(r[0], vec![r[4], r[3]])]);
    }

    /// Records whose ULONG after the core is `keys[i]`, inserted in order.
    fn keyed(f: &Fx, keys: &[u32]) -> Vec<u32> {
        let r = f.alloc(keys.len() as u32, 4);
        for (i, &k) in keys.iter().enumerate() { f.wr(r[i] + RECORDCORE_SIZE, k); }
        f.insert(r[0], keys.len() as u32, CMA_END, 0);
        r
    }

    #[test]
    fn cm_sortrecord_asks_the_application_for_each_comparison() {
        let f = fixture(0);
        let r = keyed(&f, &[40, 10, 30, 20]);
        let cmp = |a: u32, b: u32| (f.rd(a + RECORDCORE_SIZE) as i32 - f.rd(b + RECORDCORE_SIZE) as i32) as i16;
        let (ret, asked) = run_sort(&f, f.loader.dispatch_builtin_control(f.cnr, CM_SORTRECORD, SORT_PROC, SORT_STORAGE), &cmp);
        assert_eq!(ret, 1);
        assert!(asked >= 3);
        assert_eq!(order(&f), vec![r[1], r[3], r[2], r[0]]);
        // One record: nothing to compare.
        let g = fixture(0);
        keyed(&g, &[1]);
        for pfn in [SORT_PROC, 0] {
            assert_eq!(g.loader.message_failure(|| g.send(CM_SORTRECORD, pfn, 0)), (0, PMERR_COMPARISON_FAILED));
        }
    }

    #[test]
    fn a_sort_function_in_cnrinfo_sorts_on_insertion() {
        let f = fixture(0);
        for i in 0..23 { f.wr(BUF + 0x200 + 4 * i, 0); }
        f.wr(BUF + 0x200 + 4, SORT_PROC);
        f.send(CM_SETCNRINFO, BUF + 0x200, CMA_PSORTRECORD);
        let r = f.alloc(3, 4);
        for (i, k) in [3u32, 1, 2].iter().enumerate() { f.wr(r[i] + RECORDCORE_SIZE, *k); }
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 3)] {
            f.wr(BUF + o, v);
        }
        let cmp = |a: u32, b: u32| (f.rd(a + RECORDCORE_SIZE) as i32 - f.rd(b + RECORDCORE_SIZE) as i32) as i16;
        let res = f.loader.dispatch_builtin_control(f.cnr, CM_INSERTRECORD, r[0], BUF);
        let ApiResult::CallChain(c) = &res else { panic!("expected a sort chain") };
        let Some(CallStep::Guest { proc_addr, args, .. }) = c.steps.front() else { panic!() };
        assert_eq!((*proc_addr, args[2]), (SORT_PROC, 0), "pStorage is NULL when inserting");
        let (count, _) = run_sort_any_storage(&f, res, &cmp);
        assert_eq!(count, 3, "the insertion count");
        assert_eq!(order(&f), vec![r[1], r[2], r[0]]);
    }

    /// [`run_sort`] without checking `pStorage`.
    fn run_sort_any_storage(f: &Fx, r: ApiResult, cmp: &dyn Fn(u32, u32) -> i16) -> (u32, usize) {
        use crate::loader::pm_hook::ChainEnd;
        let mut chain = match r {
            ApiResult::Normal(v) => return (v, 0),
            ApiResult::CallChain(c) => c,
            other => panic!("{other:?}"),
        };
        let mut asked = 0;
        loop {
            let CallStep::Guest { args, .. } = chain.steps.pop_front().unwrap() else { panic!() };
            asked += 1;
            chain.returned(cmp(args[0], args[1]) as u16 as u32, false);
            match f.loader.finish_chain(&chain) {
                ChainEnd::Next(next) => chain = next,
                ChainEnd::Return(v) => return (v, asked),
                other => panic!("{other:?}"),
            }
        }
    }

    const FILTER_PROC: u32 = 0x6100;

    /// The records filter `started` asks about, each answered by `keep`,
    /// and what its message returns.
    fn run_filter(f: &Fx, started: ApiResult, storage: u32, keep: &mut dyn FnMut(u32) -> bool) -> (Vec<u32>, u32) {
        use crate::loader::pm_hook::ChainEnd;
        let ApiResult::CallChain(mut chain) = started else { panic!("expected a filter chain") };
        let mut asked = Vec::new();
        loop {
            let Some(CallStep::Guest { proc_addr, args, .. }) = chain.steps.pop_front() else { panic!("a call") };
            assert_eq!((proc_addr, args[1], chain.steps.len()), (FILTER_PROC, storage, 0), "the function with pStorage");
            asked.push(args[0]);
            chain.returned(u32::from(keep(args[0])), false);
            // (As the container of another thread: each part is that one's.)
            chain.tid = 5;
            match f.loader.finish_chain(&chain) {
                ChainEnd::Next(next) => { assert_eq!(next.tid, 5); chain = next; }
                ChainEnd::Return(v) => return (asked, v),
                other => panic!("{other:?}"),
            }
        }
    }

    /// A grid square beyond every work area has a place still, and no sum
    /// of the program's sizes overflows.
    #[test]
    fn a_grid_square_far_off_has_a_place() {
        assert_eq!(grid_square_rect(5, (10, 20), 3, 100), (10, 60, 20, 80));
        for (number, square) in [(u32::MAX, (10, 20)), (u32::MAX, (i32::MAX, i32::MAX)), (40_000_000, (1, i32::MAX))] {
            let (l, b, r, t) = grid_square_rect(number, square, 3, i32::MAX);
            assert!(l <= r && b <= t && [l, b, r, t].iter().all(|v| v.unsigned_abs() <= 1 << 28), "{number} {square:?}");
        }
    }

    #[test]
    fn cm_filter_asks_about_every_record_and_hides_the_rejected() {
        let f = fixture(0);
        let r = keyed(&f, &[1, 2, 3, 4]);
        // A child of the first record is asked about too.
        let kid = f.alloc(1, 4)[0];
        f.wr(kid + RECORDCORE_SIZE, 6);
        f.insert(kid, 1, CMA_END, r[0]);
        let res = f.loader.dispatch_builtin_control(f.cnr, CM_FILTER, FILTER_PROC, 0x77);
        // Keep the even keys.
        let (asked, ret) = run_filter(&f, res, 0x77, &mut |r| f.rd(r + RECORDCORE_SIZE).is_multiple_of(2));
        assert_eq!((asked.as_slice(), ret), (&[r[0], r[1], r[2], r[3], kid][..], 1));
        let filtered: Vec<bool> = asked.iter().map(|&x| f.rd(x + RC_ATTR) & CRA_FILTERED != 0).collect();
        assert_eq!(filtered, vec![true, false, true, false, false]);
        // CMA_FILTER passes over filtered records; plain queries do not.
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_FIRST | CMA_FILTER), r[1]);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_FIRST), r[0]);
        assert_eq!(f.send(CM_QUERYRECORD, r[1], CMA_NEXT | CMA_FILTER), r[3]);
        assert_eq!(f.send(CM_QUERYRECORD, 0, CMA_LAST | CMA_FILTER), r[3]);
        assert_eq!(f.send(CM_QUERYRECORD, r[3], CMA_PREV | CMA_FILTER), r[1]);
        assert_eq!(f.send(CM_QUERYRECORD, r[0], u32::from(CMA_FIRSTCHILD) | CMA_FILTER), kid);
        // The shown rows are the even ones.
        let shown: Vec<u32> = f.loader.snapshot(f.cnr).unwrap().rows.iter().map(|&(x, _)| x).collect();
        assert_eq!(shown, vec![r[1], r[3]]);
        // No function: everything is shown again, at once.
        assert_eq!(f.send(CM_FILTER, 0, 0), 1);
        assert!(asked.iter().all(|&x| f.rd(x + RC_ATTR) & CRA_FILTERED == 0));
    }

    #[test]
    fn a_stale_filter_marks_nothing_and_skips_removed_records() {
        let f = fixture(0);
        let r = keyed(&f, &[1, 2, 3]);
        let started = f.loader.dispatch_builtin_control(f.cnr, CM_FILTER, FILTER_PROC, 0);
        // The second record is removed, and may be freed, while the
        // application answers about the first: it is not asked about.
        let (asked, ret) = run_filter(&f, started, 0, &mut |rec| {
            if rec == r[0] { f.send(CM_REMOVERECORD, f.array(&[r[1]]), 1); }
            false
        });
        assert_eq!((asked, ret), (vec![r[0], r[2]], 1));
        assert_eq!(f.rd(r[1] + RC_ATTR) & CRA_FILTERED, 0, "a removed record is left alone");
        assert_ne!(f.rd(r[2] + RC_ATTR) & CRA_FILTERED, 0, "answers stay with their records");
        // A filter replaced by a newer one does nothing when it ends.
        let ApiResult::CallChain(old) = f.loader.dispatch_builtin_control(f.cnr, CM_FILTER, FILTER_PROC, 0) else { panic!() };
        let _new = f.loader.dispatch_builtin_control(f.cnr, CM_FILTER, FILTER_PROC, 0);
        assert_eq!(f.loader.finish_chain(&old), crate::loader::pm_hook::ChainEnd::Return(0));
    }

    #[test]
    fn records_removed_during_a_sort_leave_the_order_alone() {
        let f = fixture(0);
        let r = keyed(&f, &[3, 2, 1]);
        let ApiResult::CallChain(mut chain) = f.loader.dispatch_builtin_control(f.cnr, CM_SORTRECORD, SORT_PROC, SORT_STORAGE)
        else { panic!() };
        // The comparison function removes a record.
        f.send(CM_REMOVERECORD, f.array(&[r[1]]), 1);
        use crate::loader::pm_hook::ChainEnd;
        let mut steps = 0;
        let ret = loop {
            if steps > 0 {
                let Some(CallStep::Guest { args, .. }) = chain.steps.front() else { panic!("a comparison") };
                assert!(!args[..2].contains(&r[1]), "the program may have freed it");
            }
            chain.steps.clear();
            chain.returned(1, false);
            steps += 1;
            match f.loader.finish_chain(&chain) {
                ChainEnd::Next(n) => chain = n,
                ChainEnd::Return(v) => break v,
                other => panic!("{other:?}"),
            }
            assert!(steps < 20);
        };
        assert_eq!(ret, 0, "not applied");
        assert_eq!(order(&f), vec![r[0], r[2]]);
    }

    const CMA_PARTIAL: u32 = 0x2000;
    const CMA_ITEMORDER: u32 = 0x0001;
    const FOLDER: u32 = SYS_HPOINTER_BASE + SPTR_FOLDER;

    impl Fx {
        /// The drawing operations of one paint of the container.
        fn paint_ops(&self) -> Vec<crate::gui::surface::DrawOp> { self.loader.painted(self.cnr) }
        fn blits(&self) -> Vec<(i32, i32, u32, u32)> {
            self.paint_ops().into_iter().filter_map(|o| match o {
                crate::gui::surface::DrawOp::Blit { x, y, w, h, src: Some(_), .. }
                | crate::gui::surface::DrawOp::BlitAlpha { x, y, w, h, .. } => Some((x, y, w, h)),
                _ => None,
            }).collect()
        }
        /// Records with texts `texts` (pszIcon / pszText / pszName / pszTree
        /// all the same) and icon `hptr`, inserted at the end.
        fn named(&self, texts: &[&str], hptr: u32) -> Vec<u32> {
            let r = self.alloc(texts.len() as u32, 0);
            for (i, t) in texts.iter().enumerate() {
                let at = BUF + 0x800 + 0x40 * i as u32;
                self.loader.guest_write_bytes(at, format!("{t}\0").as_bytes()).unwrap();
                for o in [RC_PSZICON, RC_PSZTEXT, RC_PSZNAME, RC_PSZTREE] { self.wr(r[i] + o, at); }
                self.wr(r[i] + RC_HPTRICON, hptr);
            }
            self.insert(r[0], texts.len() as u32, CMA_END, 0);
            r
        }
        fn place(&self, rec: u32, x: i32, y: i32) {
            self.wr(rec + RC_PTLX, x as u32);
            self.wr(rec + RC_PTLY, y as u32);
            self.changed(rec);
        }
        /// What was written in `rec` counts from now on.
        fn changed(&self, rec: u32) {
            self.wr(BUF + 0x1F0, rec);
            assert_eq!(self.send(CM_INVALIDATERECORD, BUF + 0x1F0, 1 | u32::from(CMA_NOREPOSITION) << 16), 1);
        }
        fn ptl(&self, rec: u32) -> (i32, i32) { (self.rd(rec + RC_PTLX) as i32, self.rd(rec + RC_PTLY) as i32) }
        fn notes(&self) -> Vec<(u32, [u32; 7])> {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            std::mem::take(&mut wm.owner_calls).into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerEdit { code, block } => Some((u32::from(code), block)),
                _ => None,
            }).collect()
        }
    }

    /// Round thirty-six: a record's text is read where the program has
    /// it, with no stand-in; a title the container keeps is its stand-in,
    /// kept by the container and released when it is destroyed, the
    /// memory staying the program's. Container after container: none is
    /// left behind.
    #[test]
    fn a_containers_stand_ins_go_with_it() {
        use crate::loader::guest_ptr::GuestPtr;
        let f = fixture(0);
        let l = &f.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x10000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let put = |at: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(at), bytes).unwrap();
        let made = || l.shared.we_aliases.lock_or_recover().made();
        // A record's text in the area: drawn, no stand-in made.
        let rec = f.send(CM_ALLOCRECORD, 8, 1);
        put(far + 0x8000, b"alpha\0");
        l.guest_write::<u64>(rec + 56, far + 0x8000).unwrap();
        assert_eq!(l.record_text(f.cnr, rec, View::Text, false), "alpha");
        assert_eq!(made(), 0, "followed, not kept");
        let client = l.shared.window_mgr.lock_or_recover().get_window(f.cnr).unwrap().parent;
        for i in 0..4u64 {
            let cnr = {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                let h = wm.create_window(CLASS_CONTAINER.into(), client, f.hmq);
                wm.build_container(h);
                h
            };
            // A CNRINFO with its title, both in the area (pszCnrTitle at 28).
            let (info, title) = (far + 0x100 * i, far + 0x4000 + 0x100 * i);
            put(title, format!("title {i}\0").as_bytes());
            put(info, &[0; 108]);
            put(info + 28, &title.to_le_bytes());
            let set = l.with_builtin_message(cnr, CM_SETCNRINFO, info, u64::from(CMA_CNRTITLE),
                                             |a, b| l.dispatch_builtin_control(cnr, CM_SETCNRINFO, a, b));
            assert!(matches!(set, Some(ApiResult::Normal(1))));
            let kept = l.with_cnr(cnr, |c, _| c.info.title).unwrap();
            assert_eq!(l.alias_address(kept), Some(title), "kept as its stand-in");
            assert_eq!(made(), 1, "the CNRINFO's own stand-in lived as long as the message");
            // A structure only read (written) while the message is handled,
            // at ever new places: no stand-in stays (the review's finding).
            for k in 0..64u64 {
                let out = far + 0xA000 + 0x80 * k;
                let asked = l.with_builtin_message(cnr, CM_QUERYCNRINFO, out, 108, |a, b| l.dispatch_builtin_control(cnr, CM_QUERYCNRINFO, a, b));
                assert!(matches!(asked, Some(ApiResult::Normal(n)) if n > 0), "{k}: {asked:?}");
            }
            assert_eq!(made(), 1, "the title's alone");
            l.shared.window_mgr.lock_or_recover().destroy_window(cnr);
            l.free_pending_guest_blocks();
            assert_eq!((made(), l.alias_address(kept)), (0, None), "container {i}: released with it");
            assert_eq!(l.string_at(GuestPtr::wide(title)), format!("title {i}"), "the memory is the program's still");
        }
    }

    /// Round thirty-four: the structures and arrays a message names are
    /// read where the program has them, in the reservation area too (they
    /// were read through the stand-in's word: no memory).
    #[test]
    fn a_we_programs_container_structures_lie_in_the_area() {
        use crate::loader::guest_ptr::GuestPtr;
        let f = fixture(0);
        let l = &f.loader;
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let put = |at: u64, bytes: &[u8]| l.write_bytes_at(GuestPtr::wide(at), bytes).unwrap();
        let put32 = |at: u64, v: u32| put(at, &v.to_le_bytes());
        let put64 = |at: u64, v: u64| put(at, &v.to_le_bytes());
        let wr64 = |a: u32, v: u64| l.guest_write::<u64>(a, v).unwrap();
        let rd64 = |a: u32| l.guest_read::<u64>(a).unwrap();
        let send = |msg: u32, mp1: u64, mp2: u64| l.with_builtin_mparams(mp1, mp2, |a, b| f.send(msg, a, b)).unwrap();
        let first = f.send(CM_ALLOCRECORD, 8, 3);
        let second = rd64(first + 16) as u32;
        let third = rd64(second + 16) as u32;
        // Texts in the area, named by the records' 8-byte pszText.
        for (i, (r, t)) in [(first, "alpha"), (second, "beta"), (third, "gamma")].into_iter().enumerate() {
            let at = far + 0x800 + 0x40 * i as u64;
            put(at, format!("{t}\0").as_bytes());
            wr64(r + 56, at);
        }
        // The RECORDINSERT (32 bytes) in the area.
        put32(far, 32);
        put64(far + 4, u64::from(CMA_END));
        put64(far + 12, 0);
        for (o, v) in [(20, 1), (24, CMA_TOP), (28, 3)] { put32(far + o, v); }
        assert_eq!(send(CM_INSERTRECORD, u64::from(first), far), 3);
        // The CNRINFO (108 bytes) there: flWindowAttr at 36.
        put(far + 0x600, &[0; 108]);
        put32(far + 0x600 + 36, CV_TEXT);
        assert_eq!(send(CM_SETCNRINFO, far + 0x600, u64::from(CMA_FLWINDOWATTR)), 1);
        // A SEARCHSTRING and its string there.
        put(far + 0x700, b"gam\0");
        put32(far + 0x780, 24);
        put64(far + 0x784, far + 0x700);
        for (o, v) in [(12, 1), (16, 0), (20, CV_TEXT)] { put32(far + 0x780 + o, v); }
        assert_eq!(send(CM_SEARCHSTRING, far + 0x780, u64::from(CMA_FIRST)), third);
        // An array of record pointers there: one record removed.
        put64(far + 0x900, u64::from(second));
        assert_eq!(send(CM_REMOVERECORD, far + 0x900, 1), 2);
        assert_eq!(f.send(CM_QUERYRECORD, first, (CMA_ITEMORDER << 16) | CMA_NEXT), third);
        // A QUERYRECFROMRECT there (cb, rect, fsSearch): no record far off.
        put32(far + 0xA00, 24);
        for (o, v) in [(4, 5000), (8, 5000), (12, 5010), (16, 5010), (20, CMA_PARTIAL)] { put32(far + 0xA00 + o, v); }
        assert_eq!(send(CM_QUERYRECORDFROMRECT, u64::from(CMA_FIRST), far + 0xA00), 0);
        for (o, v) in [(4, 0), (8, 0), (12, 400), (16, 300)] { put32(far + 0xA00 + o, v); }
        assert_eq!(send(CM_QUERYRECORDFROMRECT, u64::from(CMA_FIRST), far + 0xA00), first);
        // A structure that is no memory fails as before.
        assert_eq!(send(CM_SETCNRINFO, far + 0x10_0000, u64::from(CMA_FLWINDOWATTR)), 0);
    }

    /// Round seven W3: a WE program's records, field infos and the
    /// structures it passes are read at its width (8-byte pointers in
    /// place), and the notifications it gets are laid out so.
    #[test]
    fn a_we_programs_container_structures_are_at_its_width() {
        use crate::loader::pm_owner::OwnerSetup;
        let f = fixture(0);
        f.loader.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let wr64 = |a: u32, v: u64| f.loader.guest_write::<u64>(a, v).unwrap();
        let rd64 = |a: u32| f.loader.guest_read::<u64>(a).unwrap();
        // CM_ALLOCRECORD: sizeof(RECORDCORE) 80, chained by 8-byte links.
        let first = f.send(CM_ALLOCRECORD, 8, 3);
        assert_eq!(f.rd(first), 80, "cb");
        let second = rd64(first + 16) as u32;
        assert_eq!(second - first, 88, "the core and the application's 8 bytes");
        let third = rd64(second + 16) as u32;
        assert_eq!(rd64(third + 16), 0);
        // Texts at pszText (offset 56).
        for (i, (r, t)) in [(first, "alpha"), (second, "beta"), (third, "gamma")].into_iter().enumerate() {
            let at = BUF + 0x800 + 0x40 * i as u32;
            f.loader.guest_write_bytes(at, format!("{t}\0").as_bytes()).unwrap();
            wr64(r + 56, u64::from(at));
        }
        // A RECORDINSERT of 32 bytes.
        f.wr(BUF, 32);
        wr64(BUF + 4, u64::from(CMA_END));
        wr64(BUF + 12, 0);
        for (o, v) in [(20, 1), (24, CMA_TOP), (28, 3)] { f.wr(BUF + o, v); }
        assert_eq!(f.send(CM_INSERTRECORD, first, BUF), 3);
        assert_eq!(f.send(CM_QUERYRECORD, 0, (CMA_ITEMORDER << 16) | CMA_FIRST), first);
        // CNRINFO of 108 bytes: flWindowAttr at 36.
        for i in 0..27 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 36, CV_TEXT);
        assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, CMA_FLWINDOWATTR), 1);
        assert_eq!(f.send(CM_QUERYCNRINFO, BUF + 0x400, 200), 108);
        assert_eq!((f.rd(BUF + 0x400), f.rd(BUF + 0x400 + 36), f.rd(BUF + 0x400 + 52)), (108, CV_TEXT, 3), "cb, flWindowAttr, cRecords");
        // A SEARCHSTRING of 24 bytes finds the text through the 8-byte pszText.
        f.loader.guest_write_bytes(BUF + 0x700, b"gam\0").unwrap();
        f.wr(BUF + 0x780, 24);
        wr64(BUF + 0x784, u64::from(BUF + 0x700));
        for (o, v) in [(12, 1), (16, 0), (20, CV_TEXT)] { f.wr(BUF + 0x780 + o, v); }
        assert_eq!(f.send(CM_SEARCHSTRING, BUF + 0x780, CMA_FIRST), third);
        // FIELDINFOs of 44 bytes, inserted with a FIELDINFOINSERT of 20.
        let fi = f.send(CM_ALLOCDETAILFIELDINFO, 2, 0);
        assert_eq!(f.rd(fi), 44);
        let fi2 = rd64(fi + 32) as u32;
        assert_eq!(fi2 - fi, 44);
        f.wr(BUF + 0x200, 20);
        wr64(BUF + 0x204, u64::from(CMA_END));
        f.wr(BUF + 0x20C, 1);
        f.wr(BUF + 0x210, 2);
        assert_eq!(f.send(CM_INSERTDETAILFIELDINFO, fi, BUF + 0x200), 2);
        // A record array of 8-byte pointers (CM_FREERECORD refuses inserted ones).
        wr64(BUF + 0x300, u64::from(second));
        assert_eq!(f.send(CM_FREERECORD, BUF + 0x300, 1), 0, "inserted: refused, so the array was read");
        // A TREEMOVE of 28 bytes (code review: it was read at 32 bits):
        // the third record goes under the first.
        wr64(BUF + 0x340, u64::from(third));
        wr64(BUF + 0x348, u64::from(first));
        wr64(BUF + 0x350, u64::from(CMA_FIRST));
        f.wr(BUF + 0x358, 0);
        assert_eq!(f.send(CM_MOVETREE, BUF + 0x340, 0), 1);
        assert_eq!(f.send(CM_QUERYRECORD, first, (CMA_ITEMORDER << 16) | u32::from(CMA_FIRSTCHILD)), third);
        // CN_EMPHASIS: NOTIFYRECORDEMPHASIS' pRecord 8 bytes at 4.
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let client = wm.get_window(f.cnr).unwrap().owner;
            wm.get_window_mut(client).unwrap().pfn_wp = 0x7000;
        }
        assert_eq!(f.send(CM_SETRECORDEMPHASIS, second, (1 << 16) | CRA_SELECTED), 1);
        let call = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .find(|c| matches!(c.kind, OwnerCallKind::ContainerNotify { code, .. } if u32::from(code) == CN_EMPHASIS)).cloned().unwrap();
        let OwnerSetup::Call { block, .. } = f.loader.owner_call_setup(&call) else { panic!("a call") };
        assert_eq!(block, vec![f.cnr, second, 0, CRA_SELECTED]);
        // CNREDITDATA of 40 bytes.
        let edit = OwnerCall { control: f.cnr, kind: OwnerCallKind::ContainerEdit {
            code: CN_BEGINEDIT as u16, block: [CNREDITDATA_SIZE, f.cnr, first, 0, first + 56, 0, 7] } };
        let OwnerSetup::Call { block, .. } = f.loader.owner_call_setup(&edit) else { panic!("a call") };
        assert_eq!(block, vec![40, f.cnr, first, 0, 0, 0, first + 56, 0, 0, 7]);
    }

    #[test]
    fn sort_and_filter_calls_give_pstorage_back_raised() {
        let c = sort_chain(0, (1, 2), (0x5000, 0x0700_0000), (10, 11), 1, false);
        let Some(CallStep::Guest { args, raised, .. }) = c.steps.front() else { panic!("a call") };
        assert_eq!((args[2], *raised), (0x0700_0000, STORAGE_ARG_SORT), "pStorage is the third argument");
        let CallStep::Guest { raised, .. } = CallStep::hook_raised(0x5000, vec![10, 0x0700_0000], STORAGE_ARG_FILTER, false)
            else { panic!("a call") };
        assert_eq!(raised, 0b10, "the filter's second");
    }

    #[test]
    fn icon_sizes_pictures_and_their_handles() {
        let info = |attr: u32| CnrInfo { window_attr: attr, ..CnrInfo::default() };
        assert_eq!(icon_size(&info(CV_ICON), false), (32, 32));
        assert_eq!(icon_size(&info(CV_ICON | CV_MINI), false), (16, 16));
        assert_eq!(icon_size(&info(CV_ICON | CV_MINI), true), (32, 32), "CV_MINI is ignored for MINIRECORDCOREs");
        assert_eq!(icon_size(&info(CV_TREE), false), (16, 16));
        let mut sized = info(CV_NAME);
        sized.bitmap_size = (24, 9999);
        assert_eq!(icon_size(&sized, false), (24, 256));
        assert!(shows_icons(CV_ICON) && shows_icons(CV_NAME) && shows_icons(CV_TREE) && shows_icons(CV_TREE | CV_ICON));
        assert!(!shows_icons(CV_TEXT) && !shows_icons(CV_DETAIL) && !shows_icons(CV_TREE | CV_TEXT));
        assert_eq!(picture_fields(CV_ICON, false), (&[RC_HPTRICON][..], false));
        assert_eq!(picture_fields(CV_ICON | CV_MINI, false), (&[RC_HPTRMINIICON, RC_HPTRICON][..], false));
        assert_eq!(picture_fields(CV_ICON | CA_DRAWBITMAP, false), (&[RC_HBMBITMAP][..], true));
        assert!(!picture_fields(CV_ICON | CA_DRAWBITMAP | CA_DRAWICON, false).1, "CA_DRAWICON wins");
        assert_eq!(picture_fields(CV_NAME | CA_DRAWBITMAP | CV_MINI, false).0, &[RC_HBMMINIBITMAP, RC_HBMBITMAP][..]);
        assert_eq!(picture_fields(CV_ICON | CA_DRAWBITMAP, true), (&[RC_HPTRICON][..], false));
    }

    #[test]
    fn ordered_drops_go_between_rows_and_mixed_ones_onto_their_middle() {
        // Rows 3, 4, 5 shown top first, 10 pels each, from y 30 down to 0.
        let rows = [(3, 20, 10), (4, 10, 10), (5, 0, 10)];
        assert_eq!(ordered_spot(&rows, 35, false), Err(Some(2)), "above: after the row before the first shown");
        assert_eq!(ordered_spot(&rows, 27, false), Err(Some(2)), "upper half: before row 3");
        assert_eq!(ordered_spot(&rows, 22, false), Err(Some(3)), "lower half: after row 3");
        assert_eq!(ordered_spot(&rows, 15, true), Ok(4), "mixed: the middle is the row itself");
        assert_eq!(ordered_spot(&rows, 11, true), Err(Some(4)));
        assert_eq!(ordered_spot(&rows, -5, false), Err(Some(5)), "below: after the last");
        assert_eq!(ordered_spot(&[(0, 0, 10)], 8, false), Err(None), "before the first record: CMA_FIRST");
        assert_eq!(ordered_spot(&[], 8, true), Err(None));
    }

    #[test]
    fn icon_items_and_arrangement_are_placed_from_the_upper_left() {
        // The icon at ptlIcon less the origin, the text centred under it.
        let (icon, text) = icon_item((40, 100), (0, 20), (1, 1), (32, 32), 50, (2, LINE_H));
        assert_eq!(icon, (41, 81, 32, 32));
        assert_eq!(text, (41 + 16 - 29, 81 - (2 * LINE_H + 2), 58, 2 * LINE_H + 2));
        assert_eq!(union((0, 0, 10, 10), (5, -5, 10, 10)), (0, -5, 15, 15));
        // Rows from the top left, a new row when the next one is too wide.
        let places = arrange_icons(&[(10, 1), (100, 1), (10, 1)], (32, 32), 200, 150, 0, LINE_H);
        assert_eq!(places[0], (ARRANGE_GAP, 150 - ARRANGE_GAP - 32));
        let w1 = 100 + 2 * CELL_PAD;
        assert_eq!(places[1], (ARRANGE_GAP + 32 + ARRANGE_GAP + (w1 - 32) / 2, 150 - ARRANGE_GAP - 32));
        let row_h = 32 + icon_text_h(1, LINE_H);
        assert_eq!(places[2], (ARRANGE_GAP, 150 - ARRANGE_GAP - row_h - ARRANGE_GAP - 32), "wrapped");
        // The workspace spans the items and the work area.
        assert_eq!(icon_extent(Some((-50, 80)), 100), (-50, 100));
        assert_eq!(icon_extent(Some((20, 300)), 100), (0, 300));
        assert_eq!(icon_extent(None, 100), (0, 100));
    }

    #[test]
    fn the_icon_view_hits_queries_and_draws_icons() {
        let f = fixture(0);
        let r = f.named(&["alpha", "beta", "gamma"], FOLDER);
        f.place(r[0], 10, 100);
        f.place(r[1], 100, 100);
        f.place(r[2], 105, 105);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.view(), View::Icon);
        assert_eq!(snap.icons[0].0, (10, 100));
        // The icon of alpha at window (11, 101); its text under it.
        assert_eq!(f.loader.container_record_at(f.cnr, (20, 110)), r[0]);
        assert_eq!(f.loader.container_record_at(f.cnr, (26, 101 - 8)), r[0], "on the text");
        assert_eq!(f.loader.container_record_at(f.cnr, (200, 110)), 0, "white space");
        // gamma lies over beta and was drawn last: it is hit.
        assert_eq!(f.loader.container_record_at(f.cnr, (110, 110)), r[2]);
        // CM_QUERYRECORDRECT: icon, text, both.
        let rect = |extent: u32| {
            f.wr(BUF + 0x400, 16);
            f.wr(BUF + 0x404, r[0]);
            f.wr(BUF + 0x408, 0);
            f.wr(BUF + 0x40C, extent);
            assert_eq!(f.send(CM_QUERYRECORDRECT, BUF + 0x420, BUF + 0x400), 1);
            (0..4).map(|k| f.rd(BUF + 0x420 + 4 * k) as i32).collect::<Vec<_>>()
        };
        assert_eq!(rect(CMA_ICON), vec![11, 101, 43, 133]);
        let text = rect(CMA_TEXT);
        assert_eq!((text[1], text[3]), (101 - icon_text_h(1, LINE_H), 101));
        assert_eq!(rect(CMA_ICON | CMA_TEXT)[3], 133);
        // CM_QUERYRECORDFROMRECT: partly inside, item order and z-order.
        let from = |after: u32, (l, b, rt, t): (i32, i32, i32, i32), search: u32| {
            for (k, v) in [16u32, l as u32, b as u32, rt as u32, t as u32, search].iter().enumerate() {
                f.wr(BUF + 0x440 + 4 * k as u32, *v);
            }
            f.send(CM_QUERYRECORDFROMRECT, after, BUF + 0x440)
        };
        let area = (90, 90, 200, 200);
        assert_eq!(from(CMA_FIRST, area, CMA_PARTIAL | CMA_ITEMORDER), r[1]);
        assert_eq!(from(r[1], area, CMA_PARTIAL | CMA_ITEMORDER), r[2]);
        assert_eq!(from(r[2], area, CMA_PARTIAL | CMA_ITEMORDER), 0);
        assert_eq!(from(CMA_FIRST, area, CMA_PARTIAL | CMA_ZORDER), r[2], "topmost first");
        assert_eq!(from(CMA_FIRST, (0, 0, 60, 140), CMA_COMPLETE | CMA_ITEMORDER), r[0]);
        assert_eq!(from(CMA_FIRST, (0, 0, 30, 140), CMA_COMPLETE | CMA_ITEMORDER), 0, "alpha sticks out");
        assert_eq!(from(0x1234, area, CMA_PARTIAL), u32::MAX, "an unknown record");
        // Each record's folder icon is drawn at 32 × 32.
        let blits = f.blits();
        assert_eq!(blits.len(), 3, "{blits:?}");
        assert!(blits.iter().all(|&(_, _, w, h)| (w, h) == (32, 32)));
    }

    /// `ptlIcon` is the program's to write, any number at any time.
    #[test]
    fn a_record_anywhere_neither_ends_the_program_nor_the_view() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        let at = [i32::MIN, i32::MIN + 1, -1, 0, i32::MAX - 1, i32::MAX];
        for x in at {
            for y in at {
                f.place(r[0], x, y);
                f.place(r[1], y, x);
                for (a, b) in [(CMA_FIRST, 0u32), (CMA_LAST, 0)] { f.send(CM_QUERYRECORD, 0, a | b << 16); }
                for (k, v) in [(20, 0), (24, r[0]), (28, u32::MAX), (32, 0)] { f.wr(BUF + 0x3C0 + k - 20, v); }
                f.wr(BUF + 0x3C0, 16);
                f.wr(BUF + 0x3C4, r[0]);
                f.wr(BUF + 0x3C8, 0);
                f.wr(BUF + 0x3CC, CMA_ICON | CMA_TEXT);
                f.send(CM_QUERYRECORDRECT, BUF + 0x3E0, BUF + 0x3C0);
                f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_CURSORED << 16);
                f.send(CM_SCROLLWINDOW, CMA_VERTICAL, i32::MAX as u32);
                f.send(CM_SCROLLWINDOW, CMA_HORIZONTAL, i32::MIN as u32);
                f.send(WM_BUTTON1DOWN, Fx::at(20, 20), 0);
                f.loader.repaint_control(f.cnr);
            }
        }
        // The origin is the program's too.
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        for (i, x) in at.into_iter().enumerate() {
            for y in at {
                f.place(r[0], y, x);
                f.wr(BUF + 0x600 + 24, x as u32);
                f.wr(BUF + 0x600 + 28, y as u32);
                assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, CMA_PTLORIGIN), 1);
                f.loader.repaint_control(f.cnr);
                f.send(CM_SCROLLWINDOW, CMA_VERTICAL, if i % 2 == 0 { i32::MAX } else { i32::MIN } as u32);
                f.send(CM_SCROLLWINDOW, CMA_HORIZONTAL, if i % 2 == 0 { i32::MIN } else { i32::MAX } as u32);
                f.send(CM_SETCNRINFO, BUF + 0x600, CMA_PTLORIGIN);
                for whole in [CMA_PARTIAL, CMA_COMPLETE] {
                    // QUERYRECFROMRECT: cb, rclSearch, fsSearch.
                    for (k, v) in [(0, 24), (4, i32::MIN as u32), (8, i32::MIN as u32), (12, i32::MAX as u32), (16, i32::MAX as u32), (20, whole)] {
                        f.wr(BUF + 0x3C0 + k, v);
                    }
                    f.send(CM_QUERYRECORDFROMRECT, CMA_FIRST, BUF + 0x3C0);
                }
                f.send(WM_BUTTON1DOWN, Fx::at(20, 20), 0);
            }
        }
        f.notes();
    }

    /// The owner removes a record while it is told of an earlier thing: it
    /// is not told of that record any more. Home and End select before they
    /// ask for more records, which may free those there are.
    #[test]
    fn a_record_that_left_is_not_told_of() {
        use super::super::pm_owner::OwnerSetup;
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["a", "b", "c"], 0);
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 32, 1);
        f.send(CM_SETCNRINFO, BUF + 0x600, CMA_DELTA);
        f.key(VK_END, 0);
        let calls: Vec<OwnerCall> = std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into();
        let codes: Vec<u32> = calls.iter().filter_map(|c| match c.kind {
            OwnerCallKind::ContainerNotify { code, .. } => Some(u32::from(code)), _ => None,
        }).collect();
        assert_eq!((codes.contains(&CN_EMPHASIS), codes.last()), (true, Some(&CN_QUERYDELTA)));
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let owner = wm.notify_target(f.cnr);
            wm.get_window_mut(owner).unwrap().pfn_wp = 0x6000;
        }
        let value = |code: u32, mp2| OwnerCallKind::ContainerValue { code: code as u16, mp2 };
        let told = |kind| !matches!(f.loader.owner_call_setup(&OwnerCall { control: f.cnr, kind }), OwnerSetup::Skip);
        let kinds = [
            OwnerCallKind::ContainerNotify { code: CN_EMPHASIS as u16, block: [f.cnr, r[1], CRA_SELECTED] },
            OwnerCallKind::ContainerNotify { code: CN_ENTER as u16, block: [f.cnr, 0, r[1]] },
            OwnerCallKind::InitDrag { code: CN_INITDRAG, block: [f.cnr, r[1], 0, 0, 0, 0] },
            value(CN_CONTEXTMENU, r[1]), value(CN_HELP, r[1]), value(CN_EXPANDTREE, r[1]), value(CN_COLLAPSETREE, r[1]),
        ];
        assert!(kinds.into_iter().all(told));
        f.send(CM_REMOVERECORD, f.array(&[r[1]]), 1 | u32::from(CMA_FREE) << 16);
        for k in kinds { assert!(!told(k), "{k:?}"); }
        assert!(told(OwnerCallKind::ContainerNotify { code: CN_ENTER as u16, block: [f.cnr, 0, 0] }), "no record: the container");
        assert!(told(value(CN_GRIDRESIZED, 3 | 2 << 16)), "no record at all");
        let OwnerSetup::Call { block, .. } = f.loader.owner_call_setup(&OwnerCall {
            control: f.cnr, kind: OwnerCallKind::DropHelp { code: CN_DROPHELP, block: [BUF, r[1]] },
        }) else { panic!("told, for its DRAGINFO") };
        assert_eq!(block, [BUF, 0]);
    }

    /// A program that has no memory for the squares gets nothing at all.
    #[test]
    fn a_grid_question_answers_all_or_nothing() {
        let f = fixture(0);
        f.named(&["a"], 0);
        let gi = BUF + 0x380;
        for (o, v) in [(0, 20), (4, 0x7777_7777), (8, 0x7777_7777), (12, 4), (16, 0xFFFF_FFF0)] { f.wr(gi + o, v); }
        assert_eq!(f.loader.message_failure(|| f.send(CM_QUERYGRIDINFO, gi, 0)), (0, PMERR_INVALID_PARAMETERS));
        assert_eq!([4, 8, 12].map(|o| f.rd(gi + o)), [0x7777_7777, 0x7777_7777, 4]);
    }

    /// `CM_QUERYRECORDEMPHASIS` walks all selected records of the largest
    /// container in one pass.
    #[test]
    fn walking_the_selection_is_linear() {
        let mut s = CnrState::new(0);
        s.heap.add_arena(0x10_0000, MAX_CNR_ITEMS as u32 * 64);
        let r = s.heap.carve(ItemKind::Record, 64, MAX_CNR_ITEMS as u32).unwrap();
        s.insert(&r, CMA_END, 0).unwrap();
        s.views = Arc::new(r.iter().step_by(2).map(|&r| (r, RecView { attr: CRA_SELECTED, at: (0, 0) })).collect());
        let start = std::time::Instant::now();
        let (mut at, mut seen) = (CMA_FIRST, 0);
        loop {
            at = s.next_with(at, CRA_SELECTED).unwrap();
            if at == 0 { break; }
            seen += 1;
        }
        assert_eq!(seen, r.len().div_ceil(2));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        assert_eq!((s.next_with(1, CRA_SELECTED), s.next_with(CMA_FIRST, 0)), (Err(()), Ok(0)));
    }

    /// One cursor, and one selected record where one is: also when records
    /// bring theirs, from the program or from another container.
    #[test]
    fn records_taken_in_bring_no_second_cursor() {
        let f = fixture(0);
        let second = f.second();
        let on = CRA_SELECTED | CRA_CURSORED;
        let with = |cnr: u32, bit: u32| f.loader.with_cnr(cnr, |s, _| {
            s.records.iter().map(|&(r, _)| r).filter(|&r| s.attr(r) & bit != 0).collect::<Vec<_>>()
        }).unwrap();
        let r = f.alloc(3, 0);
        for &x in &r { f.wr(x + RC_ATTR, on); }
        f.insert(r[0], 3, CMA_END, 0);
        assert_eq!((with(f.cnr, CRA_CURSORED), with(f.cnr, CRA_SELECTED)), (vec![r[0]], vec![r[0]]), "the first that brings it");
        assert_eq!(f.rd(r[1] + RC_ATTR) & on, 0);
        f.wr(r[2] + RC_ATTR, on);
        f.changed(r[2]);
        assert_eq!((with(f.cnr, CRA_CURSORED), with(f.cnr, CRA_SELECTED)), (vec![r[0]], vec![r[0]]), "it stays");
        // Shared: the other container's emphasis and filter are its own.
        f.wr(r[1] + RC_ATTR, CRA_FILTERED);
        f.changed(r[1]);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (16, 0), (RI_COUNT, 3)] { f.wr(BUF + o, v); }
        let ApiResult::Normal(n) = f.loader.dispatch_builtin_control(second, CM_INSERTRECORD, r[0], BUF) else { panic!() };
        assert_eq!((n, with(second, on), with(second, CRA_FILTERED)), (3, vec![], vec![]));
        assert_eq!((with(f.cnr, on), with(f.cnr, CRA_FILTERED)), (vec![r[0]], vec![r[1]]), "still its own");
    }

    #[test]
    fn cm_arrange_and_autoposition_write_ptlicon() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGESTANDARD, 0), 1);
        let (x0, y0) = f.ptl(r[0]);
        assert_eq!(x0, ARRANGE_GAP);
        assert_eq!(y0, 198 - ARRANGE_GAP - ICON_SIZE, "the top row");
        assert!(f.ptl(r[1]).0 > x0 && f.ptl(r[1]).1 == y0);
        assert_eq!(f.send(CM_ARRANGE, 7, 0), 0, "an unknown arrangement");
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGESTANDARD, 0x80), 0, "an unknown flag");
        // CCS_AUTOPOSITION arranges as records come.
        let g = fixture(CCS_AUTOPOSITION);
        let r = g.named(&["a", "b"], 0);
        assert_eq!(g.ptl(r[0]).0, ARRANGE_GAP);
        assert!(g.ptl(r[1]).0 > ARRANGE_GAP);
        let more = g.named(&["c"], 0);
        assert!(g.ptl(more[0]).0 > g.ptl(r[1]).0);
        g.send(CM_REMOVERECORD, g.array(&[r[0]]), 1);
        assert_eq!(g.ptl(r[1]).0, ARRANGE_GAP, "the rest moves up");
    }

    #[test]
    fn the_icon_view_scrolls_by_pels() {
        let f = fixture(0);
        let r = f.named(&["low", "high"], 0);
        f.place(r[0], 10, -300);
        f.place(r[1], 10, 150);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert!(snap.bar());
        // Workspace from -300 - text to 198 (the work area's top); none above.
        let (pos, max) = snap.icon_scroll();
        assert_eq!(pos, 0);
        assert_eq!(max, 300 + icon_text_h(1, LINE_H));
        f.send(WM_VSCROLL, CID_VSCROLL, SB_LINEDOWN << 16);
        let scrolls: Vec<[u32; 3]> = std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls)
            .into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_SCROLL => Some(block),
                _ => None,
            }).collect();
        assert_eq!(scrolls, vec![[f.cnr, LINE_H as u32, CMA_VERTICAL]]);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!((snap.origin().1, snap.icon_scroll().0), (-LINE_H, LINE_H));
        f.send(WM_VSCROLL, CID_VSCROLL, SB_PAGEDOWN << 16);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_PAGEDOWN << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().icon_scroll().0, max, "clamped");
        // Selecting the high record scrolls it back into view.
        f.send(CM_SETRECORDEMPHASIS, r[1], 1 | (CRA_CURSORED << 16));
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert!(snap.icon_scroll().0 < max);
        f.loader.cnr_sync_scrollbar(f.cnr, &snap);
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let sb = wm.find_child_by_id(f.cnr, CID_VSCROLL).unwrap();
        let w = wm.get_window(sb).unwrap();
        assert!(w.visible);
        assert_eq!(w.scrollbar.last, max as i16);
    }

    /// A container whose PP_FONTNAMESIZE is larger than the system font
    /// has rows (and title band) as high as its line; the system font's
    /// keep their height.
    #[test]
    fn rows_follow_the_containers_font() {
        let f = fixture(0);
        f.named(&["one", "two"], 0);
        f.set_view(CV_TEXT);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().frame().row_h, LINE_H + 2 * ROW_PAD);
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(f.cnr).unwrap()
            .pres_params.set(super::super::pm_presparam::PP_FONTNAMESIZE, b"20.Helv\0");
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.line_h, 32, "20 points");
        assert_eq!(snap.frame().row_h, 32 + 2 * ROW_PAD);
        assert_eq!(text_line_h(crate::gui::font::FontSpec { px: 10, ..crate::gui::font::FontSpec::system() }), LINE_H);
        // The icon view: each label line as high as the font's line.
        f.set_view(CV_ICON);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        let font = super::super::Painter::new(&f.loader, 0, f.cnr).font();
        let items = f.loader.icon_items(&snap, font);
        assert!(!items.is_empty());
        for (_, _, text) in items {
            assert_eq!(text.3, 32 + 2 * ROW_PAD, "one line of the 20-point font");
        }
        assert_eq!(icon_text_h(2, 32), 2 * 32 + 2 * ROW_PAD);
        assert_eq!(default_grid((32, 32), 32).1, 32 + icon_text_h(2, 32) + ARRANGE_GAP);
        let places = arrange_icons(&[(10, 1), (10, 1)], (32, 32), 60, 400, 0, 32);
        assert_eq!(places[0].1 - places[1].1, 32 + icon_text_h(1, 32) + ARRANGE_GAP, "rows as tall as the labels");
    }

    #[test]
    fn name_tree_and_detail_views_draw_pictures() {
        let f = fixture(0);
        f.named(&["one", "two"], FOLDER);
        f.set_view(CV_NAME);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.frame().row_h, ICON_SIZE + 2 * ROW_PAD, "rows as high as the icons");
        assert_eq!(snap.text_inset(0), CELL_PAD + ICON_SIZE);
        assert_eq!(f.blits().len(), 2);
        f.set_view(CV_NAME | CV_MINI);
        assert!(f.blits().iter().all(|&(_, _, w, h)| (w, h) == (16, 16)));
        f.set_view(CV_TEXT);
        assert!(f.blits().is_empty(), "the text view has no pictures");
        f.set_view(CV_TREE);
        assert!(f.blits().iter().all(|&(_, _, w, _)| w == MINI_ICON_SIZE as u32));
        f.set_view(CV_TREE | CV_TEXT);
        assert!(f.blits().is_empty());
        // A CFA_BITMAPORICON column draws the handle in the record.
        let g = fixture(0);
        let r = g.alloc(1, 4);
        g.wr(r[0] + RECORDCORE_SIZE, FOLDER);
        g.insert(r[0], 1, CMA_END, 0);
        let fi = g.send(CM_ALLOCDETAILFIELDINFO, 1, 0);
        g.wr(fi + FI_FLDATA, CFA_BITMAPORICON);
        g.wr(fi + FI_OFFSTRUCT, RECORDCORE_SIZE);
        for (o, v) in [(0, 16), (4, CMA_END), (8, 1), (12, 1)] { g.wr(BUF + 0x500 + o, v); }
        g.send(CM_INSERTDETAILFIELDINFO, fi, BUF + 0x500);
        g.set_view(CV_DETAIL);
        let b = g.blits();
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].2, b[0].3), (LINE_H as u32, LINE_H as u32));
    }

    #[test]
    fn an_edit_is_kept_when_the_focus_leaves_without_a_click() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["old"], 0);
        assert_eq!(f.send(WM_BUTTON1DOWN, Fx::at(20, 1 + 198 - 9), KC_ALT << 16), 1);
        let mle = f.loader.shared.window_mgr.lock_or_recover().find_child_by_id(f.cnr, CID_MLE).expect("the MLE");
        f.notes();
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(mle).unwrap().text = "new".into();
        let kill = (MLN_KILLFOCUS << 16) | CID_MLE;
        assert_eq!(f.send(WM_CONTROL, kill, mle), 0, "still focused: a stale notice changes nothing");
        assert!(f.notes().is_empty());
        // The focus goes to another window (Tab, WinSetFocus): the edit is
        // kept, and the focus stays where it went.
        f.loader.shared.window_mgr.lock_or_recover().start_focus(0);
        assert_eq!(f.send(WM_CONTROL, kill, mle), 1);
        assert_eq!(f.notes(), vec![(CN_REALLOCPSZ, [CNREDITDATA_SIZE, f.cnr, r[0], 0, r[0] + RC_PSZTEXT, 4, ID])]);
        assert!(!f.loader.shared.window_mgr.lock_or_recover().get_window(mle).unwrap().visible);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().focus_hwnd(), 0);
        assert_eq!(f.send(WM_CONTROL, kill, mle), 0, "nothing open any more");
    }

    #[test]
    fn direct_editing_asks_the_owner_and_copies_the_text() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["old", "other"], 0);
        // Alt + button 1 on the first record's text opens the editor.
        let top_row = 1 + 198 - 9;
        assert_eq!(f.send(WM_BUTTON1DOWN, Fx::at(20, top_row), KC_ALT << 16), 1);
        let mle = f.loader.shared.window_mgr.lock_or_recover().find_child_by_id(f.cnr, CID_MLE).expect("the MLE");
        {
            let wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(mle).unwrap();
            assert!(w.visible);
            assert_eq!((w.text.as_str(), w.edit_anchor, w.edit_caret), ("old", 0, 3), "all of it selected");
            assert_eq!(wm.focus_hwnd(), mle);
            assert!(w.cx >= EDIT_MIN_W);
        }
        let begin = f.notes();
        let id = ID;
        assert_eq!(begin, vec![(CN_BEGINEDIT, [CNREDITDATA_SIZE, f.cnr, r[0], 0, r[0] + RC_PSZTEXT, 0, id])]);
        // The user types; CM_CLOSEEDIT keeps it: CN_REALLOCPSZ with the
        // bytes the new text needs.
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(mle).unwrap().text = "re\nmed".into();
        assert_eq!(f.send(CM_CLOSEEDIT, 0, 0), 1);
        let notes = f.notes();
        assert_eq!(notes, vec![(CN_REALLOCPSZ, [CNREDITDATA_SIZE, f.cnr, r[0], 0, r[0] + RC_PSZTEXT, 8, id])]);
        assert!(!f.loader.shared.window_mgr.lock_or_recover().get_window(mle).unwrap().visible);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().focus_hwnd(), f.cnr);
        // The owner points pszIcon at a buffer of 8 bytes and says TRUE.
        f.wr(r[0] + RC_PSZTEXT, BUF + 0xA00);
        f.loader.container_realloc_done(f.cnr, 1, notes[0].1);
        assert_eq!(f.loader.guest_read_bytes(BUF + 0xA00, 8).unwrap(), b"re\r\nmed\0", "a line break is CR LF in a record");
        assert_eq!(f.notes(), vec![(CN_ENDEDIT, [CNREDITDATA_SIZE, f.cnr, r[0], 0, r[0] + RC_PSZTEXT, 8, id])]);
        assert_eq!(f.send(CM_CLOSEEDIT, 0, 0), 0, "nothing open");
        // A record removed and freed before the owner's TRUE: nothing is
        // written where it was, nor with a FIELDINFO that is no column.
        let mut lost = notes[0].1;
        for (k, at) in [(2, BUF + 0xB00), (3, BUF + 0xB00)] {
            let was = std::mem::replace(&mut lost[k], at);
            f.loader.guest_write_bytes(BUF + 0xA00, b"kept...\0").unwrap();
            f.loader.container_realloc_done(f.cnr, 1, lost);
            assert_eq!(f.loader.guest_read_bytes(BUF + 0xA00, 8).unwrap(), b"kept...\0");
            lost[k] = was;
        }
        f.notes();
        // FALSE from the owner: the text stays.
        f.send(CM_OPENEDIT, { f.wr(BUF + 0x480, 28); f.wr(BUF + 0x488, r[1]); f.wr(BUF + 0x48C, 0); BUF + 0x480 }, 0);
        f.notes();
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(mle).unwrap().text = "zzz".into();
        f.send(CM_CLOSEEDIT, 0, 0);
        let n = f.notes();
        f.loader.container_realloc_done(f.cnr, 0, n[0].1);
        assert_eq!(f.loader.cnr_text(f.cnr, f.rd(r[1] + RC_PSZTEXT)), "other");
        assert_eq!(f.notes()[0].1[5], 0, "CN_ENDEDIT without new text");
        // Esc in the MLE discards: CN_ENDEDIT at once.
        f.send(WM_BUTTON1DOWN, Fx::at(20, top_row), KC_ALT << 16);
        f.notes();
        let esc = f.loader.dispatch_builtin_control(mle, WM_CHAR, KC_VIRTUALKEY, VK_ESC << WM_CHAR_VKEY_SHIFT);
        assert!(matches!(esc, ApiResult::Normal(1)));
        assert_eq!(f.notes().iter().map(|n| n.0).collect::<Vec<_>>(), vec![CN_ENDEDIT]);
    }

    /// A record taken out, and freed, while its edit's notifications wait:
    /// no edit begins, the text goes nowhere, and the end names no record.
    #[test]
    fn an_edit_note_names_no_record_that_is_gone() {
        use crate::loader::pm_owner::OwnerSetup;
        let f = fixture(0);
        let r = f.named(&["old", "other"], 0);
        {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let owner = wm.notify_target(f.cnr);
            wm.get_window_mut(owner).unwrap().pfn_wp = 0x6000;
        }
        let block = [CNREDITDATA_SIZE, f.cnr, r[0], 0, r[0] + RC_PSZTEXT, 8, ID];
        let sent = |code: u32| {
            let kind = OwnerCallKind::ContainerEdit { code: code as u16, block };
            match f.loader.owner_call_setup(&OwnerCall { control: f.cnr, kind }) { OwnerSetup::Call { block, .. } => Some(block), OwnerSetup::Skip => None }
        };
        for code in [CN_BEGINEDIT, CN_REALLOCPSZ, CN_ENDEDIT] { assert_eq!(sent(code).as_deref(), Some(&block[..]), "{code}"); }
        f.send(CM_REMOVERECORD, f.array(&[r[0]]), 1 | (u32::from(CMA_FREE) << 16));
        f.notes();
        f.loader.with_cnr(f.cnr, |c, _| c.edit_text = Some(b"new".to_vec()));
        assert_eq!((sent(CN_BEGINEDIT), sent(CN_REALLOCPSZ)), (None, None));
        let nothing = [CNREDITDATA_SIZE, f.cnr, 0, 0, 0, 0, ID];
        assert_eq!(f.notes(), vec![(CN_ENDEDIT, nothing)], "in place of CN_REALLOCPSZ");
        assert_eq!(f.loader.with_cnr(f.cnr, |c, _| c.edit_text.clone()), Some(None));
        assert_eq!(sent(CN_ENDEDIT).as_deref(), Some(&nothing[..]));
    }

    /// Code review 2026-12-04: removing (and freeing) the record being
    /// edited ends the edit at once, discarded, so the text is never
    /// written through the freed record afterwards.
    #[test]
    fn removing_the_edited_record_ends_the_edit() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["old", "other"], 0);
        assert_eq!(f.send(WM_BUTTON1DOWN, Fx::at(20, 1 + 198 - 9), KC_ALT << 16), 1);
        f.notes();
        assert_eq!(f.send(CM_REMOVERECORD, f.array(&[r[0]]), 1 | (u32::from(CMA_FREE) << 16)), 1, "one left");
        assert_eq!(f.notes().iter().map(|n| n.0).collect::<Vec<_>>(), vec![CN_ENDEDIT], "discarded, not CN_REALLOCPSZ");
        assert_eq!(f.send(CM_CLOSEEDIT, 0, 0), 0, "nothing open");
    }

    #[test]
    fn read_only_text_is_not_edited() {
        let open = |f: &Fx, rec: u32, fi: u32| {
            f.wr(BUF + 0x480, 28);
            f.wr(BUF + 0x488, rec);
            f.wr(BUF + 0x48C, fi);
            f.send(CM_OPENEDIT, BUF + 0x480, 0)
        };
        let f = fixture(CCS_READONLY);
        let r = f.named(&["x"], 0);
        assert_eq!(open(&f, r[0], 0), 0, "CCS_READONLY");
        let g = fixture(0);
        let r = g.named(&["x", "y"], 0);
        g.wr(r[0] + RC_ATTR, CRA_RECORDREADONLY);
        g.changed(r[0]);
        assert_eq!(open(&g, r[0], 0), 0, "CRA_RECORDREADONLY");
        assert_eq!(open(&g, 0x4444, 0), 0, "not a record");
        assert_eq!(open(&g, r[1], 0), 1);
        g.send(CM_CLOSEEDIT, 0, 0);
        // Details view: only writable CFA_STRING columns inside the record.
        let fis: Vec<u32> = {
            let first = g.send(CM_ALLOCDETAILFIELDINFO, 3, 0);
            let mut v = vec![first];
            while v.len() < 3 { v.push(g.rd(v.last().unwrap() + FI_NEXT)); }
            v
        };
        for (fi, fl, off) in [(fis[0], CFA_STRING, RC_PSZTEXT), (fis[1], CFA_STRING | CFA_FIREADONLY, RC_PSZTEXT), (fis[2], CFA_ULONG, RC_ATTR)] {
            g.wr(fi + FI_FLDATA, fl);
            g.wr(fi + FI_OFFSTRUCT, off);
        }
        for (o, v) in [(0, 16), (4, CMA_END), (8, 1), (12, 3)] { g.wr(BUF + 0x500 + o, v); }
        g.send(CM_INSERTDETAILFIELDINFO, fis[0], BUF + 0x500);
        g.set_view(CV_DETAIL);
        g.notes();
        assert_eq!(open(&g, r[1], fis[1]), 0, "CFA_FIREADONLY");
        assert_eq!(open(&g, r[1], fis[2]), 0, "not a string");
        assert_eq!(open(&g, r[1], 0), 0, "no column");
        assert_eq!(open(&g, r[1], fis[0]), 1);
        assert_eq!(g.notes()[0].1, [CNREDITDATA_SIZE, g.cnr, r[1], fis[0], r[1] + RC_PSZTEXT, 0, CID_LEFTDVWND]);
    }

    #[test]
    fn the_scroll_bar_follows_the_rows() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        // 200 high: 198 for rows of 18 = 11 rows; 15 records need the bar.
        keyed(&f, &[0; 15]);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert!(snap.bar());
        assert_eq!(snap.frame().rows.2, 298 - SCROLLBAR_W);
        assert_eq!(snap.max_top(), 4);
        f.loader.cnr_sync_scrollbar(f.cnr, &snap);
        let sb = f.loader.shared.window_mgr.lock_or_recover().find_child_by_id(f.cnr, CID_VSCROLL).unwrap();
        {
            let wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(sb).unwrap();
            assert!(w.visible);
            assert_eq!((w.x, w.cx, w.scrollbar.last, w.scrollbar.thumb_size), (300 - 1 - 16, 16, 4, Some((11, 15))));
        }
        // WM_VSCROLL scrolls, clamped, and tells the owner.
        f.send(WM_VSCROLL, CID_VSCROLL, SB_PAGEDOWN << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().top, 4);
        let scrolls: Vec<[u32; 3]> = std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls)
            .into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_SCROLL => Some(block),
                _ => None,
            }).collect();
        assert_eq!(scrolls, vec![[f.cnr, 4 * 18, CMA_VERTICAL]]);
        f.send(WM_VSCROLL, CID_VSCROLL, 2 | SB_SLIDERPOSITION << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().top, 2);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_LINEUP << 16);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_LINEUP << 16);
        f.send(WM_VSCROLL, CID_VSCROLL, SB_LINEUP << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().top, 0);
        // Few records: no bar.
        f.send(CM_REMOVERECORD, 0, 0);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert!(!snap.bar());
        f.loader.cnr_sync_scrollbar(f.cnr, &snap);
        assert!(!f.loader.shared.window_mgr.lock_or_recover().get_window(sb).unwrap().visible);
    }

    #[test]
    fn the_tree_view_expands_collapses_and_notifies() {
        let f = fixture(0);
        let r = f.alloc(4, 0);
        f.insert(r[0], 2, CMA_END, 0);
        f.insert(r[2], 2, CMA_END, r[0]);
        for i in 0..23 { f.wr(BUF + 0x200 + 4 * i, 0); }
        f.wr(BUF + 0x200 + 20, CV_TREE);
        f.send(CM_SETCNRINFO, BUF + 0x200, CMA_FLWINDOWATTR);
        let rows = |f: &Fx| f.loader.snapshot(f.cnr).unwrap().rows.iter().map(|&(x, _)| x).collect::<Vec<_>>();
        assert_eq!(rows(&f), vec![r[0], r[1]], "collapsed");
        let values = |f: &Fx| -> Vec<(u32, u32)> {
            std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerValue { code, mp2 } => Some((u32::from(code), mp2)),
                _ => None,
            }).collect()
        };
        assert_eq!(f.send(CM_EXPANDTREE, r[0], 0), 1);
        assert_eq!(rows(&f), vec![r[0], r[2], r[3], r[1]]);
        assert_eq!(values(&f), vec![(CN_EXPANDTREE, r[0])]);
        assert_eq!(f.rd(r[0] + RC_ATTR) & (CRA_EXPANDED | CRA_COLLAPSED), CRA_EXPANDED);
        // Cursor on a child; collapsing moves it to the parent.
        f.send(CM_SETRECORDEMPHASIS, r[3], 1 | CRA_CURSORED << 16);
        f.send(CM_COLLAPSETREE, r[0], 0);
        assert_eq!(rows(&f), vec![r[0], r[1]]);
        assert_ne!(f.rd(r[0] + RC_ATTR) & CRA_CURSORED, 0);
        assert_eq!(values(&f), vec![(CN_COLLAPSETREE, r[0])]);
        // Keys: + opens, Right goes to the first child, Left back, - closes.
        f.send(WM_CHAR, KC_CHAR, u32::from(b'+'));
        assert_eq!(rows(&f).len(), 4);
        f.key(VK_RIGHT, 0);
        assert_ne!(f.rd(r[2] + RC_ATTR) & CRA_CURSORED, 0);
        f.key(VK_LEFT, 0);
        assert_ne!(f.rd(r[0] + RC_ATTR) & CRA_CURSORED, 0);
        f.send(WM_CHAR, KC_CHAR, u32::from(b'-'));
        assert_eq!(rows(&f).len(), 2);
        // A click on the expander box opens it: row 0 at y 181..198, box
        // after a 0 indentation at x 1 + 4 + ... (text inset 0 + 9 + 8).
        let snap = f.loader.snapshot(f.cnr).unwrap();
        let ex = BORDER + snap.expander_x(0);
        values(&f);
        f.send(WM_BUTTON1DOWN, Fx::at(ex + 4, 190), 0);
        assert_eq!(rows(&f).len(), 4, "the expander opened it");
        assert_eq!(f.send(CM_EXPANDTREE, 0x7777, 0), 0, "not a record");
    }

    fn heap_with(n: u32) -> (CnrState, Vec<u32>) {
        let mut s = CnrState::new(0);
        s.heap.add_arena(0x10_0000, CNR_ARENA_BYTES);
        let recs = s.heap.carve(ItemKind::Record, RECORDCORE_SIZE, n).unwrap();
        (s, recs)
    }

    #[test]
    fn the_heap_carves_from_arenas_and_gives_back_empty_ones() {
        let mut h = RecordHeap::default();
        assert!(!h.fits(56, 1), "no arena yet");
        h.add_arena(0x20_0000, 4096);
        let a = h.carve(ItemKind::Record, 64, 3).unwrap();
        assert_eq!(a, vec![0x20_0000, 0x20_0040, 0x20_0080]);
        assert!(h.fits(64, 61) && !h.fits(64, 62));
        assert_eq!(h.item(a[1]).map(|i| (i.kind, i.size)), Some((ItemKind::Record, 64)));
        assert_eq!(h.item(0x20_0004), None, "only item starts are items");
        assert_eq!(h.free(a[0]), Some(None));
        assert_eq!(h.free(a[0]), None, "freed twice");
        assert_eq!(h.free(a[1]), Some(None));
        assert_eq!(h.free(a[2]), Some(Some(0x20_0000)), "the empty arena goes back");
        assert!(h.is_empty() && !h.fits(64, 1));
    }

    #[test]
    fn the_heap_is_bounded() {
        let mut h = RecordHeap::default();
        h.add_arena(0x20_0000, u32::MAX / 2);
        assert!(h.carve(ItemKind::Field, 32, MAX_CNR_ITEMS as u32 + 1).is_none());
        assert!(h.carve(ItemKind::Field, 32, 0).is_none());
        assert!(h.has_room(MAX_CNR_ITEMS as u32));
    }

    #[test]
    fn records_insert_in_order_and_only_once() {
        let (mut s, r) = heap_with(4);
        assert_eq!(s.insert(&r[0..2], CMA_END, 0), Ok(2));
        assert_eq!(s.insert(&[r[2]], CMA_FIRST, 0), Ok(3));
        assert_eq!(s.insert(&[r[3]], r[2], 0), Ok(4), "after a record");
        let order: Vec<u32> = s.records.iter().map(|&(x, _)| x).collect();
        assert_eq!(order, vec![r[2], r[3], r[0], r[1]]);
        assert_eq!(s.insert(&[r[0]], CMA_END, 0), Err(CnrError::Inserted));
        assert_eq!(s.insert(&[0x1234], CMA_END, 0), Err(CnrError::Invalid), "not allocated here");
        assert_eq!(s.insert(&[r[0] + 4], CMA_END, 0), Err(CnrError::Invalid), "inside a record");
    }

    #[test]
    fn duplicate_or_unknown_order_records_are_refused() {
        let (mut s, r) = heap_with(3);
        assert_eq!(s.insert(&[r[0], r[0]], CMA_END, 0), Err(CnrError::Invalid));
        assert_eq!(s.insert(&[r[0]], r[1], 0), Err(CnrError::Invalid), "order record not inserted");
        assert!(s.records.is_empty());
    }

    #[test]
    fn queries_walk_siblings_and_children() {
        let (mut s, r) = heap_with(5);
        s.insert(&r[0..3], CMA_END, 0).unwrap();
        s.insert(&r[3..5], CMA_END, r[1]).unwrap();
        assert_eq!(s.query(0, CMA_FIRST), Ok(r[0]));
        assert_eq!(s.query(0, CMA_LAST), Ok(r[2]));
        assert_eq!(s.query(r[0], CMA_NEXT), Ok(r[1]));
        assert_eq!(s.query(r[1], CMA_NEXT), Ok(r[2]), "children are not siblings");
        assert_eq!(s.query(r[0], CMA_PREV), Ok(0));
        assert_eq!(s.query(r[1], u32::from(CMA_FIRSTCHILD)), Ok(r[3]));
        assert_eq!(s.query(r[1], u32::from(CMA_LASTCHILD)), Ok(r[4]));
        assert_eq!(s.query(r[4], u32::from(CMA_PARENT)), Ok(r[1]));
        assert_eq!(s.query(r[3], CMA_NEXT), Ok(r[4]));
        assert_eq!(s.query(0x999, CMA_NEXT), Err(()));
        assert_eq!(s.query(r[0], 0x7777), Err(()));
    }

    /// Code review 2026-12-08: finding the records to remove scanned every
    /// record for each one, quadratic under the window manager's lock.
    #[test]
    fn removing_many_records_is_linear() {
        const N: usize = 30_000;
        let mut s = CnrState::new(0);
        s.heap.add_arena(0x10_0000, N as u32 * RECORDCORE_SIZE);
        let r = s.heap.carve(ItemKind::Record, RECORDCORE_SIZE, N as u32).unwrap();
        s.insert(&r[..1], CMA_END, 0).unwrap();
        s.insert(&r[1..N / 2], CMA_END, r[0]).unwrap();
        s.insert(&r[N / 2..], CMA_END, r[1]).unwrap();
        let started = std::time::Instant::now();
        let gone = s.removal(&[r[0]]).unwrap();
        assert_eq!(gone.len(), N);
        assert_eq!(gone[..3], [r[0], r[1], r[2]], "breadth first, in item order");
        // Many tops, among them repeated ones and their own descendants.
        let mut tops = r[1..].to_vec();
        tops.push(r[1]);
        assert_eq!(s.removal(&tops).unwrap().len(), N - 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
        s.remove(&gone);
        assert!(s.records.is_empty());
    }

    #[test]
    fn removing_a_parent_takes_its_children() {
        let (mut s, r) = heap_with(4);
        s.insert(&r[0..2], CMA_END, 0).unwrap();
        s.insert(&r[2..4], CMA_END, r[0]).unwrap();
        let gone = s.removal(&[r[0]]).unwrap();
        assert_eq!(gone, vec![r[0], r[2], r[3]]);
        s.remove(&gone);
        assert_eq!(s.records, vec![(r[1], 0)]);
        assert!(!s.is_inserted(r[2]));
        assert_eq!(s.removal(&[r[0]]), Err(CnrError::Invalid));
    }

    #[test]
    fn field_infos_insert_and_query() {
        let mut s = CnrState::new(0);
        s.heap.add_arena(0x30_0000, CNR_ARENA_BYTES);
        let f = s.heap.carve(ItemKind::Field, FIELDINFO_SIZE, 3).unwrap();
        assert_eq!(s.insert_fields(&f[0..2], CMA_END), Ok(2));
        assert_eq!(s.insert_fields(&[f[2]], CMA_FIRST), Ok(3));
        assert_eq!(s.fields, vec![f[2], f[0], f[1]]);
        assert_eq!(s.query_field(0, CMA_FIRST), Ok(f[2]));
        assert_eq!(s.query_field(f[0], CMA_NEXT), Ok(f[1]));
        assert_eq!(s.query_field(f[1], CMA_NEXT), Ok(0));
        assert_eq!(s.query_field(f[2], CMA_PREV), Ok(0));
        assert_eq!(s.insert_fields(&[f[0]], CMA_END), Err(CnrError::Inserted));
        let (mut t, r) = heap_with(1);
        assert_eq!(t.insert_fields(&r, CMA_END), Err(CnrError::Invalid), "a record is no field info");
    }

    #[test]
    fn cnrinfo_round_trips_by_flags() {
        let mut info = CnrInfo::default();
        let mut w = [0u32; 23];
        w[4] = 0x5000;
        w[5] = CV_DETAIL | CA_DETAILSVIEWTITLES;
        w[18] = 3;
        info.set_from(&w, CMA_CNRTITLE | CMA_FLWINDOWATTR);
        assert_eq!((info.title, info.window_attr, info.line_spacing), (0x5000, CV_DETAIL | CA_DETAILSVIEWTITLES, 0));
        let out = info.words(7, 2);
        assert_eq!((out[0], out[4], out[9], out[21]), (CNRINFO_SIZE, 0x5000, 7, 2));
    }

    #[test]
    fn views_and_their_texts() {
        assert_eq!(view_of(CV_ICON), View::Icon);
        assert_eq!(view_of(CV_TEXT | CV_FLOW), View::Text);
        assert_eq!(view_of(CV_DETAIL | CV_TEXT), View::Detail);
        assert_eq!(text_offset(View::Name, false), RC_PSZNAME);
        assert_eq!(text_offset(View::Name, true), RC_PSZICON, "mini records show pszIcon");
        assert_eq!(sel_mode(0), SelMode::Single);
        assert_eq!(sel_mode(CCS_EXTENDSEL), SelMode::Extended);
        assert_eq!(sel_mode(CCS_MULTIPLESEL), SelMode::Multiple);
    }

    #[test]
    fn frames_stack_title_header_and_rows() {
        let f = Frame::new(CV_DETAIL | CA_DETAILSVIEWTITLES | CA_CONTAINERTITLE | CA_TITLESEPARATOR, 0, (0, LINE_H), 200, 100);
        assert_eq!(f.title, Some((1, 80, 198, 19)));
        assert_eq!(f.header, Some((1, 61, 198, 19)));
        assert_eq!(f.rows, (1, 1, 198, 60));
        assert_eq!(f.capacity(), 3);
        let plain = Frame::new(CV_TEXT | CA_DETAILSVIEWTITLES, 2, (0, LINE_H), 200, 100);
        assert_eq!((plain.title, plain.header, plain.row_h), (None, None, 20));
    }

    #[test]
    fn lists_place_rows_or_flowed_columns() {
        let f = Frame::new(CV_TEXT, 0, (0, LINE_H), 200, 56);
        assert_eq!(f.capacity(), 3);
        let one = place_list(&f, &[0; 5], 1, false);
        assert_eq!(one.iter().map(|p| p.0).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(one[0].1, (1, 37, 198, 18));
        let flow = place_list(&f, &[40, 50, 30, 20, 60], 0, true);
        assert_eq!(flow.len(), 5);
        assert_eq!(flow[3].1, (1 + 58 + COLUMN_GAP, 37, 68, 18), "second column, as wide as its widest");
        assert_eq!(scroll_to(0, 4, 3, false, &one, 199), 2);
        assert_eq!(scroll_to(3, 1, 3, false, &one, 199), 1);
        assert_eq!(scroll_to(3, 1, 3, true, &flow, 199), 0, "flowed views scroll by columns");
    }

    #[test]
    fn dates_and_times_follow_the_country() {
        assert_eq!(format_date(9, 3, 2026, 0, '-'), "03-09-2026");
        assert_eq!(format_date(9, 3, 2026, 1, '.'), "09.03.2026");
        assert_eq!(format_date(9, 3, 2026, 2, '/'), "2026/03/09");
        assert_eq!(format_time(14, 5, 7, 1, ':'), "14:05:07");
        assert_eq!(format_time(14, 5, 7, 0, ':'), " 2:05:07pm");
        assert_eq!(format_time(0, 0, 0, 0, ':'), "12:00:00am");
    }

    #[test]
    fn huge_column_widths_stay_bounded() {
        let f = fixture(0);
        let fis = detail(&f, [0x8000_0000, u32::MAX, 0x7FFF_FFFF], CA_DETAILSVIEWTITLES, 2);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        for c in &snap.cols {
            assert!(c.w > 0 && c.w <= MAX_WINDOW_COORD + 2 * CELL_PAD, "{c:?}");
            assert!(c.x <= MAX_DETAIL_WIDTH);
        }
        // Painting and scrolling to the far end do not overflow.
        f.paint_ops();
        f.send(WM_HSCROLL, CID_HSCROLL, SB_PAGERIGHT << 16);
        f.send(CM_SCROLLWINDOW, CMA_HORIZONTAL, i32::MAX as u32);
        f.paint_ops();
        let _ = fis;
    }

    #[test]
    fn split_bar_and_panes() {
        assert_eq!(split_x(0, 200), MIN_PANE);
        assert_eq!(split_x(5, 200), MIN_PANE);
        assert_eq!(split_x(500, 200), 200 - SPLIT_W - MIN_PANE);
        let one = detail_panes(&[50, 60, 70], None, 0, (1, 100), [500, 0]);
        assert_eq!(one, vec![Pane { x: 1, w: 100, first: 0, end: 3, content: 180, off: 80 }], "scroll kept in the content");
        let two = detail_panes(&[50, 60, 70], Some(1), 40, (1, 200), [10, 20]);
        assert_eq!(two[0], Pane { x: 1, w: 40, first: 0, end: 1, content: 50, off: 10 });
        assert_eq!(two[1], Pane { x: 1 + 40 + SPLIT_W, w: 200 - 40 - SPLIT_W, first: 1, end: 3, content: 130, off: 0 });
        assert_eq!(detail_panes(&[50, 60], Some(2), 40, (1, 200), [0, 0]).len(), 1, "no columns right of the bar");
    }

    /// A details view of `n` records with three fixed-width string
    /// columns (titled "A", "B", "C"; each record's values in its data):
    /// the field infos.
    fn detail(f: &Fx, widths: [u32; 3], attr: u32, n: u32) -> Vec<u32> {
        let first = f.send(CM_ALLOCDETAILFIELDINFO, 3, 0);
        let mut fis = vec![first];
        while fis.len() < 3 { fis.push(f.rd(fis.last().unwrap() + FI_NEXT)); }
        f.loader.guest_write_bytes(BUF + 0xC00, b"A\0B\0C\0value\0").unwrap();
        for (k, &fi) in fis.iter().enumerate() {
            f.wr(fi + FI_FLDATA, CFA_STRING);
            f.wr(fi + FI_OFFSTRUCT, RECORDCORE_SIZE + 4 * k as u32);
            f.wr(fi + FI_CXWIDTH, widths[k]);
            f.wr(fi + FI_TITLE, BUF + 0xC00 + 2 * k as u32);
        }
        for (o, v) in [(0, 16), (4, CMA_END), (8, 1), (12, 3)] { f.wr(BUF + 0x500 + o, v); }
        f.send(CM_INSERTDETAILFIELDINFO, fis[0], BUF + 0x500);
        let recs = f.alloc(n, 12);
        for &r in &recs { for k in 0..3 { f.wr(r + RECORDCORE_SIZE + 4 * k, BUF + 0xC06); } }
        f.insert(recs[0], n, CMA_END, 0);
        f.set_view(CV_DETAIL | attr);
        fis
    }

    /// A column's data stand in the row, and its heading in its place, as
    /// the field's flags say; numbers, dates and times in the form of the
    /// session's locale.
    #[test]
    fn columns_place_and_form_their_data_as_their_flags_say() {
        const SPACE: i32 = 30;
        let f = fixture(0);
        let fis = detail(&f, [90, 90, 90], CA_DETAILSVIEWTITLES, 1);
        let rec = f.send(CM_QUERYRECORD, 0, CMA_FIRST);
        f.loader.with_cnr(f.cnr, |s, _| s.info.line_spacing = SPACE as u32);
        f.wr(rec + RECORDCORE_SIZE, 1_234_567);
        f.wr(rec + RECORDCORE_SIZE + 4, 31 | 12 << 8 | 2026 << 16);
        f.wr(rec + RECORDCORE_SIZE + 8, 9 | 5 << 8 | 7 << 16);
        let place = |flags: [u32; 3], titles: [u32; 3]| {
            for k in 0..3 {
                f.wr(fis[k] + FI_FLDATA, flags[k]);
                f.wr(fis[k] + FI_FLTITLE, titles[k]);
            }
            assert_eq!(f.send(CM_INVALIDATEDETAILFIELDINFO, 0, 0), 1);
            f.loader.painted_texts(f.cnr)
        };
        const LEFT: u32 = 1;
        let loc = f.loader.shared.locale();
        let (sep, dot, colon) = (loc.numbers.thousands_sep as char, loc.time.date_sep as char, loc.time.time_sep as char);
        let a = place([CFA_ULONG | CFA_TOP | LEFT, CFA_DATE | CFA_VCENTER | LEFT, CFA_TIME | CFA_BOTTOM | LEFT], [LEFT, LEFT, LEFT]);
        let (heads, data) = a.split_at(3);
        assert_eq!(heads.iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["A", "B", "C"]);
        assert_eq!(data[0].2, format!("1{sep}234{sep}567"));
        assert_eq!(data[1].2, format_date(31, 12, 2026, loc.time.date_fmt, dot));
        assert!(data[1].2.contains("2026") && data[1].2.contains("31"), "{}", data[1].2);
        assert_eq!(data[2].2, format_time(9, 5, 7, loc.time.time_fmt, colon));
        assert!(data[2].2.contains(&format!("9{colon}05{colon}07")), "{}", data[2].2);
        assert_eq!((data[0].1 - data[2].1, data[1].1 - data[2].1), (SPACE, SPACE / 2), "at the top, in the middle, at the bottom");
        assert!((0..3).all(|k| data[k].0 == heads[k].0), "both on the left");
        // Across: in the middle and on the right, and again where nothing is said.
        let b = place([CFA_ULONG | CFA_RIGHT, CFA_DATE | CFA_CENTER, CFA_TIME], [CFA_CENTER, CFA_RIGHT, CFA_CENTER | CFA_VCENTER]);
        let font = Painter::new(&f.loader, 0, f.cnr).font();
        let w = |t: &str| crate::gui::font::text_width(t, font);
        let room = 90 + 2 * CELL_PAD;
        let shift = |k: usize| b[k].0 - a[k].0;
        // The room less the pads, and a pel before the right one.
        let inner = room - 2 * CELL_PAD - 1;
        assert_eq!([shift(0), shift(1), shift(2)],
                   [(room - w("A")) / 2 - CELL_PAD, inner - w("B"), (room - w("C")) / 2 - CELL_PAD]);
        assert_eq!([shift(3), shift(4), shift(5)],
                   [inner - w(&b[3].2), (room - w(&b[4].2)) / 2 - CELL_PAD, 0]);
        assert!(b[3..].iter().all(|t| t.1 == data[1].1), "in the middle, unless said");
        // A picture as the heading.
        f.wr(fis[1] + FI_FLTITLE, CFA_BITMAPORICON | CFA_RIGHT);
        f.wr(fis[1] + FI_TITLE, FOLDER);
        assert_eq!(f.send(CM_INVALIDATEDETAILFIELDINFO, 0, 0), 1);
        let pictures = f.blits();
        assert_eq!(pictures.len(), 1);
        assert_eq!((pictures[0].0, pictures[0].1), (a[1].0 + inner - LINE_H, a[1].1), "where the text would be");
        assert_eq!(f.loader.painted_texts(f.cnr).iter().map(|t| t.2.as_str()).filter(|t| t.len() == 1).collect::<Vec<_>>(), ["A", "C"]);
    }

    /// Where the title stands, and how records look that are not to be
    /// chosen or are a drag's target.
    #[test]
    fn titles_and_emphasis_show_as_asked() {
        use crate::gui::surface::DrawOp;
        const CA_TITLECENTER: u32 = 0x2000;
        let f = fixture(0);
        let r = f.named(&["one", "two"], 0);
        f.loader.guest_write_bytes(BUF + 0xC00, b"Title\0").unwrap();
        f.loader.with_cnr(f.cnr, |s, _| s.info.title = BUF + 0xC00);
        let x = |attr: u32| {
            f.set_view(CV_TEXT | CA_CONTAINERTITLE | attr);
            f.loader.painted_texts(f.cnr).iter().find(|t| t.2 == "Title").unwrap().0
        };
        let (left, middle, right) = (x(CA_TITLELEFT), x(CA_TITLECENTER), x(CA_TITLERIGHT));
        assert!((left + right - 2 * middle).abs() <= 1 && left < middle, "{left} {middle} {right}");
        assert_eq!(middle, x(0), "in the middle, unless said");
        let color = |i: usize| f.loader.painted_texts(f.cnr).iter().find(|t| t.2 == ["one", "two"][i]).unwrap().3;
        assert_eq!(color(0), color(1));
        f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_DISABLED << 16);
        assert_eq!(color(0), DISABLED_TEXT_COLOR);
        assert_ne!(color(1), DISABLED_TEXT_COLOR);
        let outlined = || f.paint_ops().iter().filter(|o| matches!(o, DrawOp::Box { color: TARGET_COLOR, .. })).count();
        assert_eq!(outlined(), 0);
        f.send(CM_SETRECORDEMPHASIS, r[1], 1 | CRA_TARGET << 16);
        assert_eq!(outlined(), 4, "a line on each side");
        f.send(CM_SETRECORDEMPHASIS, r[1], CRA_TARGET << 16);
        assert_eq!(outlined(), 0);
    }

    /// `CA_MIXEDTARGETEMPH`: a drop on a record or between two; the other
    /// kinds know only one of these.
    #[test]
    fn mixed_target_emphasis_is_on_or_between_records() {
        let f = fixture(0);
        let r = f.named(&["one", "two"], 0);
        let at = |attr: u32| {
            f.set_view(CV_TEXT | attr);
            let snap = f.loader.snapshot(f.cnr).unwrap();
            let h = snap.frame().row_h;
            let second = snap.frame().rows.1 + snap.frame().rows.3 - 2 * h;
            [1, h / 2, h - 2].map(|y| f.loader.container_drag_target(f.cnr, (20, second + y)))
        };
        let on = (CN_DRAGOVER, r[1], TargetEmph::Record(r[1]));
        let after = |i: usize| (CN_DRAGAFTER, r[i], TargetEmph::After(r[i]));
        assert_eq!(at(CA_MIXEDTARGETEMPH), [after(1), on, after(0)]);
        assert_eq!(at(0), [on, on, on]);
        assert!(at(CA_ORDEREDTARGETEMPH).iter().all(|t| t.0 == CN_DRAGAFTER));
    }

    /// `CRA_DROPONABLE` is for the owner to read: it is asked about a
    /// record without it as about one with it.
    #[test]
    fn a_container_asks_its_owner_about_every_record() {
        const CRA_DROPONABLE: u32 = 0x0020;
        let f = fixture(0);
        let r = f.named(&["one", "two"], 0);
        f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_DROPONABLE << 16);
        f.set_view(CV_TEXT);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!([r[0], r[1]].map(|r| snap.attr(r) & CRA_DROPONABLE), [CRA_DROPONABLE, 0]);
        let (rows, h) = (snap.frame().rows, snap.frame().row_h);
        for (i, &rec) in r.iter().enumerate() {
            let y = rows.1 + rows.3 - (i as i32 + 1) * h + h / 2;
            assert_eq!(f.loader.container_drag_target(f.cnr, (20, y)), (CN_DRAGOVER, rec, TargetEmph::Record(rec)));
        }
    }

    /// Records a program names are looked for, with `CCS_VERIFYPOINTERS`
    /// or without.
    #[test]
    fn records_are_checked_with_ccs_verifypointers_or_without() {
        const CCS_VERIFYPOINTERS: u32 = 0x10;
        for style in [0, CCS_VERIFYPOINTERS] {
            let f = fixture(style);
            let r = f.named(&["one"], 0);
            assert_eq!(f.send(CM_SETRECORDEMPHASIS, r[0], 1 | CRA_SELECTED << 16), 1);
            for bad in [r[0] + 4, 0xFFFF_0000] {
                assert_eq!(f.loader.message_failure(|| f.send(CM_SETRECORDEMPHASIS, bad, 1 | CRA_SELECTED << 16)), (0, PMERR_INVALID_PARAMETERS));
            }
        }
    }

    fn scroll_notes(f: &Fx) -> Vec<[u32; 3]> {
        std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into_iter().filter_map(|c| match c.kind {
            OwnerCallKind::ContainerNotify { code, block } if u32::from(code) == CN_SCROLL => Some(block),
            _ => None,
        }).collect()
    }

    fn bar_of(f: &Fx, id: u32) -> (bool, i32, i32, i16) {
        let wm = f.loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(wm.find_child_by_id(f.cnr, id).unwrap()).unwrap();
        (w.visible, w.x, w.cx, w.scrollbar.last)
    }

    #[test]
    fn wide_details_scroll_across() {
        let f = fixture(0);
        let fis = detail(&f, [150, 150, 100], CA_DETAILSVIEWTITLES, 3);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        // 3 columns of 158, 158, 108 pels (with padding) in 298: a bar.
        assert_eq!(snap.bars(), (false, true));
        assert_eq!(snap.frame().rows.1, BORDER + SCROLLBAR_W, "the rows above the bar");
        f.loader.cnr_sync_scrollbar(f.cnr, &snap);
        let content = 3 * 2 * CELL_PAD + 400;
        assert_eq!(bar_of(&f, CID_HSCROLL), (true, BORDER, 298, (content - 298) as i16));
        assert!(!bar_of(&f, CID_RIGHTHSCROLL).0);
        // A page right: the columns move left; CN_SCROLL across.
        scroll_notes(&f);
        f.send(WM_HSCROLL, CID_HSCROLL, SB_PAGERIGHT << 16);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.hscroll[0], content - 298, "clamped to the end");
        assert_eq!(snap.columns()[0].x, BORDER - (content - 298));
        assert_eq!(scroll_notes(&f), vec![[f.cnr, (content - 298) as u32, CMA_HORIZONTAL]]);
        f.send(WM_HSCROLL, CID_HSCROLL, SB_LINELEFT << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().hscroll[0], content - 298 - H_LINE);
        // CM_SCROLLWINDOW across, by pels.
        assert_eq!(f.send(CM_SCROLLWINDOW, CMA_HORIZONTAL, (-10i32) as u32), 1);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().hscroll[0], content - 298 - H_LINE - 10);
        // Column headings and cells are drawn inside the rows' width.
        let texts: Vec<i32> = f.paint_ops().into_iter().filter_map(|o| match o {
            crate::gui::surface::DrawOp::Text { x, .. } => Some(x), _ => None }).collect();
        assert!(!texts.is_empty());
        let _ = fis;
        // Narrow columns: no bar.
        let g = fixture(0);
        detail(&g, [20, 20, 20], 0, 2);
        assert_eq!(g.loader.snapshot(g.cnr).unwrap().bars(), (false, false));
    }

    /// The separators and the split bar's edges are drawn in
    /// `PP_BORDERCOLOR`; without a place for it there is no split bar.
    #[test]
    fn the_border_colour_is_the_separators() {
        use crate::gui::surface::DrawOp;
        const RED: u32 = 0x00FF_0000;
        let f = fixture(0);
        let fis = detail(&f, [100, 100, 100], CA_DETAILSVIEWTITLES | CA_CONTAINERTITLE | CA_TITLESEPARATOR, 2);
        f.wr(fis[1] + FI_FLDATA, CFA_STRING | CFA_SEPARATOR);
        let set = |fl: u32| {
            for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
            f.wr(BUF + 0x608, fis[0]);
            f.wr(BUF + 0x600 + 88, 60);
            assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, fl), 1);
        };
        set(CMA_PFIELDINFOLAST);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().panes().len(), 1);
        set(CMA_XVERTSPLITBAR);
        let red = || f.paint_ops().iter().filter(|o| matches!(o, DrawOp::Box { color: RED, .. })).count();
        assert_eq!(red(), 0);
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(f.cnr).unwrap().pres_params
            .set(super::super::pm_presparam::PP_BORDERCOLOR, &RED.to_le_bytes());
        assert_eq!(red(), 6, "under the title, under the headings, the column's twice, both edges of the bar");
    }

    /// In use is what the object's column shows (`pFieldInfoObject`, the
    /// leftmost without one); the source of a menu is outlined.
    #[test]
    fn emphasis_is_drawn_in_the_details_view() {
        use crate::gui::surface::DrawOp;
        let f = fixture(0);
        let fis = detail(&f, [40; 3], 0, 1);
        let rec = f.loader.snapshot(f.cnr).unwrap().rows[0].0;
        for (k, &fi) in fis.iter().enumerate().take(2) {
            f.wr(fi + FI_FLDATA, CFA_BITMAPORICON);
            f.wr(rec + RECORDCORE_SIZE + 4 * k as u32, FOLDER);
        }
        let hatched = || f.paint_ops().iter().filter_map(|o| match o {
            DrawOp::Shape { points, .. } => Some(points[0].0),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(hatched().is_empty());
        f.send(CM_SETRECORDEMPHASIS, rec, 1 | CRA_INUSE << 16);
        let first = hatched();
        assert_eq!(first.len(), 1);
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x60C, fis[1]);
        assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, CMA_PFIELDINFOOBJECT), 1);
        let second = hatched();
        assert_eq!((second.len(), second[0] - first[0]), (1, 40 + 2 * CELL_PAD), "one column on");
        let dotted = || f.paint_ops().iter().filter(|o| matches!(o, DrawOp::Line { .. })).count();
        let before = dotted();
        f.send(CM_SETRECORDEMPHASIS, rec, 1 | CRA_SOURCE << 16);
        assert_eq!(dotted(), before + 4);
    }

    #[test]
    fn a_split_details_view_has_two_panes() {
        let f = fixture(0);
        let fis = detail(&f, [100, 150, 150], CA_DETAILSVIEWTITLES, 3);
        // pFieldInfoLast = the first column, the split bar at 80.
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 8, fis[0]);
        f.wr(BUF + 0x600 + 88, 80);
        assert_eq!(f.send(CM_SETCNRINFO, BUF + 0x600, CMA_PFIELDINFOLAST | CMA_XVERTSPLITBAR), 1);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        let panes = snap.panes();
        assert_eq!(panes.len(), 2);
        assert_eq!((panes[0].x, panes[0].w, panes[0].end), (BORDER, 80, 1));
        assert_eq!(panes[1].x, BORDER + 80 + SPLIT_W);
        let cols = snap.columns();
        assert_eq!((cols[0].pane, cols[1].pane, cols[1].x), (0, 1, panes[1].x));
        // Both panes overflow: two bars, one under each.
        f.loader.cnr_sync_scrollbar(f.cnr, &snap);
        assert_eq!(bar_of(&f, CID_HSCROLL).0..=bar_of(&f, CID_HSCROLL).0, true..=true);
        assert_eq!((bar_of(&f, CID_RIGHTHSCROLL).1, bar_of(&f, CID_RIGHTHSCROLL).2), (panes[1].x, panes[1].w));
        // The right pane scrolls by itself.
        f.send(WM_HSCROLL, CID_RIGHTHSCROLL, SB_LINERIGHT << 16);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().hscroll, [0, H_LINE]);
        // CM_QUERYVIEWPORTRECT of the right pane.
        assert_eq!(f.send(CM_QUERYVIEWPORTRECT, BUF + 0x700, u32::from(CMA_WINDOW) | 1 << 16), 1);
        assert_eq!((f.rd(BUF + 0x700), f.rd(BUF + 0x708)), (panes[1].x as u32, (panes[1].x + panes[1].w) as u32));
        // Dragging the split bar moves it; CNRINFO reports the new place.
        let (sx, sy, _, sh) = snap.split_rect().unwrap();
        assert_eq!(f.send(WM_BUTTON1DOWN, Fx::at(sx + 1, sy + sh / 2), 0), 1);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().pressed_control, f.cnr);
        assert_eq!(f.send(WM_MOUSEMOVE, Fx::at(sx + 1 + 40, sy + 5), 0), 1);
        assert_eq!(f.send(WM_BUTTON1UP, Fx::at(sx + 41, sy + 5), 0), 1);
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().pressed_control, 0);
        f.send(CM_QUERYCNRINFO, BUF + 0x400, CNRINFO_SIZE);
        assert_eq!(f.rd(BUF + 0x400 + 88), 120, "xVertSplitbar");
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().panes()[0].w, 120);
        // Moves without the bar held are not the container's.
        assert!(f.loader.container_message(f.cnr, WM_MOUSEMOVE, Fx::at(5, 5), 0).is_none());
        // A drag to the far left stops at the narrowest pane.
        f.send(WM_BUTTON1DOWN, Fx::at(BORDER + 121, sy + 5), 0);
        f.send(WM_MOUSEMOVE, Fx::at(-50, sy + 5), 0);
        f.send(WM_BUTTON1UP, Fx::at(-50, sy + 5), 0);
        assert_eq!(f.loader.snapshot(f.cnr).unwrap().panes()[0].w, MIN_PANE);
    }

    #[test]
    fn the_icon_view_scrolls_across() {
        let f = fixture(0);
        let r = f.named(&["far"], 0);
        f.place(r[0], 600, 50);
        f.send(CM_INVALIDATERECORD, 0, 0);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert!(snap.bars().1, "an icon right of the work area");
        let (pos, max) = snap.icon_xscroll();
        assert_eq!(pos, 0);
        assert!(max >= 600 + ICON_SIZE - 298, "{max}");
        f.send(WM_HSCROLL, CID_HSCROLL, SB_PAGERIGHT << 16);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.info.origin.0 as i32, snap.frame().rows.2, "the work area moved a page across");
        assert_eq!(scroll_notes(&f), vec![[f.cnr, snap.frame().rows.2 as u32, CMA_HORIZONTAL]]);
        assert_eq!(f.send(WM_HSCROLL, CID_RIGHTHSCROLL, SB_PAGERIGHT << 16), 0, "no right pane");
    }

    fn draw_calls(f: &Fx) -> Vec<(u32, u32, u32)> {
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter().filter_map(|c| match c.kind {
            OwnerCallKind::ContainerDrawItem { rec, fi, part } => Some((rec, fi, part)), _ => None,
        }).collect()
    }

    #[test]
    fn a_subclassed_container_paints_its_own_background() {
        use crate::gui::surface::DrawOp;
        let f = fixture(0);
        f.set_view(CV_TEXT | CA_OWNERDRAW | CA_OWNERPAINTBACKGROUND);
        let r = f.named(&["one"], 0);
        let kinds = |f: &Fx| f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .filter(|c| c.control == f.cnr).map(|c| c.kind).collect::<Vec<_>>();
        f.paint_ops();
        assert_eq!(kinds(&f), vec![OwnerCallKind::ContainerDrawItem { rec: r[0], fi: 0, part: CMA_TEXT }],
                   "not subclassed: nobody to ask");
        f.loader.shared.window_mgr.lock_or_recover().owner_calls.clear();
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(f.cnr).unwrap().pfn_wp = 0x6000;
        let whole = |o: &DrawOp| matches!(o, DrawOp::Box { x1: 10, y1: 10, x2: 309, y2: 209, fill: true, .. });
        assert!(f.paint_ops().iter().any(whole), "the container's own background first");
        assert_eq!(kinds(&f), vec![OwnerCallKind::ContainerBackground,
                                   OwnerCallKind::ContainerDrawItem { rec: r[0], fi: 0, part: CMA_TEXT }],
                   "the background first, so the items land on it");
        // CM_PAINTBACKGROUND to the container's own procedure, mp1 = an
        // OWNERBACKGROUND for the whole window.
        let call = OwnerCall { control: f.cnr, kind: OwnerCallKind::ContainerBackground };
        let crate::loader::pm_owner::OwnerSetup::Call { wnd_proc, owner, msg, block, hps, .. } = f.loader.owner_call_setup(&call)
        else { panic!("a call") };
        assert_eq!((wnd_proc, owner, msg), (0x6000, f.cnr, CM_PAINTBACKGROUND));
        assert_eq!(block, vec![f.cnr, hps, 0, 0, 300, 200, ID]);
        // TRUE: the contents are drawn again over it, without the fill.
        let s = {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(f.cnr);
            wm.frame_surface(frame).unwrap()
        };
        s.lock_or_recover().record = Some(Vec::new());
        f.loader.container_background_done(f.cnr, true);
        let ops = s.lock_or_recover().record.take().unwrap();
        assert!(!ops.is_empty() && !ops.iter().any(whole), "contents only: {ops:?}");
        s.lock_or_recover().record = Some(Vec::new());
        f.loader.container_background_done(f.cnr, false);
        assert!(s.lock_or_recover().record.take().unwrap().is_empty(), "FALSE: the container's own stays");
    }

    #[test]
    fn owner_drawn_records_and_columns() {
        let f = fixture(0);
        f.set_view(CV_TEXT | CA_OWNERDRAW);
        let r = f.named(&["one", "two"], 0);
        f.paint_ops();
        assert_eq!(draw_calls(&f), vec![(r[0], 0, CMA_TEXT), (r[1], 0, CMA_TEXT)]);
        // The OWNERITEM: the container, the item's rectangle and the part;
        // pRecord / pFieldInfo after it.
        let call = f.loader.shared.window_mgr.lock_or_recover().owner_calls.iter()
            .find(|c| matches!(c.kind, OwnerCallKind::ContainerDrawItem { .. })).copied().unwrap();
        let client = f.loader.shared.window_mgr.lock_or_recover().get_window(f.cnr).unwrap().owner;
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().pfn_wp = 0x5000;
        let crate::loader::pm_owner::OwnerSetup::Call { msg, mp1, block, hps, .. } = f.loader.owner_call_setup(&call)
        else { panic!("a call") };
        assert_eq!((msg, mp1), (WM_DRAWITEM, ID));
        let rect = f.loader.container_item_rect(f.cnr, r[0], 0, CMA_TEXT).unwrap();
        assert_eq!(block.len(), 14);
        assert_eq!((block[0], block[1], block[10], block[12], block[13]), (f.cnr, hps, CMA_TEXT, r[0], 0));
        assert_eq!((block[6] as i32, block[7] as i32, block[8] as i32, block[9] as i32), rect);
        assert_eq!(rect.3, 199, "the top row, below the top border");
        // FALSE: the container draws the text itself.
        let s = {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let frame = wm.find_frame_for_hwnd(f.cnr);
            wm.frame_surface(frame).unwrap()
        };
        s.lock_or_recover().record = Some(Vec::new());
        f.loader.owner_call_finish(&call, hps, 0, &block);
        let ops = s.lock_or_recover().record.take().unwrap();
        assert!(ops.iter().any(|o| matches!(o, crate::gui::surface::DrawOp::Text { .. })), "{ops:?}");
        // Details view: CFA_OWNER asks for that column's cells only.
        let g = fixture(0);
        let fis = detail(&g, [40, 40, 40], 0, 2);
        g.wr(fis[1] + FI_FLDATA, CFA_STRING | CFA_OWNER);
        let recs: Vec<u32> = g.loader.snapshot(g.cnr).unwrap().rows.iter().map(|&(r, _)| r).collect();
        g.paint_ops();
        assert_eq!(draw_calls(&g), vec![(recs[0], fis[1], CMA_TEXT), (recs[1], fis[1], CMA_TEXT)]);
        let cell = g.loader.container_item_rect(g.cnr, recs[0], fis[1], CMA_TEXT).unwrap();
        let col = g.loader.snapshot(g.cnr).unwrap().columns()[1];
        assert_eq!((cell.0, cell.2), (col.x, col.x + col.w));
        // Icon view with CA_OWNERDRAW: the icon and the text of each.
        let h = fixture(0);
        h.set_view(CV_ICON | CA_OWNERDRAW);
        let r = h.named(&["i"], 0);
        h.send(CM_ARRANGE, CMA_ARRANGESTANDARD, 0);
        h.paint_ops();
        assert_eq!(draw_calls(&h), vec![(r[0], 0, CMA_ICON), (r[0], 0, CMA_TEXT)]);
        let icon = h.loader.container_item_rect(h.cnr, r[0], 0, CMA_ICON).unwrap();
        assert_eq!((icon.2 - icon.0, icon.3 - icon.1), (ICON_SIZE, ICON_SIZE));
        // One out of view is not asked for.
        h.place(r[0], 5000, 0);
        h.paint_ops();
        assert!(draw_calls(&h).is_empty());
    }

    #[test]
    fn the_title_and_column_headings_are_edited() {
        let open = |f: &Fx, fi: u32, id: u32| {
            for i in 0..7 { f.wr(BUF + 0x480 + 4 * i, 0); }
            f.wr(BUF + 0x480, CNREDITDATA_SIZE);
            f.wr(BUF + 0x48C, fi);
            f.wr(BUF + 0x480 + CED_ID, id);
            f.send(CM_OPENEDIT, BUF + 0x480, 0)
        };
        let f = fixture(0);
        let fis = detail(&f, [60, 60, 60], CA_DETAILSVIEWTITLES | CA_CONTAINERTITLE, 1);
        f.loader.guest_write_bytes(BUF + 0xD00, b"Files\0").unwrap();
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 16, BUF + 0xD00);
        f.send(CM_SETCNRINFO, BUF + 0x600, CMA_CNRTITLE);
        f.notes();
        // The title: its PSZ in a cell of the container.
        assert_eq!(open(&f, 0, CID_CNRTITLEWND), 1);
        let n = f.notes();
        let cell = n[0].1[4];
        assert_eq!(n, vec![(CN_BEGINEDIT, [CNREDITDATA_SIZE, f.cnr, 0, 0, cell, 0, CID_CNRTITLEWND])]);
        assert_eq!(f.rd(cell), BUF + 0xD00);
        let mle = f.loader.shared.window_mgr.lock_or_recover().find_child_by_id(f.cnr, CID_MLE).unwrap();
        assert_eq!(f.loader.shared.window_mgr.lock_or_recover().get_window(mle).unwrap().text, "Files");
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(mle).unwrap().text = "Documents".into();
        f.send(CM_CLOSEEDIT, 0, 0);
        let n = f.notes();
        assert_eq!(n[0].0, CN_REALLOCPSZ);
        // The owner gives the title a new buffer through the cell.
        f.wr(cell, BUF + 0xD40);
        f.loader.container_realloc_done(f.cnr, 1, n[0].1);
        assert_eq!(f.loader.guest_read_bytes(BUF + 0xD40, 10).unwrap(), b"Documents\0");
        f.send(CM_QUERYCNRINFO, BUF + 0x400, CNRINFO_SIZE);
        assert_eq!(f.rd(BUF + 0x400 + 16), BUF + 0xD40, "the new title");
        f.notes();
        // A heading: ppszText = the field info's pTitleData.
        assert_eq!(open(&f, fis[1], CID_LEFTCOLTITLEWND), 1);
        assert_eq!(f.notes()[0].1, [CNREDITDATA_SIZE, f.cnr, 0, fis[1], fis[1] + FI_TITLE, 0, CID_LEFTCOLTITLEWND]);
        f.send(CM_CLOSEEDIT, 0, 0);
        f.notes();
        // Alt+click on the title band edits the title.
        let title = f.loader.snapshot(f.cnr).unwrap().frame().title.unwrap();
        assert_eq!(f.send(WM_BUTTON1DOWN, Fx::at(title.0 + 5, title.1 + 2), KC_ALT << 16), 1);
        assert_eq!(f.notes()[0].1[6], CID_CNRTITLEWND);
        f.send(CM_CLOSEEDIT, 0, 0);
        f.notes();
        // Read-only titles and headings.
        f.wr(fis[2] + FI_FLTITLE, CFA_FITITLEREADONLY);
        assert_eq!(open(&f, fis[2], CID_LEFTCOLTITLEWND), 0, "CFA_FITITLEREADONLY");
        assert_eq!(open(&f, 0x1234, CID_LEFTCOLTITLEWND), 0, "not a column");
        f.set_view(CV_DETAIL | CA_DETAILSVIEWTITLES | CA_CONTAINERTITLE | CA_TITLEREADONLY);
        assert_eq!(open(&f, 0, CID_CNRTITLEWND), 0, "CA_TITLEREADONLY");
        f.set_view(CV_DETAIL);
        assert_eq!(open(&f, fis[0], CID_LEFTCOLTITLEWND), 0, "no headings shown");
        assert_eq!(open(&f, 0, CID_CNRTITLEWND), 0, "no title shown");
        f.set_view(CV_DETAIL | CA_DETAILSVIEWTITLES);
        // A column removed and freed ends the edit of its heading.
        assert_eq!(open(&f, fis[0], CID_LEFTCOLTITLEWND), 1);
        f.wr(BUF + 0x700, fis[0]);
        assert_ne!(f.send(CM_REMOVEDETAILFIELDINFO, BUF + 0x700, 1 | u32::from(CMA_FREE) << 16), u32::MAX);
        assert_eq!(f.send(CM_CLOSEEDIT, 0, 0), 0, "the edit ended with its column");
        let g = fixture(CCS_READONLY);
        g.set_view(CV_TEXT | CA_CONTAINERTITLE);
        assert_eq!(open(&g, 0, CID_CNRTITLEWND), 0, "CCS_READONLY");
    }

    /// A hidden built-in window draws nothing on a WM_PAINT queued while it
    /// was shown (a container's scroll bar the view stopped needing kept
    /// its picture).
    #[test]
    fn a_hidden_scroll_bar_does_not_paint() {
        let f = fixture(0);
        let sb = f.loader.shared.window_mgr.lock_or_recover().find_child_by_id(f.cnr, CID_VSCROLL).unwrap();
        let s = {
            let mut wm = f.loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(sb).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (280, 1, 16, 100, false);
            let frame = wm.find_frame_for_hwnd(sb);
            wm.frame_surface(frame).unwrap()
        };
        s.lock_or_recover().record = Some(Vec::new());
        f.loader.dispatch_builtin_control(sb, WM_PAINT, 0, 0);
        assert!(s.lock_or_recover().record.take().unwrap().is_empty(), "hidden: nothing drawn");
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(sb).unwrap().visible = true;
        s.lock_or_recover().record = Some(Vec::new());
        f.loader.dispatch_builtin_control(sb, WM_PAINT, 0, 0);
        assert!(!s.lock_or_recover().record.take().unwrap().is_empty(), "shown: drawn");
    }

    // ── Stage 3: tree look and moves, grid, erasing, stacking, menus ─────

    #[test]
    fn tree_lines_follow_siblings() {
        // a ─ b ─ c   (b has a sibling d after c's subtree)
        //   │   └ c
        //   └ d
        // e
        let lines = tree_lines(&[0, 1, 2, 1, 0]);
        assert_eq!(lines[0], (0, true), "a has a later sibling (e)");
        assert_eq!(lines[1], (0, true), "b goes on to d");
        assert_eq!(lines[2], (0b1, false), "c: the line at level 0 runs through for d");
        assert_eq!(lines[3], (0, false), "d is the last child");
        assert_eq!(lines[4], (0, false));
        assert!(tree_lines(&[0, 70, 0]).len() == 3, "deep levels are bounded");
    }

    #[test]
    fn grid_arrangement_places_rows_of_squares() {
        let p = arrange_grid(Arrange::Top, 5, (32, 32), (80, 70), 250, 200);
        assert_eq!(p.len(), 5);
        assert_eq!(p[0], ((80 - 32) / 2, 200 - ARRANGE_GAP / 2 - 32));
        assert_eq!(p[1].0, 80 + (80 - 32) / 2);
        assert_eq!((p[3].0, p[3].1), (p[0].0, p[0].1 - 70), "three squares a row in 250 pels");
        let (gx, gy) = default_grid((32, 32), LINE_H);
        assert!(gx >= 64 && gy > 32);
    }

    /// Records r0..r5 in a tree: r0 { r2, r3 { r4 } }, r1, r5.
    fn tree_fixture() -> (Fx, Vec<u32>) {
        let f = fixture(0);
        let r = f.alloc(6, 0);
        f.insert(r[0], 2, CMA_END, 0);
        f.insert(r[2], 2, CMA_END, r[0]);
        f.insert(r[4], 1, CMA_END, r[3]);
        f.insert(r[5], 1, CMA_END, 0);
        (f, r)
    }

    fn parent_of(f: &Fx, rec: u32) -> u32 {
        f.loader.with_cnr(f.cnr, |s, _| s.records.iter().find(|&&(x, _)| x == rec).map(|&(_, p)| p)).flatten().unwrap()
    }

    #[test]
    fn cm_movetree_moves_a_subtree() {
        let (f, r) = tree_fixture();
        let mv = |rec: u32, parent: u32, order: u32, sibs: u32| {
            for (o, v) in [(0, rec), (4, parent), (8, order), (12, sibs)] { f.wr(BUF + 0x300 + o, v); }
            f.send(CM_MOVETREE, BUF + 0x300, 0)
        };
        // r3 (with r4) to the top level after r1.
        assert_eq!(mv(r[3], 0, r[1], 0), 1);
        assert_eq!(parent_of(&f, r[3]), 0);
        assert_eq!(parent_of(&f, r[4]), r[3], "its child comes along");
        assert_eq!(f.send(CM_QUERYRECORD, r[1], CMA_NEXT | 1 << 16), r[3]);
        // Under itself or its own child: refused.
        assert_eq!(mv(r[3], r[4], CMA_END, 0), 0);
        assert_eq!(mv(r[3], r[3], CMA_END, 0), 0);
        // r1 and its later siblings (r3, r5) under r0, first.
        assert_eq!(mv(r[1], r[0], CMA_FIRST, 1), 1);
        for x in [r[1], r[3], r[5]] { assert_eq!(parent_of(&f, x), r[0]); }
        assert_eq!(f.send(CM_QUERYRECORD, r[0], u32::from(CMA_FIRSTCHILD) | 1 << 16), r[1]);
        assert_eq!(mv(0x1234, 0, CMA_END, 0), 0, "not a record");
        assert_eq!(mv(r[2], 0, r[2], 0), 0, "after itself");
    }

    #[test]
    fn tree_lines_and_expander_pictures_are_drawn() {
        let (f, r) = tree_fixture();
        f.set_view(CV_TREE | CV_TEXT | CA_TREELINE);
        f.send(CM_EXPANDTREE, 0, 0);
        let plain = f.paint_ops().len();
        // TREEITEMDESC on r0: icons for both states.
        let hptr = crate::loader::pm_pointer::PointerManager::system_handle(3);
        for (o, v) in [(0, 0), (4, 0), (8, hptr), (12, hptr)] { f.wr(BUF + 0x340 + o, v); }
        f.wr(r[0] + RC_PTREEITEMDESC, BUF + 0x340);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.tree_pics[0], Some((hptr, false)));
        assert_eq!(snap.expander_w(), TREE_PICTURE);
        assert!(f.paint_ops().len() > plain / 2);
        // A click on the (wider) expander still closes it.
        let ex = BORDER + snap.expander_x(0);
        f.send(WM_BUTTON1DOWN, Fx::at(ex + TREE_PICTURE - 2, 190), 0);
        assert_eq!(f.rd(r[0] + RC_ATTR) & CRA_EXPANDED, 0, "closed by its picture");
        // CNRINFO's bitmaps stand in for records without a TREEITEMDESC.
        for i in 0..23 { f.wr(BUF + 0x600 + 4 * i, 0); }
        f.wr(BUF + 0x600 + 56, 0x77);
        f.wr(BUF + 0x600 + 60, 0x78);
        f.send(CM_SETCNRINFO, BUF + 0x600, CMA_TREEBITMAP);
        f.wr(r[0] + RC_PTREEITEMDESC, 0);
        f.send(CM_EXPANDTREE, r[3], 0);
        let snap = f.loader.snapshot(f.cnr).unwrap();
        assert_eq!(snap.tree_pics[0], Some((0x78, true)), "r0 is closed: hbmCollapsed");
    }

    #[test]
    fn erased_records_come_back_when_invalidated() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["a", "b"], 0);
        let texts = |f: &Fx| f.paint_ops().iter().filter(|o| matches!(o, crate::gui::surface::DrawOp::Text { .. })).count();
        let both = texts(&f);
        assert_eq!(f.send(CM_ERASERECORD, r[0], 0), 1);
        assert_eq!(texts(&f), both - 1, "erased");
        assert_eq!(f.send(CM_ERASERECORD, 0x1234, 0), 0);
        assert_eq!(f.send(CM_INVALIDATERECORD, f.array(&[r[1]]), 1), 1);
        assert_eq!(texts(&f), both - 1, "another record invalidated");
        f.send(CM_INVALIDATERECORD, 0, 0);
        assert_eq!(texts(&f), both, "all invalidated: back");
    }

    #[test]
    fn insertion_stacks_records_on_top_or_bottom() {
        let f = fixture(0);
        let a = f.named(&["a", "b"], 0);
        let c = f.alloc(1, 0);
        for (o, v) in [(0, 24), (RI_ORDER, CMA_END), (RI_PARENT, 0), (RI_INVALIDATE, 1), (RI_ZORDER, CMA_BOTTOM), (RI_COUNT, 1)] {
            f.wr(BUF + o, v);
        }
        f.send(CM_INSERTRECORD, c[0], BUF);
        for &r in [a[0], a[1], c[0]].iter() { f.place(r, 10, 10); }
        let snap = f.loader.snapshot(f.cnr).unwrap();
        let order: Vec<u32> = snap.z.iter().map(|&i| snap.rows[i].0).collect();
        assert_eq!(order, vec![c[0], a[0], a[1]], "CMA_BOTTOM under the others");
        // Topmost first for CMA_ZORDER.
        for (o, v) in [(0, 24), (4, 0), (8, 0), (12, 300), (16, 300), (QRFR_SEARCH, CMA_PARTIAL | CMA_ZORDER)] { f.wr(BUF + 0x500 + o, v); }
        assert_eq!(f.send(CM_QUERYRECORDFROMRECT, CMA_FIRST, BUF + 0x500), a[1]);
    }

    #[test]
    fn grid_info_and_grid_arrangement() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        f.wr(BUF + 0x380, 20);
        f.loader.guest_write::<i16>(BUF + 0x384, 90).unwrap();
        f.loader.guest_write::<i16>(BUF + 0x386, 80).unwrap();
        assert_eq!(f.send(CM_SETGRIDINFO, BUF + 0x380, 0), 1);
        assert_eq!(f.send(CM_QUERYGRIDINFO, BUF + 0x3A0, 0), 1);
        let rd16 = |a: u32| f.loader.guest_read::<i16>(a).unwrap();
        assert_eq!((rd16(BUF + 0x3A4), rd16(BUF + 0x3A6)), (90, 80));
        assert_eq!(rd16(BUF + 0x3AA), (298 / 90) as i16, "columns of the work area");
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGEGRID, 0), 1);
        assert_eq!(f.ptl(r[1]).0 - f.ptl(r[0]).0, 90, "one square apart");
        // Only the selected one, with Warpine's own CMA_ARRANGESELECTED.
        f.place(r[2], 200, 5);
        f.place(r[0], 222, 6);
        f.send(CM_SETRECORDEMPHASIS, r[2], 1 | CRA_SELECTED << 16);
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGESTANDARD, CMA_ARRANGESELECTED), 1);
        assert!(f.ptl(r[2]).0 < 90, "the selected record to the first place");
        assert_eq!(f.ptl(r[0]), (222, 6), "the others stay");
        f.loader.guest_write::<i16>(BUF + 0x384, 0).unwrap();
        assert_eq!(f.send(CM_SETGRIDINFO, BUF + 0x380, 0), 0, "an empty square");
    }

    /// Grid squares: numbered row by row, marked through pGrid, read back
    /// with their rectangles; CMA_USER arranges into the available ones; a
    /// size that changes the grid clears the marks and tells the owner.
    #[test]
    fn grid_squares_marks_and_resizing() {
        let f = fixture(0);
        let r = f.named(&["a", "b", "c"], 0);
        let gi = BUF + 0x380;
        let squares = BUF + 0x800;
        let set_square = |cx: i16, cy: i16, pgrid: u32| {
            f.wr(gi, 20);
            f.loader.guest_write::<i16>(gi.wrapping_add(4), cx).unwrap();
            f.loader.guest_write::<i16>(gi.wrapping_add(6), cy).unwrap();
            f.wr(gi + 16, pgrid);
        };
        set_square(100, 50, 0);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 0), 1);
        // The grid: 2 columns (298 / 100) by 3 rows (the work area's height / 50).
        f.wr(gi + 16, 0);
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1);
        let rd16 = |a: u32| f.loader.guest_read::<i16>(a).unwrap() as i32;
        let (rows, cols) = (rd16(gi + 8), rd16(gi + 10));
        assert_eq!(cols, 2);
        assert!(rows >= 2, "{rows} rows");
        let count = f.rd(gi + 12);
        assert_eq!(count, (rows * cols) as u32);
        // Each square read back: its number, available, square 2 to the
        // right of square 1, square 3 below it.
        f.wr(gi + 16, squares);
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1);
        let sq = |n: u32| { let a = squares + (n - 1) * 24; (0..6).map(|i| f.rd(a + 4 * i) as i32).collect::<Vec<_>>() };
        assert_eq!(sq(1)[..2], [1, CMA_AVAIL as i32]);
        assert_eq!((sq(1)[2], sq(1)[4]), (0, 100), "square 1 at the left");
        assert_eq!((sq(2)[2], sq(2)[5]), (100, sq(1)[5]), "square 2 beside it");
        assert_eq!((sq(3)[2], sq(3)[5]), (0, sq(1)[3]), "square 3 under square 1");
        // No more squares than the program has room for.
        let marked = squares + 24;
        f.wr(marked, 0xEEEE_EEEE);
        f.wr(gi + 12, 1);
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1);
        assert_eq!((f.rd(gi + 12), f.rd(marked)), (count, 0xEEEE_EEEE));
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1, "asked again with room for all");
        // Square 2 marked unavailable: CMA_USER skips it.
        f.wr(squares + 24 + 4, CMA_UNAVAIL);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 1), 1);
        f.wr(squares + 24 + 4, 0);
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1);
        assert_eq!(f.rd(squares + 24 + 4), CMA_UNAVAIL, "the mark kept");
        assert_eq!(f.send(CM_ARRANGE, CMA_ARRANGEGRID, CMA_USER), 1);
        assert_eq!(f.ptl(r[0]).0, (100 - ICON_SIZE) / 2, "a in square 1");
        assert_eq!(f.ptl(r[1]).0, f.ptl(r[0]).0, "b in square 3, under a");
        assert!(f.ptl(r[1]).1 < f.ptl(r[0]).1);
        assert_eq!(f.ptl(r[2]).0, 100 + (100 - ICON_SIZE) / 2, "c in square 4");
        // A bad mark or number refuses the whole grid.
        f.wr(squares + 4, 7);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 0), 0, "an unknown mark");
        f.wr(squares + 4, CMA_AVAIL);
        f.wr(squares, count + 1);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 0), 0, "a number past the grid");
        f.wr(squares, 1);
        // Both sizes 0 and no pGrid: Warpine's default square again.
        set_square(0, 0, 0);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 0), 1);
        set_square(100, 50, 0);
        assert_eq!(f.send(CM_SETGRIDINFO, gi, 0), 1);
        // Wider: another column; the owner hears the new grid, the marks are gone.
        std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls);
        f.loader.shared.window_mgr.lock_or_recover().get_window_mut(f.cnr).unwrap().cx = 330;
        let _ = f.loader.dispatch_builtin_control(f.cnr, WM_SIZE, 0, 0);
        let told: Vec<(u32, u32)> = std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls)
            .into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerValue { code, mp2 } => Some((u32::from(code), mp2)),
                _ => None,
            }).collect();
        assert_eq!(told, vec![(CN_GRIDRESIZED, rows as u32 | 3 << 16)], "3 columns now");
        f.wr(gi + 16, squares);
        assert_eq!(f.send(CM_QUERYGRIDINFO, gi, 0), 1);
        assert_eq!(f.rd(squares + 24 + 4), CMA_AVAIL, "every square available again");
        // The same size again: nothing to tell.
        let _ = f.loader.dispatch_builtin_control(f.cnr, WM_SIZE, 0, 0);
        assert!(f.loader.shared.window_mgr.lock_or_recover().owner_calls.is_empty());
    }

    #[test]
    fn the_workspace_viewport() {
        let f = fixture(0);
        let r = f.named(&["far"], 0);
        f.place(r[0], 500, 300);
        f.send(CM_INVALIDATERECORD, 0, 0);
        assert_eq!(f.send(CM_QUERYVIEWPORTRECT, BUF + 0x700, u32::from(CMA_WORKSPACE)), 1);
        let rd = |o: u32| f.rd(BUF + 0x700 + o) as i32;
        let (_, _, w, h) = f.loader.snapshot(f.cnr).unwrap().frame().rows;
        assert_eq!((rd(0), rd(4), rd(8), rd(12)), (0, 0, w, h), "the work area at the workspace's origin");
        f.send(CM_SCROLLWINDOW, CMA_HORIZONTAL, 40);
        f.send(CM_SCROLLWINDOW, CMA_VERTICAL, -30i32 as u32);
        f.send(CM_QUERYVIEWPORTRECT, BUF + 0x700, u32::from(CMA_WORKSPACE));
        assert_eq!((rd(0), rd(4), rd(8), rd(12)), (40, 30, 40 + w, 30 + h), "moved with the scrolling");
        // A view of rows: below 0 when scrolled down.
        let many = f.alloc(40, 0);
        f.insert(many[0], 40, CMA_END, 0);
        f.set_view(CV_TEXT);
        let (_, _, w, h) = f.loader.snapshot(f.cnr).unwrap().frame().rows;
        let row_h = f.loader.snapshot(f.cnr).unwrap().frame().row_h;
        f.send(CM_SCROLLWINDOW, CMA_VERTICAL, 3 * row_h as u32);
        f.send(CM_QUERYVIEWPORTRECT, BUF + 0x700, u32::from(CMA_WORKSPACE) | 1 << 16);
        assert_eq!((rd(0), rd(4), rd(8), rd(12)), (0, -3 * row_h, w, h - 3 * row_h), "no split window: the flag is ignored");
    }

    #[test]
    fn context_menu_and_help_reach_the_owner() {
        let f = fixture(0);
        f.set_view(CV_TEXT);
        let r = f.named(&["a", "b"], 0);
        let values = |f: &Fx| -> Vec<(u32, u32)> {
            std::mem::take(&mut f.loader.shared.window_mgr.lock_or_recover().owner_calls).into_iter().filter_map(|c| match c.kind {
                OwnerCallKind::ContainerValue { code, mp2 } => Some((u32::from(code), mp2)),
                _ => None,
            }).collect()
        };
        values(&f);
        // From the pointer: the record under it (row 1 at the top).
        f.send(WM_CONTEXTMENU, Fx::at(20, 189), 0);
        assert_eq!(values(&f), vec![(CN_CONTEXTMENU, r[0])]);
        f.send(WM_CONTEXTMENU, Fx::at(20, 20), 0);
        assert_eq!(values(&f), vec![(CN_CONTEXTMENU, 0)], "over no record");
        // From the keyboard and for help: the cursored record.
        f.send(CM_SETRECORDEMPHASIS, r[1], 1 | CRA_CURSORED << 16);
        values(&f);
        f.send(WM_CONTEXTMENU, 0, super::super::pm_input::MENU_BY_KEY);
        f.send(WM_HELP, 0, 0);
        assert_eq!(values(&f), vec![(CN_CONTEXTMENU, r[1]), (CN_HELP, r[1])]);
    }
}
