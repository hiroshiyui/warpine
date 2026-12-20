// SPDX-License-Identifier: GPL-3.0-or-later
//! PM structures a program hands Warpine, the parsers alone, without the
//! loader (ADR-0112, ADR-0191 addendum, round three), so the fuzz target
//! `pm_structs` reaches them; the loader reads the bytes, these take them
//! apart:
//!
//! - `SWCNTRL`, a switch-list entry (`WinAddSwitchEntry`,
//!   `WinChangeSwitchEntry`; `pm_switch.rs`);
//! - a `MATRIXLF`'s elements (`GpiSetModelTransformMatrix` …;
//!   `pm_xform.rs`);
//! - a `DRAGINFO`'s header and its `DRAGITEM`s (`pm_drag.rs`), which
//!   another program writes into the session's shared memory;
//! - a chain of `RECORDCORE`s / `MINIRECORDCORE`s (`CM_INSERTRECORD`) or
//!   of `FIELDINFO`s (`CM_INSERTDETAILFIELDINFO`), followed through their
//!   next pointers in the program's memory ([`walk_chain`], round six);
//! - the container's structures at a WE program's width (round seven W3):
//!   each is `#pragma pack(2)` with 4-byte `ULONG`s and handles, so its
//!   64-bit layout is the 32-bit one with each pointer word widened to 8
//!   bytes in place ([`widen_words`], [`narrow_words`], [`wide_offset`];
//!   the pointer words of each in [`cnr`]).
//!
//! And one Warpine hands a program: `WM_CREATE`'s `CREATESTRUCT`
//! ([`CreateStruct`], round twelve P1).

/// `WM_CREATE`'s `mp2` (PM Reference, `WM_CREATE`; `<pmwin.h>`'s
/// `CREATESTRUCT`): what the window was created with. The pointers are
/// the program's own, as it passed them (its class name, text, control
/// data and presentation parameters; an atom's `0xFFFFxxxx` as it is).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CreateStruct {
    pub pres_params: u32,
    pub ctl_data: u32,
    pub id: u32,
    pub insert_behind: u32,
    pub owner: u32,
    pub cy: i32,
    pub cx: i32,
    pub y: i32,
    pub x: i32,
    pub style: u32,
    pub text: u32,
    pub class: u32,
    pub parent: u32,
    /// `pszText` and `pszClass` whole, when a WE program's string lies
    /// where no 32-bit address reaches (the reservation area, ADR-0213
    /// stage 5a): given back as they are; 0: `text` / `class`.
    pub text_wide: u64,
    pub class_wide: u64,
    /// `pPresParams` and `pCtlData` likewise (round twenty-nine).
    pub pres_params_wide: u64,
    pub ctl_data_wide: u64,
}

/// `sizeof(CREATESTRUCT)` in a 32-bit program: 13 words.
pub const CREATESTRUCT_SIZE: usize = 13 * 4;
/// The words of a `CREATESTRUCT` that are pointers: `pPresParams`,
/// `pCtlData`, `pszText`, `pszClass` (8 bytes each in a WE program;
/// handles, as `ULONG`s, stay 4).
pub const CREATESTRUCT_PTRS: &[usize] = &[0, 1, 10, 11];
/// The words of `pszText` and `pszClass` among them.
const CREATESTRUCT_PRES_PARAMS: usize = 0;
const CREATESTRUCT_CTL_DATA: usize = 1;
const CREATESTRUCT_TEXT: usize = 10;
const CREATESTRUCT_CLASS: usize = 11;
/// `sizeof(CREATESTRUCT)` in a WE program (`<os2/pm.h>` packed at 2, round
/// thirteen W3): 68 bytes.
pub const CREATESTRUCT_WE_SIZE: usize = CREATESTRUCT_SIZE + 4 * CREATESTRUCT_PTRS.len();

impl CreateStruct {
    /// Its words in a 32-bit program, in `<pmwin.h>`'s order.
    pub fn words32(&self) -> [u32; 13] {
        [self.pres_params, self.ctl_data, self.id, self.insert_behind, self.owner,
         self.cy as u32, self.cx as u32, self.y as u32, self.x as u32, self.style, self.text, self.class, self.parent]
    }

    /// Its words in a WE program (round thirteen W3): each pointer of the
    /// program's given back as its own address (`raise`), a class atom
    /// (`0xFFFF00nn`) as it is.
    pub fn words_we(&self, raise: impl Fn(u32) -> u64) -> Vec<u32> {
        let mut words = widen_words(&self.words32(), CREATESTRUCT_PTRS, raise);
        // A pointer's two words lie past one more word for each pointer
        // before it.
        for (field, whole) in [(CREATESTRUCT_PRES_PARAMS, self.pres_params_wide), (CREATESTRUCT_CTL_DATA, self.ctl_data_wide),
                               (CREATESTRUCT_TEXT, self.text_wide), (CREATESTRUCT_CLASS, self.class_wide)] {
            if whole == 0 { continue; }
            let at = field + CREATESTRUCT_PTRS.iter().filter(|&&p| p < field).count();
            words[at] = whole as u32;
            words[at + 1] = (whole >> 32) as u32;
        }
        words
    }
}

/// Where a `WNDPARAMS`'s members lie (`<os2/pm.h>`, packed at 2): in a
/// 32-bit program, or in a WE program, whose `pszText`, `pPresParams` and
/// `pCtlData` take 8 bytes (round thirteen W3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WndParamsLayout {
    pub size: u32,
    pub cch_text: u32,
    pub psz_text: u32,
    pub cb_pres_params: u32,
    pub cb_ctl_data: u32,
    /// The pointers take 8 bytes.
    pub wide: bool,
}

/// A 32-bit program's `WNDPARAMS`: seven words.
pub const WNDPARAMS_32: WndParamsLayout =
    WndParamsLayout { size: 28, cch_text: 4, psz_text: 8, cb_pres_params: 12, cb_ctl_data: 20, wide: false };
/// A WE program's `WNDPARAMS`: 40 bytes.
pub const WNDPARAMS_WE: WndParamsLayout =
    WndParamsLayout { size: 40, cch_text: 4, psz_text: 8, cb_pres_params: 16, cb_ctl_data: 28, wide: true };

impl WndParamsLayout {
    /// The block's bytes: `fsStatus`, `cchText` and `pszText` (`psz`, a WE
    /// program's own address), the rest 0.
    pub fn block(&self, status: u32, cch: u32, psz: u64) -> Vec<u8> {
        let mut b = vec![0u8; self.size as usize];
        b[0..4].copy_from_slice(&status.to_le_bytes());
        b[self.cch_text as usize..][..4].copy_from_slice(&cch.to_le_bytes());
        let at = self.psz_text as usize;
        if self.wide { b[at..at + 8].copy_from_slice(&psz.to_le_bytes()) } else { b[at..at + 4].copy_from_slice(&(psz as u32).to_le_bytes()) }
        b
    }
}

/// `MAXNAMEL` (`<pmwin.h>`): longest switch-list title.
pub const MAXNAMEL: usize = 60;
/// Bytes of `SWCNTRL.szSwtitle` (`MAXNAMEL + 4`).
const SWTITLE_BYTES: usize = MAXNAMEL + 4;
// SWCNTRL field offsets (<pmwin.h>, every field 4 bytes but the title).
const SWC_HWND: usize = 0;
const SWC_HWND_ICON: usize = 4;
const SWC_HPROG: usize = 8;
const SWC_PROCESS: usize = 12;
const SWC_SESSION: usize = 16;
const SWC_VISIBILITY: usize = 20;
const SWC_JUMP: usize = 24;
pub(crate) const SWC_TITLE: usize = 28;
pub(crate) const SWC_PROG_TYPE: usize = SWC_TITLE + SWTITLE_BYTES;
/// `sizeof(SWCNTRL)`.
pub const SWCNTRL_SIZE: usize = SWC_PROG_TYPE + 4;

/// An `SWCNTRL`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwControl {
    pub hwnd: u32,
    pub hwnd_icon: u32,
    pub hprog: u32,
    pub process: u32,
    pub session: u32,
    pub visibility: u32,
    pub jump: u32,
    /// Title bytes in the program's codepage, at most `MAXNAMEL`.
    pub title: Vec<u8>,
    pub prog_type: u32,
}

pub(crate) fn field(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl SwControl {
    /// From the bytes of an `SWCNTRL`; the title ends at its first NUL and
    /// is cut to `MAXNAMEL` bytes.
    pub fn from_bytes(b: &[u8; SWCNTRL_SIZE]) -> SwControl {
        let raw = &b[SWC_TITLE..SWC_TITLE + SWTITLE_BYTES];
        let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len()).min(MAXNAMEL);
        SwControl {
            hwnd: field(b, SWC_HWND),
            hwnd_icon: field(b, SWC_HWND_ICON),
            hprog: field(b, SWC_HPROG),
            process: field(b, SWC_PROCESS),
            session: field(b, SWC_SESSION),
            visibility: field(b, SWC_VISIBILITY),
            jump: field(b, SWC_JUMP),
            title: raw[..len].to_vec(),
            prog_type: field(b, SWC_PROG_TYPE),
        }
    }

    /// The bytes of an `SWCNTRL` (title NUL-padded).
    pub fn to_bytes(&self) -> [u8; SWCNTRL_SIZE] {
        let mut b = [0u8; SWCNTRL_SIZE];
        for (at, v) in [(SWC_HWND, self.hwnd), (SWC_HWND_ICON, self.hwnd_icon), (SWC_HPROG, self.hprog),
                        (SWC_PROCESS, self.process), (SWC_SESSION, self.session),
                        (SWC_VISIBILITY, self.visibility), (SWC_JUMP, self.jump),
                        (SWC_PROG_TYPE, self.prog_type)] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let n = self.title.len().min(MAXNAMEL);
        b[SWC_TITLE..SWC_TITLE + n].copy_from_slice(&self.title[..n]);
        b
    }
}

/// Elements of a `MATRIXLF`.
pub const MATRIX_ELEMENTS: usize = 9;
/// `<pmerr.h>`: a count of matrix elements out of range, and an element
/// that cannot be (elements 3, 6, 9 must be 0, 0, 1).
pub const PMERR_INV_LENGTH_OR_COUNT: u32 = 0x2092;
pub const PMERR_INV_MATRIX_ELEMENT: u32 = 0x209B;

/// The first `elements.len()` elements of a `MATRIXLF` over the identity
/// matrix's: the six that carry meaning (m11, m12, m21, m22, m31, m32),
/// or the `PMERR_*` (GPI Reference).
pub fn matrix_elements(elements: &[i32]) -> Result<[i32; 6], u32> {
    let mut all = [65536, 0, 0, 0, 65536, 0, 0, 0, 1];
    if elements.len() > MATRIX_ELEMENTS { return Err(PMERR_INV_LENGTH_OR_COUNT); }
    all[..elements.len()].copy_from_slice(elements);
    if all[2] != 0 || all[5] != 0 || all[8] != 1 { return Err(PMERR_INV_MATRIX_ELEMENT); }
    Ok([all[0], all[1], all[3], all[4], all[6], all[7]])
}

/// `DRAGINFO` field offsets and size (`<pmstddlg.h>`).
pub const DI_CB_DRAGINFO: u32 = 0;
pub const DI_CB_DRAGITEM: u32 = 4;
pub const DI_OPERATION: u32 = 6;
pub const DI_HWND_SOURCE: u32 = 8;
pub const DI_X_DROP: u32 = 12;
pub const DI_Y_DROP: u32 = 14;
pub const DI_CDITEM: u32 = 16;
pub const DRAGINFO_SIZE: u32 = 20;
/// `DRAGITEM` field offsets and size.
pub const DIT_HWND_ITEM: u32 = 0;
pub const DIT_ITEM_ID: u32 = 4;
pub const DIT_TYPE: u32 = 8;
pub const DIT_RMF: u32 = 12;
pub const DIT_CONTAINER: u32 = 16;
pub const DIT_SOURCE: u32 = 20;
pub const DIT_TARGET: u32 = 24;
pub const DIT_CX_OFFSET: u32 = 28;
pub const DIT_CY_OFFSET: u32 = 30;
pub const DIT_FS_CONTROL: u32 = 32;
pub const DIT_FS_SUPPORTED_OPS: u32 = 34;
pub const DRAGITEM_SIZE: u32 = 36;
/// Most items a `DRAGINFO` holds (Warpine's bound).
pub const MAX_DRAG_ITEMS: u32 = 4096;

fn u16_at(b: &[u8], at: u32) -> u16 {
    let at = at as usize;
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: u32) -> u32 {
    let at = at as usize;
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A `DRAGINFO`'s header (its items follow it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragInfoHeader {
    pub cb_draginfo: u32,
    pub cb_dragitem: u16,
    pub operation: u16,
    pub hwnd_source: u32,
    pub x_drop: i16,
    pub y_drop: i16,
    /// `USHORT cditem`: the 16 bits after it are `usReserved`, not part
    /// of the count.
    pub cditem: u16,
    pub reserved: u16,
}

impl DragInfoHeader {
    pub fn from_bytes(b: &[u8; DRAGINFO_SIZE as usize]) -> DragInfoHeader {
        DragInfoHeader {
            cb_draginfo: u32_at(b, DI_CB_DRAGINFO),
            cb_dragitem: u16_at(b, DI_CB_DRAGITEM),
            operation: u16_at(b, DI_OPERATION),
            hwnd_source: u32_at(b, DI_HWND_SOURCE),
            x_drop: u16_at(b, DI_X_DROP) as i16,
            y_drop: u16_at(b, DI_Y_DROP) as i16,
            cditem: u16_at(b, DI_CDITEM),
            reserved: u16_at(b, DI_CDITEM + 2),
        }
    }

    pub fn to_bytes(&self) -> [u8; DRAGINFO_SIZE as usize] {
        let mut b = [0u8; DRAGINFO_SIZE as usize];
        let mut put = |at: u32, v: &[u8]| b[at as usize..at as usize + v.len()].copy_from_slice(v);
        put(DI_CB_DRAGINFO, &self.cb_draginfo.to_le_bytes());
        put(DI_CB_DRAGITEM, &self.cb_dragitem.to_le_bytes());
        put(DI_OPERATION, &self.operation.to_le_bytes());
        put(DI_HWND_SOURCE, &self.hwnd_source.to_le_bytes());
        put(DI_X_DROP, &self.x_drop.to_le_bytes());
        put(DI_Y_DROP, &self.y_drop.to_le_bytes());
        put(DI_CDITEM, &self.cditem.to_le_bytes());
        put(DI_CDITEM + 2, &self.reserved.to_le_bytes());
        b
    }

    /// The items a block of `block` bytes holding this header may be read
    /// as: 1 to `MAX_DRAG_ITEMS`, all of them inside the block; `None`
    /// otherwise.
    pub fn items_within(&self, block: u32) -> Option<u32> {
        let n = u32::from(self.cditem);
        let need = DRAGITEM_SIZE.checked_mul(n)?.checked_add(DRAGINFO_SIZE)?;
        (n != 0 && n <= MAX_DRAG_ITEMS && need <= block).then_some(n)
    }
}

/// A `DRAGITEM`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragItem {
    pub hwnd_item: u32,
    pub item_id: u32,
    pub hstr_type: u32,
    pub hstr_rmf: u32,
    pub hstr_container: u32,
    pub hstr_source: u32,
    pub hstr_target: u32,
    pub cx_offset: i16,
    pub cy_offset: i16,
    pub fs_control: u16,
    pub fs_supported_ops: u16,
}

impl DragItem {
    pub fn from_bytes(b: &[u8; DRAGITEM_SIZE as usize]) -> DragItem {
        DragItem {
            hwnd_item: u32_at(b, DIT_HWND_ITEM),
            item_id: u32_at(b, DIT_ITEM_ID),
            hstr_type: u32_at(b, DIT_TYPE),
            hstr_rmf: u32_at(b, DIT_RMF),
            hstr_container: u32_at(b, DIT_CONTAINER),
            hstr_source: u32_at(b, DIT_SOURCE),
            hstr_target: u32_at(b, DIT_TARGET),
            cx_offset: u16_at(b, DIT_CX_OFFSET) as i16,
            cy_offset: u16_at(b, DIT_CY_OFFSET) as i16,
            fs_control: u16_at(b, DIT_FS_CONTROL),
            fs_supported_ops: u16_at(b, DIT_FS_SUPPORTED_OPS),
        }
    }

    pub fn to_bytes(&self) -> [u8; DRAGITEM_SIZE as usize] {
        let mut b = [0u8; DRAGITEM_SIZE as usize];
        let mut put = |at: u32, v: &[u8]| b[at as usize..at as usize + v.len()].copy_from_slice(v);
        for (at, v) in [(DIT_HWND_ITEM, self.hwnd_item), (DIT_ITEM_ID, self.item_id), (DIT_TYPE, self.hstr_type),
                        (DIT_RMF, self.hstr_rmf), (DIT_CONTAINER, self.hstr_container),
                        (DIT_SOURCE, self.hstr_source), (DIT_TARGET, self.hstr_target)] {
            put(at, &v.to_le_bytes());
        }
        put(DIT_CX_OFFSET, &self.cx_offset.to_le_bytes());
        put(DIT_CY_OFFSET, &self.cy_offset.to_le_bytes());
        put(DIT_FS_CONTROL, &self.fs_control.to_le_bytes());
        put(DIT_FS_SUPPORTED_OPS, &self.fs_supported_ops.to_le_bytes());
        b
    }
}

/// Why a chain of a program's structures was refused ([`walk_chain`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainError {
    /// No items, or more than the bound.
    Count,
    /// A NULL link before the count was reached.
    Null,
    /// A structure that cannot be read.
    Unreadable,
    /// A structure met twice: the chain loops.
    Cycle,
    /// A structure whose `cb` is below its kind's size.
    Short,
}

/// The addresses of the `n` structures of a chain starting at `first`,
/// each one's `cb` (its first word) at least `min_cb`, the next found at
/// offset `next` of each (`preccNextRecord`, `pNextFieldInfo`); `read_u32`
/// reads a word of the program's memory, `read_link` a link there (4 bytes,
/// or a WE program's 8, lowered; `None` for one that cannot be). At most
/// `max` items; a NULL link, a structure met twice or one cut short refuse
/// the whole chain. The last structure's link is not read (only the `n`
/// named are followed).
pub fn walk_chain(read_u32: impl Fn(u32) -> Option<u32>, read_link: impl Fn(u32) -> Option<u32>,
                  first: u32, n: u32, next: u32, min_cb: u32, max: usize)
    -> Result<Vec<u32>, ChainError> {
    if n == 0 || n as usize > max { return Err(ChainError::Count); }
    let mut out = Vec::with_capacity(n as usize);
    let mut seen = std::collections::HashSet::with_capacity(n as usize);
    let mut at = first;
    for k in 0..n {
        if at == 0 { return Err(ChainError::Null); }
        if !seen.insert(at) { return Err(ChainError::Cycle); }
        let cb = read_u32(at).ok_or(ChainError::Unreadable)?;
        if cb < min_cb { return Err(ChainError::Short); }
        out.push(at);
        if k + 1 < n {
            at = read_link(at.checked_add(next).ok_or(ChainError::Unreadable)?).ok_or(ChainError::Unreadable)?;
        }
    }
    Ok(out)
}

/// The pointer words of the container's structures, as indexes of their
/// 32-bit words (`<pmstddlg.h>`, Open Watcom's layouts; the 64-bit ones
/// those of `crates/warpine-os2-sys`'s generated assertions).
pub mod cnr {
    /// `RECORDCORE`: `preccNextRecord`, `pszIcon`, `pTreeItemDesc`,
    /// `pszText`, `pszName`, `pszTree` (a `MINIRECORDCORE` is its first
    /// seven words).
    pub const RECORDCORE: &[usize] = &[4, 5, 10, 11, 12, 13];
    /// `FIELDINFO`: `pTitleData`, `pUserData`, `pNextFieldInfo`.
    pub const FIELDINFO: &[usize] = &[3, 5, 6];
    /// `CNRINFO`: `pSortRecord`, `pFieldInfoLast`, `pFieldInfoObject`,
    /// `pszCnrTitle`.
    pub const CNRINFO: &[usize] = &[1, 2, 3, 4];
    /// `RECORDINSERT`: `pRecordOrder`, `pRecordParent`.
    pub const RECORDINSERT: &[usize] = &[1, 2];
    /// `FIELDINFOINSERT`: `pFieldInfoOrder`.
    pub const FIELDINFOINSERT: &[usize] = &[1];
    /// `SEARCHSTRING`: `pszSearch`.
    pub const SEARCHSTRING: &[usize] = &[1];
    /// `QUERYRECORDRECT`: `pRecord`.
    pub const QUERYRECORDRECT: &[usize] = &[1];
    /// `CNREDITDATA`: `pRecord`, `pFieldInfo`, `ppszText`.
    pub const CNREDITDATA: &[usize] = &[2, 3, 4];
    /// `CNRDRAWITEMINFO`, `CNRDRAGINFO`, `CNRLAZYDRAGINFO`: their first two
    /// words.
    pub const TWO_POINTERS: &[usize] = &[0, 1];
    /// `CNRDRAGINIT`, `NOTIFYRECORDEMPHASIS`: `pRecord`.
    pub const SECOND_POINTER: &[usize] = &[1];
    /// `VSDRAGINFO` (the value set's): `pDragInfo`.
    pub const FIRST_POINTER: &[usize] = &[0];
    /// `NOTIFYRECORDENTER`: `pRecord`.
    pub const NOTIFYRECORDENTER: &[usize] = &[2];
    /// `TREEMOVE`: `preccMove`, `preccNewParent`, `pRecordOrder`.
    pub const TREEMOVE: &[usize] = &[0, 1, 2];
    /// `GRIDINFO`: `pGrid`.
    pub const GRIDINFO: &[usize] = &[4];
    /// No pointers (`NOTIFYSCROLL`, `NOTIFYDELTA`, `QUERYRECFROMRECT`).
    pub const NONE: &[usize] = &[];
}

/// Where the field at 32-bit offset `off32` of a structure whose pointer
/// words are `ptrs` lies at a WE program's width (`we`): after each
/// pointer word before it, 4 bytes more.
pub fn wide_offset(off32: u32, ptrs: &[usize], we: bool) -> u32 {
    if !we { return off32; }
    let before = ptrs.iter().filter(|&&p| (p as u64) * 4 < u64::from(off32)).count() as u32;
    off32.saturating_add(4 * before)
}

/// The words of a structure laid out at a WE program's width: each pointer
/// word (`ptrs`) as two, its value raised (`raise`) into the program's
/// address space.
pub fn widen_words(words: &[u32], ptrs: &[usize], raise: impl Fn(u32) -> u64) -> Vec<u32> {
    let mut out = Vec::with_capacity(words.len() + ptrs.len());
    for (i, &w) in words.iter().enumerate() {
        if ptrs.contains(&i) {
            let v = if w == 0 { 0 } else { raise(w) };
            out.extend([v as u32, (v >> 32) as u32]);
        } else {
            out.push(w);
        }
    }
    out
}

/// The `n` 32-bit words of a structure read at a WE program's width
/// (`wide`, at least `n` plus its pointer words long): each pointer word
/// `lower`ed to the address Warpine reads; `None` when one cannot be or
/// the words are too few.
pub fn narrow_words(wide: &[u32], n: usize, ptrs: &[usize], lower: impl Fn(u64) -> Option<u32>) -> Option<Vec<u32>> {
    let mut out = Vec::with_capacity(n);
    let mut j = 0usize;
    for i in 0..n {
        if ptrs.contains(&i) {
            let v = u64::from(*wide.get(j)?) | (u64::from(*wide.get(j + 1)?) << 32);
            out.push(if v == 0 { 0 } else { lower(v)? });
            j += 2;
        } else {
            out.push(*wide.get(j)?);
            j += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    /// Round thirteen W3: a WE program's CREATESTRUCT and WNDPARAMS at the
    /// offsets `crates/warpine-os2-sys`'s bindings assert for x86-64
    /// (generated from `<os2/pm.h>` by clang): CREATESTRUCT 68 bytes, its
    /// pointers at 0, 8, 48, 56, `hwndParent` at 64; WNDPARAMS 40, its
    /// pointers at 8, 20, 32.
    #[test]
    fn a_we_program_s_createstruct_and_wndparams_are_laid_out_at_64_bits() {
        let cs = CreateStruct { pres_params: 0, ctl_data: 0x5000, id: 7, insert_behind: 3, owner: 4,
                                cy: 20, cx: 30, y: 2, x: 1, style: 0x8000_0000, text: 0x6000, class: 0xFFFF_0003, parent: 9, ..Default::default() };
        let w = cs.words_we(|v| u64::from(v) + 0x1_0000_0000);
        assert_eq!(w.len() * 4, CREATESTRUCT_WE_SIZE);
        assert_eq!(CREATESTRUCT_WE_SIZE, 68);
        let at = |off: usize| w[off / 4];
        let at64 = |off: usize| u64::from(at(off)) | (u64::from(at(off + 4)) << 32);
        assert_eq!(at64(0), 0, "NULL stays NULL");
        assert_eq!(at64(8), 0x1_0000_5000, "pCtlData raised");
        assert_eq!((at(16), at(20), at(24)), (7, 3, 4), "id, hwndInsertBehind, hwndOwner");
        assert_eq!((at(28), at(32), at(36), at(40), at(44)), (20, 30, 2, 1, 0x8000_0000));
        assert_eq!((at64(48), at64(56)), (0x1_0000_6000, 0x1_0000_0003 + 0xFFFF_0000));
        assert_eq!(at(64), 9, "hwndParent");
        // A string where no 32-bit address reaches (ADR-0213 stage 5a) is
        // given back whole, the others as before.
        let wide = CreateStruct { text_wide: 0x80_0000_1000, class_wide: 0x80_0000_2000, ..cs }.words_we(|v| u64::from(v) + 0x1_0000_0000);
        // The presentation parameters and the control data likewise
        // (round twenty-nine): the first two pointers.
        let far = CreateStruct { pres_params_wide: 0x80_0000_3000, ctl_data_wide: 0x80_0000_4004, ..cs }.words_we(u64::from);
        assert_eq!(far[..4], [0x3000, 0x80, 0x4004, 0x80]);
        let wide64 = |off: usize| u64::from(wide[off / 4]) | (u64::from(wide[off / 4 + 1]) << 32);
        assert_eq!((wide64(48), wide64(56)), (0x80_0000_1000, 0x80_0000_2000));
        assert_eq!((wide64(8), wide[64 / 4]), (0x1_0000_5000, 9));

        let b = WNDPARAMS_WE.block(crate::loader::constants::WPM_TEXT, 5, 0x1_2345_6789);
        assert_eq!(b.len(), 40);
        assert_eq!(&b[4..8], &5u32.to_le_bytes());
        assert_eq!(&b[8..16], &0x1_2345_6789u64.to_le_bytes());
        assert_eq!((WNDPARAMS_WE.cb_pres_params, WNDPARAMS_WE.cb_ctl_data), (16, 28));
        let b = WNDPARAMS_32.block(crate::loader::constants::WPM_TEXT, 5, 0x6000);
        assert_eq!((b.len(), &b[8..12]), (28, &0x6000u32.to_le_bytes()[..]));
        assert_eq!((WNDPARAMS_32.cb_pres_params, WNDPARAMS_32.cb_ctl_data), (12, 20));
    }

    /// Round twelve P1: `CREATESTRUCT`'s words in `<pmwin.h>`'s order
    /// (the SDK's layout test holds the offsets to Open Watcom's).
    #[test]
    fn a_createstruct_is_laid_out_as_pmwin_h_has_it() {
        let cs = super::CreateStruct { pres_params: 1, ctl_data: 2, id: 3, insert_behind: 4, owner: 5, cy: -6, cx: 7, y: 8, x: -9,
                                       style: 10, text: 11, class: 0xFFFF_0003, parent: 13, ..Default::default() };
        assert_eq!(cs.words32(), [1, 2, 3, 4, 5, (-6i32) as u32, 7, 8, (-9i32) as u32, 10, 11, 0xFFFF_0003, 13]);
        assert_eq!(super::CREATESTRUCT_SIZE, cs.words32().len() * 4);
    }

    use super::*;

    /// The 64-bit offsets are those `crates/warpine-os2-sys` asserts for
    /// `x86_64` (round seven W3).
    #[test]
    fn the_containers_structures_widen_their_pointers_in_place() {
        let at = |off: u32, ptrs: &[usize]| wide_offset(off, ptrs, true);
        // RECORDCORE: pszIcon, hptrIcon, hbmMiniBitmap, pszText, pszTree, size.
        assert_eq!([at(20, cnr::RECORDCORE), at(24, cnr::RECORDCORE), at(36, cnr::RECORDCORE),
                    at(44, cnr::RECORDCORE), at(52, cnr::RECORDCORE), at(56, cnr::RECORDCORE)], [24, 32, 44, 56, 72, 80]);
        assert_eq!(at(28, cnr::RECORDCORE), 36, "a MINIRECORDCORE's size");
        // FIELDINFO: offStruct, pNextFieldInfo, cxWidth, size.
        assert_eq!([at(16, cnr::FIELDINFO), at(24, cnr::FIELDINFO), at(28, cnr::FIELDINFO), at(32, cnr::FIELDINFO)], [20, 32, 40, 44]);
        assert_eq!([at(20, cnr::CNRINFO), at(88, cnr::CNRINFO), at(92, cnr::CNRINFO)], [36, 104, 108]);
        assert_eq!([at(20, cnr::RECORDINSERT), at(24, cnr::RECORDINSERT)], [28, 32]);
        assert_eq!([at(12, cnr::FIELDINFOINSERT), at(16, cnr::SEARCHSTRING), at(12, cnr::QUERYRECORDRECT)], [16, 20, 16]);
        assert_eq!([at(16, cnr::CNREDITDATA), at(20, cnr::CNREDITDATA), at(28, cnr::CNREDITDATA)], [24, 32, 40]);
        assert_eq!([at(8, cnr::SECOND_POINTER), at(24, cnr::SECOND_POINTER)], [12, 28], "CNRDRAGINIT's x, size");
        assert_eq!([at(8, cnr::TWO_POINTERS), at(12, cnr::NOTIFYRECORDENTER), at(16, cnr::GRIDINFO), at(20, cnr::GRIDINFO)],
                   [16, 16, 16, 24]);
        assert_eq!(at(4, cnr::FIRST_POINTER), 8, "VSDRAGINFO's usRow");
        assert_eq!([at(4, cnr::TREEMOVE), at(8, cnr::TREEMOVE), at(12, cnr::TREEMOVE), at(16, cnr::TREEMOVE)], [8, 16, 24, 28]);
        assert_eq!(wide_offset(44, cnr::RECORDCORE, false), 44, "32-bit offsets unchanged");
    }

    #[test]
    fn widened_words_narrow_back() {
        let words = [40, 7, 0x2000, 0, 0x3000, 5, 6];
        let wide = widen_words(&words, cnr::CNREDITDATA, |v| u64::from(v) | 0x1_0000_0000);
        assert_eq!(wide, [40, 7, 0x2000, 1, 0, 0, 0x3000, 1, 5, 6], "NULL stays NULL");
        let lower = |v: u64| (v >> 32 == 1).then_some(v as u32);
        assert_eq!(narrow_words(&wide, 7, cnr::CNREDITDATA, lower), Some(words.to_vec()));
        assert_eq!(narrow_words(&wide, 7, cnr::CNREDITDATA, |_| None), None, "a pointer that does not lower");
        assert_eq!(narrow_words(&wide[..9], 7, cnr::CNREDITDATA, lower), None, "too few words");
    }

    #[test]
    fn switch_entries_round_trip_with_a_bounded_title() {
        let c = SwControl { hwnd: 1, hwnd_icon: 2, hprog: 3, process: 4, session: 5, visibility: 6, jump: 7,
                            title: b"Title".to_vec(), prog_type: 8 };
        assert_eq!(SwControl::from_bytes(&c.to_bytes()), c);
        let mut b = c.to_bytes();
        for x in &mut b[SWC_TITLE..SWC_TITLE + SWTITLE_BYTES] { *x = b'x'; }
        assert_eq!(SwControl::from_bytes(&b).title.len(), MAXNAMEL, "no NUL: cut at MAXNAMEL");
    }

    #[test]
    fn matrix_elements_keep_the_fixed_ones() {
        assert_eq!(matrix_elements(&[]), Ok([65536, 0, 0, 65536, 0, 0]));
        assert_eq!(matrix_elements(&[2, 3, 0, 4, 5, 0, 6, 7, 1]), Ok([2, 3, 4, 5, 6, 7]));
        assert_eq!(matrix_elements(&[2, 3, 9]), Err(PMERR_INV_MATRIX_ELEMENT));
        assert_eq!(matrix_elements(&[0; 10]), Err(PMERR_INV_LENGTH_OR_COUNT));
    }

    /// A DRAGINFO header: its count is the USHORT alone (the reserved word
    /// after it is not part of it), and its items must fit its block.
    #[test]
    fn a_draginfo_counts_only_the_items_its_block_holds() {
        let h = DragInfoHeader { cb_draginfo: 92, cb_dragitem: 36, operation: 1, hwnd_source: 0x8000_0010,
                                 x_drop: -3, y_drop: 7, cditem: 2, reserved: 0xFFFF };
        assert_eq!(DragInfoHeader::from_bytes(&h.to_bytes()), h, "round trip");
        assert_eq!(h.items_within(DRAGINFO_SIZE + 2 * DRAGITEM_SIZE), Some(2), "the reserved word is not counted");
        assert_eq!(h.items_within(DRAGINFO_SIZE + DRAGITEM_SIZE), None, "an item past the block");
        assert_eq!(DragInfoHeader { cditem: 0, ..h }.items_within(4096), None, "no items");
        assert_eq!(DragInfoHeader { cditem: u16::MAX, ..h }.items_within(u32::MAX), None, "past MAX_DRAG_ITEMS");
        let it = DragItem { hwnd_item: 1, item_id: 2, hstr_type: 3, hstr_rmf: 4, hstr_container: 5, hstr_source: 6,
                            hstr_target: 7, cx_offset: -8, cy_offset: 9, fs_control: 10, fs_supported_ops: 11 };
        assert_eq!(DragItem::from_bytes(&it.to_bytes()), it, "an item's round trip");
        assert_eq!(&it.to_bytes()[DIT_ITEM_ID as usize..DIT_ITEM_ID as usize + 4], &2u32.to_le_bytes());
    }

    /// A word reader over `mem` placed at address `base`.
    fn reader(mem: &[u8], base: u32) -> impl Fn(u32) -> Option<u32> + '_ {
        move |a: u32| {
            let o = a.checked_sub(base)? as usize;
            mem.get(o..o.checked_add(4)?).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        }
    }

    /// Three 16-byte structures, `cb` 16, each one's link at offset 8.
    fn chain_mem(links: [u32; 3]) -> Vec<u8> {
        let mut m = vec![0u8; 48];
        for (k, l) in links.iter().enumerate() {
            m[k * 16..k * 16 + 4].copy_from_slice(&16u32.to_le_bytes());
            m[k * 16 + 8..k * 16 + 12].copy_from_slice(&l.to_le_bytes());
        }
        m
    }

    /// Round six: a chain of a program's structures is followed bounded,
    /// a loop, a short structure, a NULL link or memory past the end
    /// refusing it whole.
    #[test]
    fn chains_are_followed_bounded_and_checked() {
        const B: u32 = 0x1000;
        let good = chain_mem([B + 16, B + 32, 0]);
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 3, 8, 16, 10), Ok(vec![B, B + 16, B + 32]));
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 2, 8, 16, 10), Ok(vec![B, B + 16]), "only n followed");
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 4, 8, 16, 10), Err(ChainError::Null), "the chain ends early");
        let looped = chain_mem([B + 16, B, 0]);
        assert_eq!(walk_chain(reader(&looped, B), reader(&looped, B), B, 3, 8, 16, 10), Err(ChainError::Cycle));
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 3, 8, 17, 10), Err(ChainError::Short), "cb below the size");
        let past = chain_mem([B + 16, B + 4096, 0]);
        assert_eq!(walk_chain(reader(&past, B), reader(&past, B), B, 3, 8, 16, 10), Err(ChainError::Unreadable), "past the memory");
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 1_000_000, 8, 16, 10), Err(ChainError::Count), "a huge count");
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), B, 0, 8, 16, 10), Err(ChainError::Count));
        assert_eq!(walk_chain(reader(&good, B), reader(&good, B), u32::MAX - 2, 2, 8, 16, 10), Err(ChainError::Unreadable), "no wrap");
        // Links read at 8 bytes (a WE program's): one that does not lower
        // refuses the chain.
        let link64 = |m: &[u8], hi: u32| { let m = m.to_vec(); move |a: u32| {
            let o = a.checked_sub(B)? as usize;
            let lo = u32::from_le_bytes(m.get(o..o + 4)?.try_into().ok()?);
            (hi == 0).then_some(lo)
        } };
        assert_eq!(walk_chain(reader(&good, B), link64(&good, 0), B, 3, 8, 16, 10), Ok(vec![B, B + 16, B + 32]));
        assert_eq!(walk_chain(reader(&good, B), link64(&good, 1), B, 3, 8, 16, 10), Err(ChainError::Unreadable));
    }

}
