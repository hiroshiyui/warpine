// SPDX-License-Identifier: GPL-3.0-or-later
//
// Applying an LX module's fixup records: each record's target resolved,
// each of its sources checked to lie in its object, and the bytes its
// source type asks for written there. The loader (`lx_loader.rs`) supplies
// what needs a running Warpine — imports, 16-bit selectors, guest memory —
// through `FixupHost`; the rest is here, without a `Loader`, so the fuzz
// target `lx_fixup` (`fuzz/`, ADR-0112) runs the same code on damaged
// modules.

use crate::lx::LxFile;
use crate::lx::header::FixupTarget;
use crate::lx::we;

/// A page of an LX object: 4 KB.
const LX_PAGE: u64 = 4096;
/// The end of the 32-bit address space: no source may reach past it.
const ADDRESS_SPACE_END: u64 = 1 << 32;

/// What applying fixups needs from the loader.
pub trait FixupHost {
    /// The address an import (`ExternalOrdinal` / `ExternalName`) resolves
    /// to: `Ok(None)` for one left as the linker wrote it, `Err` for one
    /// that fails the load.
    fn import(&self, lx: &LxFile, target: &FixupTarget) -> Result<Option<u32>, String>;
    /// A 16:16 pointer's offset and selector for `target` at `addr`.
    fn far16(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u16, u16);
    /// A 16:32 pointer's offset and selector for `target` at `addr`.
    fn far32(&self, lx: &LxFile, target: &FixupTarget, addr: u32) -> (u32, u16);
    /// Write `bytes` at guest address `at`; `false` when it cannot be.
    fn write(&self, at: u32, bytes: &[u8]) -> bool;
}

/// The bytes an LX fixup of source type `src_type` writes.
pub fn fixup_source_width(src_type: u8) -> u64 {
    match src_type {
        0x02 | 0x05 => 2,
        0x03 | 0x07 | 0x08 => 4,
        0x06 => 6,
        // Not written (`apply_fixups` warns); a byte for the bounds check.
        _ => 1,
    }
}

/// The internal target an LX entry-table ordinal names: its object and
/// offset, as a fixup of target type 3 (internal entry) reaches it. `None`
/// for an ordinal the entry table does not give (an empty or forwarder
/// slot, or none at all).
pub fn internal_entry_target(lx: &LxFile, entry_ordinal: u16) -> Option<FixupTarget> {
    let export = lx.exports.iter().find(|e| e.ordinal == u32::from(entry_ordinal))?;
    Some(FixupTarget::Internal { object_num: export.object_num, target_offset: export.offset })
}

/// Each import of `lx` once, in the order its fixups name them, but those
/// only 16-bit pointers reach (source types 2 and 3): these are 16-bit
/// calls, with their own answer.
pub fn imports(lx: &LxFile) -> Vec<&FixupTarget> {
    let mut seen = std::collections::HashSet::new();
    lx.fixup_records_by_page.iter().flatten()
        .filter(|r| !matches!(r.source_type & 0x0F, 0x02 | 0x03))
        .filter_map(|r| {
            let key = match r.target {
                FixupTarget::ExternalOrdinal { module_ordinal, proc_ordinal } => (module_ordinal, false, proc_ordinal),
                FixupTarget::ExternalName { module_ordinal, proc_name_offset } => (module_ordinal, true, proc_name_offset),
                FixupTarget::Internal { .. } | FixupTarget::InternalEntry { .. } => return None,
            };
            seen.insert(key).then_some(&r.target)
        }).collect()
}

/// Why a module's fixups cannot be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixupError {
    /// One names an object the module does not have.
    NoObject(u16),
    /// Another record the module cannot have.
    Damaged(String),
}

impl From<String> for FixupError {
    fn from(message: String) -> Self { FixupError::Damaged(message) }
}

impl std::fmt::Display for FixupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FixupError::NoObject(n) => write!(f, "a fixup names object {n}, which the module does not have"),
            FixupError::Damaged(message) => f.write_str(message),
        }
    }
}

/// What a fixup of WE source type `src_type` writes for a distance from FS
/// (version 2's, ADR-0248): `tls_start` is where the module's thread-local
/// block starts, from FS; `target` must lie in the block.
fn tls_distance(lx: &LxFile, target: &FixupTarget, tls_start: Option<i32>) -> Result<i64, FixupError> {
    let object = lx.we.map_or(0, |ext| ext.tls_object);
    match (target, tls_start) {
        (FixupTarget::Internal { object_num, target_offset }, Some(start)) if object != 0 && u32::from(*object_num) == object =>
            // The offset may lie before the block (`&a[-1]`): signed.
            Ok(i64::from(start) + i64::from(*target_offset as i32)),
        _ => Err("a thread-local fixup to what is no thread-local variable of the module".to_string().into()),
    }
}

/// Apply the fixups of `lx`, whose object `i` (from 0) lies at `bases[i]`,
/// and its thread-local block at `tls_start` from FS, if it has one.
/// A record naming an object, entry or import the module cannot have, or
/// a source outside its object, fails the load with a message.
pub fn apply_fixups(lx: &LxFile, bases: &[u32], tls_start: Option<i32>, host: &impl FixupHost) -> Result<(), FixupError> {
    for (obj_idx, obj) in lx.object_table.iter().enumerate() {
        let Some(&base) = bases.get(obj_idx) else { return Err(format!("object {} has no address", obj_idx + 1).into()) };
        let obj_page_start = (obj.page_map_index as usize).saturating_sub(1);
        for p in 0..obj.page_count as usize {
            let Some(records) = lx.fixup_records_by_page.get(obj_page_start.saturating_add(p)) else { break };
            for record in records {
                // An internal entry (target type 3) is the object and
                // offset its entry-table ordinal gives (code review
                // 2026-12-08: these were skipped, leaving the word as the
                // linker wrote it).
                let resolved;
                let target = match &record.target {
                    FixupTarget::InternalEntry { entry_ordinal } => {
                        resolved = internal_entry_target(lx, *entry_ordinal)
                            .ok_or_else(|| format!("a fixup names entry {entry_ordinal}, which the module does not have"))?;
                        &resolved
                    }
                    other => other,
                };
                let target_addr = match target {
                    FixupTarget::Internal { object_num, target_offset } => {
                        let Some(&object_base) = (*object_num as usize).checked_sub(1).and_then(|i| bases.get(i)) else {
                            return Err(FixupError::NoObject(*object_num));
                        };
                        object_base.wrapping_add(*target_offset)
                    }
                    FixupTarget::ExternalOrdinal { .. } | FixupTarget::ExternalName { .. } => {
                        match host.import(lx, target)? {
                            // An import with an additive value refers into the
                            // imported object (`Data.field` of imported data).
                            Some(at) => at.wrapping_add(record.additive.unwrap_or(0)),
                            None => continue,
                        }
                    }
                    FixupTarget::InternalEntry { .. } => unreachable!("resolved above"),
                };
                if target_addr == 0 { continue; }
                let object_end = u64::from(base) + u64::from(obj.size);
                let page_end = u64::from(base) + (p as u64 + 1) * LX_PAGE;
                for &off in &record.source_offsets {
                    let src_type = record.source_type & 0x0F;
                    // The source lies in its object: a fixup crossing into
                    // this page has a negative offset; one outside the
                    // object is a broken file (code review 2026-12-03: it
                    // wrote 64 KB away, or panicked), as is one past the
                    // address space (it would wrap to 0).
                    let source = i64::from(base) + (p as i64) * LX_PAGE as i64 + i64::from(off);
                    // A WE file adds the 64-bit offset (ADR-0179).
                    let width = lx.we.and_then(|_| we::source_width(src_type)).unwrap_or_else(|| fixup_source_width(src_type));
                    if source < i64::from(base) || source as u64 + width > object_end.max(page_end)
                        || source as u64 + width > ADDRESS_SPACE_END {
                        return Err(format!("a fixup at offset {off} of page {} lies outside object {}", p + 1, obj_idx + 1).into());
                    }
                    let at = source as u32;
                    let bytes: Vec<u8> = match src_type {
                        0x07 => target_addr.to_le_bytes().to_vec(),
                        we::SOURCE_OFFSET64 if lx.we.is_some() => u64::from(target_addr).to_le_bytes().to_vec(),
                        we::SOURCE_TPOFF32 if lx.we.is_some() => i32::try_from(tls_distance(lx, target, tls_start)?)
                            .map_err(|_| "a thread-local variable too far from FS".to_string())?.to_le_bytes().to_vec(),
                        we::SOURCE_TPOFF64 if lx.we.is_some() => tls_distance(lx, target, tls_start)?.to_le_bytes().to_vec(),
                        0x08 => target_addr.wrapping_sub(at).wrapping_sub(4).to_le_bytes().to_vec(),
                        0x02 | 0x03 => {
                            // A 16:16 pointer (0x03) or its selector alone
                            // (0x02), by what it reaches (ADR-0134 addendum).
                            let (offset16, selector) = host.far16(lx, target, target_addr);
                            if src_type == 0x03 {
                                [offset16.to_le_bytes(), selector.to_le_bytes()].concat()
                            } else {
                                selector.to_le_bytes().to_vec()
                            }
                        }
                        0x05 => (target_addr as u16).to_le_bytes().to_vec(),
                        0x06 => {
                            // A 16:32 pointer (ADR-0138).
                            let (offset, selector) = host.far32(lx, target, target_addr);
                            [&offset.to_le_bytes()[..], &selector.to_le_bytes()[..]].concat()
                        }
                        _ => {
                            log::warn!("Unhandled fixup source type 0x{src_type:02X} at 0x{at:08X}");
                            continue;
                        }
                    };
                    debug_assert_eq!(bytes.len() as u64, width);
                    if !host.write(at, &bytes) {
                        return Err(format!("a fixup at 0x{at:08X} cannot be written").into());
                    }
                }
            }
        }
    }
    Ok(())
}
