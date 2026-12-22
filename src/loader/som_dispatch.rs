// SPDX-License-Identifier: GPL-3.0-or-later
//
//! SOM dynamic dispatch (ADR-0126): `somApply`, `SOMObject`'s
//! `somDispatch` / `somClassDispatch` and the `somDispatchV` / `L` / `A`
//! forms, and the `somVaBuf_*` and `somvalist*Target` functions (SOM
//! Programming Reference).
//!
//! - **Apply stubs.** A method can be called from a va_list only through
//!   an apply stub, which knows its arguments and result. Warpine's are
//!   written by somidl, one per method: `stub(retVal, method, args)` reads
//!   the arguments (widened, as in a va_list) from `args`, calls `method`
//!   and stores the result at `retVal`. A class registers it through
//!   `somAddStaticMethod`'s `applyStub` as a `somApplyInfo` record
//!   (`SOM_APPLY_INFO_MAGIC`, then the stub); anything else there is not
//!   used, so a method without one (an IBM-built class's) is not applied
//!   and `somApply` returns FALSE, as the reference allows "in support of
//!   old class binaries".
//! - **Root methods** (Warpine's thunks) need no stub: their arguments
//!   are the registry's `argc` words, their result a word.
//! - **va_lists.** Compilers pass a `va_list` differently (GCC and clang:
//!   a pointer to the arguments; Open Watcom: a pointer to that pointer),
//!   so the kernel takes whichever form leads to the target object (or to
//!   a `somVaBuf`'s buffer).
//! - **WE programs** (ADR-0189) pass a System V `va_list` (a pointer to
//!   `gp_offset`, `fp_offset`, `overflow_arg_area`, `reg_save_area`):
//!   their apply stubs take it as it is and read it with `va_arg`, the
//!   kernel reads a root method's arguments from it ([`SysVArgs`]), and a
//!   `somVaBuf`'s `va_list` has every argument in its overflow area, in
//!   8-byte slots.
//! - **somDispatchD** returns a `double` in the FPU, which a host call
//!   cannot give: its method-table entry stays not implemented, and the
//!   SDK's `SOMObject_somDispatchD` / `_somDispatchD` (`som.h`) are guest
//!   code over `somDispatch`, whose apply stub stores the `double`
//!   (ADR-0126 addendum).

use super::constants::{MAGIC_API_BASE, SOM_BASE, SOM_ORDINALS};
use super::guest_ptr::GuestPtr;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::som::thunk;
use super::{ApiResult, Loader, MutexExt};

/// `somApplyInfo.magic`: "WAPS".
pub const SOM_APPLY_INFO_MAGIC: u32 = u32::from_le_bytes(*b"WAPS");
/// A `somVaBuf`'s magic: "WVAB".
const VA_BUF_MAGIC: u32 = u32::from_le_bytes(*b"WVAB");
/// A `somVaBuf`: magic, buffer, capacity, bytes used, owned by the kernel.
const VA_BUF_SIZE: u32 = 20;

/// The kernel's record of a `somVaBuf`'s buffer: what the program cannot
/// rewrite in the header (security audit 2026-11-25, code review
/// 2026-12-08: the header's capacity and "owned" words were trusted, so a
/// program could make `somVaBuf_destroy` free a block that was never the
/// kernel's somVaBuf, or another header's buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaBufRecord {
    /// The buffer's bytes.
    pub capacity: u32,
    /// The header that holds the buffer.
    pub header: u32,
    /// Whether `somVaBuf_create` allocated that header (freed with it).
    pub owned: bool,
}
/// First capacity of a buffer, and the largest one.
const VA_FIRST_CAPACITY: u32 = 64;
pub const MAX_VA_BUF: u32 = 64 * 1024;
/// The arguments of Warpine's calls into a WE program's code that are
/// its own pointers, lowered when they reached Warpine, given back raised
/// (`CallStep::hook_raised`; round nine W1: an object in `OBJ_ANY` memory
/// reached its methods at its pool address). An apply stub's retVal and
/// arguments; a dynamic method's stub's receiver, retVal and va_list; an
/// object's `somDispatch`'s receiver, method ID and va_list (its scratch
/// is Warpine's, below 4 GB).
const RAISED_APPLY_STUB: u8 = 0b101;
const RAISED_DYNAMIC_STUB: u8 = 0b1011;
const RAISED_DISPATCH: u8 = 0b1101;

/// The most argument words a root method takes through `somApply` (a
/// method with more is not applied: its later arguments would be lost);
/// within what one call-chain step passes.
const MAX_ROOT_ARGS: u32 = 6;
const _: () = assert!(MAX_ROOT_ARGS as usize <= super::pm_hook::MAX_CHAIN_ARGS);

/// The `TCKind`s, in the reference's order (`TypeCode_kind`; C numbers
/// them from 0). `somVaBuf_add` takes the scalar ones; TypeCodes use all
/// (ADR-0128).
pub mod tk {
    pub const NULL: u32 = 0;
    pub const VOID: u32 = 1;
    pub const SHORT: u32 = 2;
    pub const LONG: u32 = 3;
    pub const USHORT: u32 = 4;
    pub const ULONG: u32 = 5;
    pub const FLOAT: u32 = 6;
    pub const DOUBLE: u32 = 7;
    pub const BOOLEAN: u32 = 8;
    pub const CHAR: u32 = 9;
    pub const OCTET: u32 = 10;
    pub const ANY: u32 = 11;
    pub const TYPECODE: u32 = 12;
    pub const PRINCIPAL: u32 = 13;
    pub const OBJREF: u32 = 14;
    pub const STRUCT: u32 = 15;
    pub const UNION: u32 = 16;
    pub const ENUM: u32 = 17;
    pub const STRING: u32 = 18;
    pub const SEQUENCE: u32 = 19;
    pub const ARRAY: u32 = 20;
    pub const POINTER: u32 = 21;
    pub const SELF: u32 = 22;
    pub const FOREIGN: u32 = 23;
    /// The names C gives them (`TypeCode_print`).
    pub const NAMES: [&str; 24] = [
        "tk_null", "tk_void", "tk_short", "tk_long", "tk_ushort", "tk_ulong", "tk_float", "tk_double",
        "tk_boolean", "tk_char", "tk_octet", "tk_any", "tk_TypeCode", "tk_Principal", "tk_objref",
        "tk_struct", "tk_union", "tk_enum", "tk_string", "tk_sequence", "tk_array", "tk_pointer",
        "tk_self", "tk_foreign",
    ];
}

/// The widened bytes `somVaBuf_add` appends for an argument of `kind`
/// whose bytes start with `raw` (at least 8 bytes read); None for a kind
/// it does not take.
pub fn widen(kind: u32, raw: &[u8; 8]) -> Option<Vec<u8>> {
    let word = |v: u32| v.to_le_bytes().to_vec();
    Some(match kind {
        tk::SHORT => word(i16::from_le_bytes([raw[0], raw[1]]) as i32 as u32),
        tk::USHORT => word(u32::from(u16::from_le_bytes([raw[0], raw[1]]))),
        tk::CHAR => word(raw[0] as i8 as i32 as u32),
        tk::BOOLEAN | tk::OCTET => word(u32::from(raw[0])),
        tk::LONG | tk::ULONG | tk::ENUM | tk::STRING | tk::POINTER | tk::TYPECODE =>
            raw[..4].to_vec(),
        tk::FLOAT => f64::from(f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])).to_le_bytes().to_vec(),
        tk::DOUBLE => raw.to_vec(),
        _ => return None,
    })
}

/// The end of the general registers' part of a System V register save
/// area (six 8-byte registers), and of its vector part (eight 16-byte
/// ones): a `va_list`'s `gp_offset` / `fp_offset` at these has none left.
pub const VA_GP_END: u32 = 48;
pub const VA_FP_END: u32 = 176;
/// Bytes of a System V `va_list` (`__va_list_tag`).
pub const VA_LIST_SIZE: u32 = 24;

/// A WE program's `va_list` (the System V AMD64 psABI's `__va_list_tag`),
/// read without changing the program's own (ADR-0189): integer and
/// pointer arguments from the general registers' save area, then the
/// overflow area; `double`s from the vector registers' part.
pub struct SysVArgs<'a> {
    l: &'a Loader,
    gp: u32,
    fp: u32,
    /// The arguments past the registers, and the registers' save area,
    /// where the program has them (ADR-0213 stage 5d).
    overflow: GuestPtr,
    save: GuestPtr,
}

impl<'a> SysVArgs<'a> {
    /// The `va_list` at `ap`; None when it cannot be read or points
    /// outside the program's memory.
    pub fn new(l: &'a Loader, ap: u32) -> Option<Self> {
        if ap == 0 { return None; }
        let ap = l.som_at(ap);
        let gp = l.u32_at(ap, 0)?;
        let fp = l.u32_at(ap, 4)?;
        // Each where the program's memory is, or NULL (no save area).
        let place = |off: u64| {
            let p = GuestPtr::wide(l.read_at::<u64>(ap.checked_add(off)?)?);
            (p.is_null() || l.low_of(p).is_some() || l.ext_of(p).is_some()).then_some(p)
        };
        Some(SysVArgs { l, gp, fp, overflow: place(8)?, save: place(16)? })
    }

    /// Where the next integer or pointer argument lies.
    pub(crate) fn gp_place(&self) -> Option<GuestPtr> {
        if self.gp < VA_GP_END && !self.save.is_null() { self.save.checked_add(u64::from(self.gp)) } else { Some(self.overflow) }
    }

    /// The overflow area's next slot.
    fn next_overflow(&mut self) -> Option<GuestPtr> {
        let at = self.overflow;
        self.overflow = at.checked_add(8)?;
        Some(at)
    }

    /// The next integer or pointer argument (0 when it cannot be read).
    pub fn next_gp(&mut self) -> u64 {
        let at = if self.gp < VA_GP_END && !self.save.is_null() {
            let at = self.save.checked_add(u64::from(self.gp));
            self.gp += 8;
            at
        } else {
            self.next_overflow()
        };
        at.and_then(|at| self.l.read_at::<u64>(at)).unwrap_or(0)
    }

    /// The next argument as a guest address or 32-bit value: a pointer in
    /// the high window lowered, one into the reservation area its
    /// stand-in, else its low half.
    pub fn next_word(&mut self) -> u32 {
        let v = self.next_gp();
        self.l.som_lower(v)
    }

    /// The next `double`.
    pub fn next_fp(&mut self) -> f64 {
        let at = if self.fp < VA_FP_END && !self.save.is_null() {
            let at = self.save.checked_add(u64::from(self.fp));
            self.fp += 16;
            at
        } else {
            self.next_overflow()
        };
        f64::from_bits(at.and_then(|at| self.l.read_at::<u64>(at)).unwrap_or(0))
    }
}

impl super::som::FormatArgs for SysVArgs<'_> {
    fn int(&mut self, size: super::som::IntArg) -> (u64, u32) {
        let v = self.next_gp();
        (v, if size == super::som::IntArg::Int { 32 } else { 64 })
    }
    fn double(&mut self) -> f64 { self.next_fp() }
}

/// The widened 8-byte slot a WE program's `somVaBuf_add` appends for an
/// argument of `kind` whose bytes start with `raw` (ADR-0189: LP64's
/// `long` and pointers 8 bytes, as `va_arg` reads them from the overflow
/// area); None for a kind it does not take.
pub fn widen64(kind: u32, raw: &[u8; 8]) -> Option<Vec<u8>> {
    let slot = |v: u64| v.to_le_bytes().to_vec();
    Some(match kind {
        tk::SHORT => slot(i16::from_le_bytes([raw[0], raw[1]]) as i64 as u64),
        tk::USHORT => slot(u64::from(u16::from_le_bytes([raw[0], raw[1]]))),
        tk::CHAR => slot(raw[0] as i8 as i64 as u64),
        tk::BOOLEAN | tk::OCTET => slot(u64::from(raw[0])),
        tk::ENUM => slot(u64::from(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))),
        tk::LONG | tk::ULONG | tk::STRING | tk::POINTER | tk::TYPECODE | tk::DOUBLE => raw.to_vec(),
        tk::FLOAT => f64::from(f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]])).to_le_bytes().to_vec(),
        _ => return None,
    })
}

/// Of a va_list's two possible forms — `ap` pointing at the arguments, or
/// at a pointer to them — the one whose first argument `ok` accepts.
pub fn va_args(ap: u32, read: &dyn Fn(u32) -> Option<u32>, ok: &dyn Fn(u32, u32) -> bool) -> Option<u32> {
    if ap == 0 { return None; }
    if read(ap).is_some_and(|first| ok(ap, first)) { return Some(ap); }
    let inner = read(ap)?;
    (inner != 0 && read(inner).is_some_and(|first| ok(inner, first))).then_some(inner)
}

impl Loader {
    /// The arguments a va_list `ap` leads to, the first being a SOM object
    /// (`target`, when given, that one), or a `somVaBuf`'s buffer.
    fn som_va_args(&self, ap: u32, target: Option<u32>) -> Option<u32> {
        // A WE program's System V va_list: its first argument, the target.
        if self.is_we() {
            let first = SysVArgs::new(self, ap)?.next_word();
            let ok = match target { Some(t) => first == t, None => self.som_object_class(first).is_some() };
            return ok.then_some(ap);
        }
        let read = |at: u32| self.guest_word(at);
        let ok = |args: u32, first: u32| {
            if self.shared.som.lock_or_recover().va_buffers.contains_key(&args) { return true; }
            match target {
                Some(t) => first == t,
                None => self.som_object_class(first).is_some(),
            }
        };
        va_args(ap, &read, &ok)
    }

    /// Call `method` (token `token`) with the arguments at `args`, its
    /// result to `ret` (0: none wanted); then `then`. None when it cannot
    /// be applied (no apply stub, not a root method).
    fn som_apply_chain(&self, vcpu: u32, ret: u32, token: u32, method: u32, args: u32) -> Option<ApiResult> {
        let stub = self.shared.som.lock_or_recover().apply.get(&token).copied();
        if let Some(stub) = stub {
            return Some(self.som_apply_stub(vcpu, ret, stub, method, args));
        }
        // A root method: the thunk of a SOMObject, SOMClass or SOMClassMgr
        // method. Not any of this module's thunks: somApply's own, given
        // as its method, would apply itself without end, each level a
        // host frame (security audit 2026-11-25).
        let first = thunk(0);
        if method < first || method - first >= SOM_ORDINALS { return None; }
        let ord = method - (MAGIC_API_BASE as u32 + SOM_BASE);
        if !super::som::is_root_method(ord) { return None; }
        let entry = super::api_registry::find(SOM_BASE + ord)?;
        let argc = entry.argc as u32;
        if argc > MAX_ROOT_ARGS { return None; }
        // A WE program's arguments from its System V va_list (ADR-0189).
        let words = if self.is_we() {
            let mut va = SysVArgs::new(self, args)?;
            // A value too wide is not cut here either (round forty-one).
            let cut = |k: u32, v: u64| if super::we_exec::saturated(entry.module, entry.name, k as usize) {
                u32::try_from(v).unwrap_or(u32::MAX)
            } else {
                self.som_lower(v)
            };
            (0..argc).map(|k| cut(k, va.next_gp())).collect()
        } else {
            let bytes = self.guest_read_buffer(args, 4 * argc as usize)?;
            bytes.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
        };
        // The method is Warpine's own thunk: a WE program's pointers go
        // back through the call boundary as the program's addresses.
        let raised = if self.is_we() { super::we_exec::pointer_mask(entry.module, entry.name) } else { 0 };
        let step = CallStep::hook_raised(method, words, raised, false);
        Some(self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::SomStoreLast { at: ret })))
    }

    /// Apply `method` through apply stub `stub` (guest code somidl writes,
    /// ADR-0126): `stub(retVal, method, args)`; TRUE.
    fn som_apply_stub(&self, vcpu: u32, ret: u32, stub: u32, method: u32, args: u32) -> ApiResult {
        // The program's pointers it gets back as it gave them (round
        // nine W1): retVal and the arguments.
        let step = CallStep::hook_raised(stub, vec![ret, method, args], RAISED_APPLY_STUB, false);
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::Return(1)))
    }

    /// `somApply(objPtr, retVal, mdPtr, args)`: the method the
    /// `somMethodData` at `md` names (its token and procedure), applied to
    /// the arguments of `args` (objPtr first); FALSE when it cannot be.
    pub(crate) fn som_apply(&self, vcpu: u32, a: &[u32; 10]) -> ApiResult {
        let (obj, ret, md, ap) = (a[0], a[1], a[2], a[3]);
        let fail = ApiResult::Normal(0);
        if ret == 0 || md == 0 { return fail; }
        // somMethodData: id, type, descriptor, token, method, shared.
        let (Some(token), Some(method)) = (self.som_word_at(md, 3), self.som_word_at(md, 4)) else { return fail };
        let Some(args) = self.som_va_args(ap, Some(obj)) else { return fail };
        self.som_apply_chain(vcpu, ret, token, method, args).unwrap_or(fail)
    }

    /// `somDispatch(self, retValue, methodId, ap)` (`cls` 0) and
    /// `somClassDispatch(self, clsObj, retValue, methodId, ap)`: the method
    /// named `id` as `self`'s class (or `cls`) resolves it, applied to the
    /// arguments of `ap` (the target first). FALSE when the method is not
    /// found or cannot be applied.
    pub(crate) fn som_dispatch(&self, vcpu: u32, obj: u32, cls: u32, ret: u32, id: u32, ap: u32) -> ApiResult {
        let fail = ApiResult::Normal(0);
        let cls = if cls != 0 { cls } else { match self.som_object_class(obj) { Some(c) => c, None => return fail } };
        let Some(name) = self.som_method_name(id) else { return fail };
        // A static method; else a dynamic one (ADR-0126 addendum), applied
        // as the Reference has it: its apply stub (none: not dispatched)
        // gets the receiver, retValue, the procedure and the caller's own
        // va_list, which must lead to an object (its receiver first).
        let (resolved, dynamic) = {
            let rt = self.shared.som.lock_or_recover();
            (rt.token_of(cls, &name).and_then(|t| rt.class_method(cls, t).map(|m| (t, m))),
             rt.dynamic_method(cls, &name).map(|m| (m.proc, m.stub)))
        };
        if let Some((token, method)) = resolved {
            let Some(args) = self.som_va_args(ap, None) else { return fail };
            return self.som_apply_chain(vcpu, ret, token, method, args).unwrap_or(fail);
        }
        let Some((method, stub)) = dynamic.filter(|&(_, s)| s != 0) else { return fail };
        if self.som_va_args(ap, None).is_none() { return fail; }
        let step = CallStep::hook_raised(stub, vec![obj, ret, method, ap], RAISED_DYNAMIC_STUB, false);
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::Return(1)))
    }

    /// `somDispatchV` / `L` / `A(self, methodId, descriptor, ap)`: the
    /// object's own `somDispatch` (an override too), its result returned
    /// (V: none).
    pub(crate) fn som_dispatch_x(&self, vcpu: u32, a: &[u32; 10], value: bool) -> ApiResult {
        let (obj, id, ap) = (a[0], a[1], a[3]);
        let Some(cls) = self.som_object_class(obj) else { return ApiResult::Normal(0) };
        let dispatch = {
            let rt = self.shared.som.lock_or_recover();
            rt.token_of(cls, "somDispatch").and_then(|t| rt.class_method(cls, t))
        };
        let Some(dispatch) = dispatch else { return ApiResult::Normal(0) };
        let scratch = if value { match self.som_scratch(8) { Some(s) => s, None => return ApiResult::Normal(0) } } else { 0 };
        let step = CallStep::hook_raised(dispatch, vec![obj, scratch, id, ap], RAISED_DISPATCH, false);
        let then = if value { ChainThen::SomReturnScratch { at: scratch } } else { ChainThen::Return(0) };
        self.start_chain(CallChain::new(vcpu, vec![step], false, then))
    }

    /// The end of a root method's apply: its result word to `at`; TRUE.
    /// A WE program's is the method's whole 64-bit result (`wide`): a
    /// pointer past 4 GB, a negative `long`.
    pub(crate) fn som_store_last(&self, at: u32, last: u32, wide: u64) -> u32 {
        if at != 0 {
            let _ = if self.is_we() { self.write_at::<u64>(self.som_at(at), wide) } else { self.set_som_word(at, last) };
        }
        1
    }

    /// The end of `somDispatchL` / `A`: the word at `at`, which is freed.
    pub(crate) fn som_return_scratch(&self, at: u32) -> u32 {
        let v = self.som_word(at).unwrap_or(0);
        self.som_release(at);
        v
    }

    // ── somVaBuf ─────────────────────────────────────────────────────────

    /// `somVaBuf_create(vb, size)`: `vb` when it is given and `size` holds
    /// a somVaBuf, else a new one; NULL when there is no memory.
    pub(crate) fn som_va_buf_create(&self, vb: u32, size: u32) -> u32 {
        let (vb, owned) = if vb != 0 && size >= VA_BUF_SIZE { (vb, 0) } else {
            match self.som_scratch(VA_BUF_SIZE) { Some(v) => (v, 1), None => return 0 }
        };
        let Some(buf) = self.som_scratch(VA_FIRST_CAPACITY) else {
            if owned != 0 { self.som_release(vb); }
            return 0;
        };
        let record = VaBufRecord { capacity: VA_FIRST_CAPACITY, header: vb, owned: owned != 0 };
        self.shared.som.lock_or_recover().va_buffers.insert(buf, record);
        for (i, w) in [VA_BUF_MAGIC, buf, VA_FIRST_CAPACITY, 0, owned].into_iter().enumerate() {
            if self.som_off(vb, 4 * i as u32).and_then(|at| self.write_at::<u32>(at, w)).is_none() {
                self.shared.som.lock_or_recover().va_buffers.remove(&buf);
                self.som_release(buf);
                if owned != 0 { self.som_release(vb); }
                return 0;
            }
        }
        vb
    }

    /// A somVaBuf's words (buffer, capacity, used, owned), when `vb` is one.
    /// The capacity and whether the kernel owns the header are its own
    /// record of the buffer ([`VaBufRecord`]), not the header's, which the
    /// program can rewrite (security audit 2026-11-25: a larger capacity
    /// appended past the buffer; code review 2026-12-08: a set "owned" word
    /// freed the program's own memory); the buffer must be this header's.
    fn som_va_buf(&self, vb: u32) -> Option<[u32; 4]> {
        let w = |i: u32| self.read_at::<u32>(self.som_off(vb, 4 * i)?);
        if vb == 0 || w(0)? != VA_BUF_MAGIC { return None; }
        let (buf, used) = (w(1)?, w(3)?);
        let record = *self.shared.som.lock_or_recover().va_buffers.get(&buf)?;
        (record.header == vb && used <= record.capacity).then_some([buf, record.capacity, used, u32::from(record.owned)])
    }

    /// A word the program names, unless it lies in Warpine's protected
    /// memory (which the program cannot read itself).
    fn guest_word(&self, at: u32) -> Option<u32> {
        self.guest_read_buffer(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// `somVaBuf_add(vb, arg, type)`: the argument at `arg` of TCKind
    /// `type`, widened, appended; 1, or 0 for an unknown buffer or kind,
    /// or no room (unverified: the reference gives no codes).
    pub(crate) fn som_va_buf_add(&self, vb: u32, arg: u32, kind: u32) -> u32 {
        let Some([mut buf, mut cap, used, owned]) = self.som_va_buf(vb) else { return 0 };
        // The record's four words are written back: checked first (ADR-0193
        // rule 6), so a buffer is not grown and lost.
        if !self.som_off(vb, 4).is_some_and(|p| self.output_ok_at(p, 16)) { return 0; }
        let we = self.is_we();
        let len = match kind {
            tk::DOUBLE => 8,
            // LP64: a long and a pointer 8 bytes (ADR-0189).
            tk::LONG | tk::ULONG | tk::STRING | tk::POINTER | tk::TYPECODE if we => 8,
            tk::SHORT | tk::USHORT => 2,
            tk::CHAR | tk::BOOLEAN | tk::OCTET => 1,
            _ => 4,
        };
        let bytes = self.read_bytes_at(self.som_at(arg), len);
        let Some(bytes) = bytes else { return 0 };
        let mut raw = [0u8; 8];
        raw[..bytes.len()].copy_from_slice(&bytes);
        let Some(value) = (if we { widen64(kind, &raw) } else { widen(kind, &raw) }) else { return 0 };
        let need = used + value.len() as u32;
        if need > MAX_VA_BUF { return 0; }
        if need > cap {
            let new_cap = (cap * 2).max(need).min(MAX_VA_BUF);
            let Some(grown) = self.som_scratch(new_cap) else { return 0 };
            // Warpine's own scratch block, just taken.
            if let Some(old) = self.guest_read_bytes(buf, used as usize) { self.write_out_bytes(grown, &old); }
            {
                let mut rt = self.shared.som.lock_or_recover();
                if let Some(record) = rt.va_buffers.remove(&buf) {
                    rt.va_buffers.insert(grown, VaBufRecord { capacity: new_cap, ..record });
                }
            }
            self.som_release(buf);
            (buf, cap) = (grown, new_cap);
        }
        if self.guest_write_bytes(buf.wrapping_add(used), &value).is_none() { return 0; }
        for (i, w) in [buf, cap, need, owned].into_iter().enumerate() {
            // Checked writable above; a page taken meanwhile loses a word.
            if self.som_off(vb, 4 + 4 * i as u32).and_then(|at| self.write_at::<u32>(at, w)).is_none() {
                log::debug!("  somVaBuf_add: the somVaBuf is no longer writable");
            }
        }
        1
    }

    /// `somVaBuf_get_valist(vb, ap)`: `*ap` leads to the arguments (a
    /// va_list of either form: its first word is the pointer).
    pub(crate) fn som_va_buf_get_valist(&self, vb: u32, ap: u32) -> u32 {
        let Some([buf, ..]) = self.som_va_buf(vb) else { return 0 };
        // The whole va_list or nothing (it returns no error to tell).
        if self.is_we() {
            // A System V va_list whose arguments all lie in the overflow
            // area: no registers left (ADR-0189).
            let mut rec = Vec::with_capacity(24);
            rec.extend(VA_GP_END.to_le_bytes());
            rec.extend(VA_FP_END.to_le_bytes());
            rec.extend(self.we_raise(buf).to_le_bytes());
            rec.extend(0u64.to_le_bytes());
            if self.write_bytes_at(self.som_at(ap), &rec).is_none() { log::debug!("  somVaBuf_get_valist: va_list not writable"); }
        } else if self.guest_write::<u32>(ap, buf).is_none() {
            log::debug!("  somVaBuf_get_valist: va_list not writable");
        }
        0
    }

    /// `somVaBuf_destroy(vb)`: its buffer, and the somVaBuf itself when
    /// `somVaBuf_create` made it, freed.
    pub(crate) fn som_va_buf_destroy(&self, vb: u32) -> u32 {
        let Some([buf, _, _, owned]) = self.som_va_buf(vb) else { return 0 };
        self.shared.som.lock_or_recover().va_buffers.remove(&buf);
        self.som_release(buf);
        // Its buffer is gone; a record that cannot say so is the program's.
        if self.write_at::<u32>(self.som_at(vb), 0).is_none() { log::debug!("  somVaBuf_destroy: the somVaBuf is not writable"); }
        if owned != 0 { self.som_release(vb); }
        self.som_let_go(vb);
        0
    }

    /// `somvalistGetTarget(ap)` / `somvalistSetTarget(ap, val)`: the first
    /// word of the arguments.
    pub(crate) fn som_valist_target(&self, ap: u32, set: Option<u32>) -> u32 {
        let Some(args) = self.som_va_args(ap, None) else { return 0 };
        // A WE program's: the first integer argument's slot, 8 bytes.
        if self.is_we() {
            let Some(at) = SysVArgs::new(self, args).and_then(|va| va.gp_place()) else { return 0 };
            return match set {
                // somvalistSetTarget returns nothing.
                Some(v) => {
                    if self.write_at::<u64>(at, self.we_raise(v)).is_none() { log::debug!("  somvalistSetTarget: the va_list's slot is not writable"); }
                    0
                }
                None => self.read_at::<u64>(at).map_or(0, |v| self.som_lower(v)),
            };
        }
        match set {
            Some(v) => { self.write_out::<u32>(args, v); 0 }
            None => self.guest_word(args).unwrap_or(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WE program's System V va_list (ADR-0189): integers from the
    /// general registers' save area, then the overflow area; doubles from
    /// the vector part, then the overflow area; read without changing the
    /// program's own; and the first argument's place.
    #[test]
    fn a_system_v_va_list_is_read_register_area_first() {
        let l = Loader::new_mock();
        let (ap, save, overflow) = (0x3000u32, 0x3100u32, 0x3400u32);
        // One general register left (gp_offset 40) and one vector one
        // (fp_offset 160).
        l.guest_write::<u32>(ap, 40).unwrap();
        l.guest_write::<u32>(ap + 4, 160).unwrap();
        l.guest_write::<u64>(ap + 8, u64::from(overflow)).unwrap();
        l.guest_write::<u64>(ap + 16, u64::from(save)).unwrap();
        l.guest_write::<u64>(save + 40, 0x1234).unwrap();
        l.guest_write::<u64>(save + 160, 2.5f64.to_bits()).unwrap();
        l.guest_write::<u64>(overflow, u64::MAX).unwrap();
        l.guest_write::<u64>(overflow + 8, 0.5f64.to_bits()).unwrap();
        let mut va = SysVArgs::new(&l, ap).expect("a va_list");
        assert_eq!(va.gp_place(), Some(GuestPtr::wide(u64::from(save + 40))));
        assert_eq!((va.next_gp(), va.next_fp()), (0x1234, 2.5));
        assert_eq!(va.gp_place(), Some(GuestPtr::wide(u64::from(overflow))), "the registers spent");
        assert_eq!((va.next_word(), va.next_fp()), (u32::MAX, 0.5), "-1's low half, then a double");
        assert_eq!(l.guest_read::<u32>(ap), Some(40), "the program's va_list unchanged");
        // printf's arguments through it: a long is 64 bits.
        let mut va = SysVArgs::new(&l, ap).unwrap();
        let strs = |_: u64| Vec::new();
        l.guest_write::<u64>(save + 40, (-5i64) as u64).unwrap();
        assert_eq!(super::super::som::c_format(b"%ld %g", &mut va, &strs), b"-5 2.5");
        assert!(SysVArgs::new(&l, 0).is_none());
    }

    /// A WE program's somVaBuf slots are 8 bytes: LP64's long and pointers
    /// whole, smaller integers widened, a float as a double.
    #[test]
    fn a_we_programs_va_buf_slots_are_eight_bytes() {
        let raw = |b: &[u8]| { let mut r = [0u8; 8]; r[..b.len()].copy_from_slice(b); r };
        assert_eq!(widen64(tk::SHORT, &raw(&(-2i16).to_le_bytes())), Some((-2i64).to_le_bytes().to_vec()));
        assert_eq!(widen64(tk::LONG, &raw(&(-3i64).to_le_bytes())), Some((-3i64).to_le_bytes().to_vec()));
        assert_eq!(widen64(tk::POINTER, &raw(&0x1_0000_0040u64.to_le_bytes())), Some(0x1_0000_0040u64.to_le_bytes().to_vec()));
        assert_eq!(widen64(tk::FLOAT, &raw(&1.5f32.to_le_bytes())), Some(1.5f64.to_le_bytes().to_vec()));
        assert_eq!(widen64(tk::STRUCT, &raw(&[])), None);
    }

    #[test]
    fn arguments_are_widened_as_in_a_va_list() {
        let raw = |b: &[u8]| { let mut r = [0u8; 8]; r[..b.len()].copy_from_slice(b); r };
        assert_eq!(widen(tk::SHORT, &raw(&(-2i16).to_le_bytes())), Some((-2i32).to_le_bytes().to_vec()));
        assert_eq!(widen(tk::USHORT, &raw(&0xFFFEu16.to_le_bytes())), Some(0xFFFEu32.to_le_bytes().to_vec()));
        assert_eq!(widen(tk::CHAR, &raw(&[0xFF])), Some((-1i32).to_le_bytes().to_vec()), "char as signed");
        assert_eq!(widen(tk::OCTET, &raw(&[0xFF])), Some(255u32.to_le_bytes().to_vec()));
        assert_eq!(widen(tk::FLOAT, &raw(&1.5f32.to_le_bytes())), Some(1.5f64.to_le_bytes().to_vec()), "float as double");
        assert_eq!(widen(tk::DOUBLE, &raw(&2.25f64.to_le_bytes())).map(|v| v.len()), Some(8));
        assert_eq!(widen(tk::POINTER, &raw(&[1, 2, 3, 4])), Some(vec![1, 2, 3, 4]));
        assert_eq!(widen(15, &raw(&[])), None, "a struct is not taken");
    }

    /// somVaBuf_create / add / get_valist / destroy on the mock: widened
    /// arguments appended, the buffer grows, both va_list forms reach the
    /// target, and a destroyed buffer is no longer one.
    #[test]
    fn va_bufs_build_va_lists() {
        let l = Loader::new_mock();
        let at = 0x0020_0000u32;
        let vb = l.som_va_buf_create(0, 0);
        assert_ne!(vb, 0);
        l.guest_write::<u32>(at, 0xAB).unwrap();
        assert_eq!(l.som_va_buf_add(vb, at, tk::POINTER), 1);
        l.guest_write::<u16>(at, (-3i16) as u16).unwrap();
        assert_eq!(l.som_va_buf_add(vb, at, tk::SHORT), 1);
        l.guest_write::<f32>(at, 0.25).unwrap();
        assert_eq!(l.som_va_buf_add(vb, at, tk::FLOAT), 1);
        assert_eq!(l.som_va_buf_add(vb, at, 15), 0, "tk_struct is not taken");
        assert_eq!(l.som_va_buf_add(at, at, tk::LONG), 0, "not a somVaBuf");
        for _ in 0..20 { assert_eq!(l.som_va_buf_add(vb, at, tk::DOUBLE), 1, "it grows"); }
        let ap = at + 0x100;
        l.som_va_buf_get_valist(vb, ap);
        let args = l.guest_read::<u32>(ap).unwrap();
        assert_eq!(l.guest_read::<u32>(args), Some(0xAB));
        assert_eq!(l.guest_read::<i32>(args.wrapping_add(4)), Some(-3), "short widened");
        assert_eq!(l.guest_read::<f64>(args.wrapping_add(8)), Some(0.25), "float widened");
        assert_eq!(l.som_valist_target(args, None), 0xAB, "GCC's form");
        assert_eq!(l.som_valist_target(ap, None), 0xAB, "Open Watcom's form");
        l.som_valist_target(ap, Some(0xCD));
        assert_eq!(l.guest_read::<u32>(args), Some(0xCD));
        l.som_va_buf_destroy(vb);
        assert_eq!(l.som_va_buf_add(vb, at, tk::LONG), 0, "destroyed");
    }

    /// Hostile somVaBufs and arguments (security audit 2026-11-25): a
    /// header claiming more room than the buffer has, an argument in
    /// Warpine's protected memory, an mdPtr at the top of the address
    /// space, and a root method of more arguments than a call passes.
    #[test]
    fn hostile_va_bufs_and_arguments_are_refused() {
        let l = Loader::new_mock();
        let at = 0x0020_0000u32;
        let vb = l.som_va_buf_create(0, 0);
        l.guest_write::<u32>(vb.wrapping_add(8), 0x10000).unwrap(); // capacity
        l.guest_write::<u32>(vb.wrapping_add(12), 0x8000).unwrap(); // used, past the real buffer
        assert_eq!(l.som_va_buf_add(vb, at, tk::LONG), 0, "the kernel's capacity counts");
        l.guest_write::<u32>(vb.wrapping_add(12), 0).unwrap();
        let gdt = crate::loader::constants::SYSTEM_AREA_BASE;
        assert_eq!(l.som_va_buf_add(vb, gdt, tk::DOUBLE), 0, "protected memory is not read");
        assert!(matches!(l.som_apply(0, &[at, at, 0xFFFF_FFF8, at, 0, 0, 0, 0, 0, 0]), ApiResult::Normal(0)));
        // somInitClass (seven arguments) through somApply.
        let (md, args) = (at + 0x100, at + 0x200);
        l.guest_write::<u32>(args, at).unwrap();
        l.guest_write::<u32>(md.wrapping_add(12), 0).unwrap();
        l.guest_write::<u32>(md.wrapping_add(16), thunk(3310)).unwrap();
        assert!(matches!(l.som_apply(0, &[at, at + 0x300, md, args, 0, 0, 0, 0, 0, 0]), ApiResult::Normal(0)),
                "more arguments than a call passes: not applied");
        l.som_va_buf_destroy(vb);
    }

    /// Code review 2026-12-08: the header's "owned" word is not trusted.
    /// A somVaBuf in the program's own memory, its word set, is not freed
    /// as the kernel's; a forged header naming another's buffer is no
    /// somVaBuf.
    #[test]
    fn a_va_buf_header_cannot_claim_the_kernels_memory() {
        let l = Loader::new_mock();
        let mine = l.som_scratch(64).unwrap();
        let vb = l.som_va_buf_create(mine, 64);
        assert_eq!(vb, mine, "the program's header is used");
        l.guest_write::<u32>(vb.wrapping_add(16), 1).unwrap(); // "owned"
        assert_eq!(l.som_va_buf(vb).map(|w| w[3]), Some(0), "the kernel's record counts");
        // Another header copying the buffer's words is not that somVaBuf.
        let forged = l.som_scratch(64).unwrap();
        let words = l.guest_read_bytes(vb, 20).unwrap();
        l.guest_write_bytes(forged, &words).unwrap();
        assert_eq!(l.som_va_buf(forged), None);
        l.som_va_buf_destroy(forged);
        assert!(l.som_va_buf(vb).is_some(), "the real one is untouched");
        l.som_va_buf_destroy(vb);
        // The program's block was not freed: SOMMalloc does not hand it out again.
        assert_ne!(l.som_scratch(64), Some(mine));
    }

    /// somApply applies root-class methods only (security audit
    /// 2026-11-25): given its own thunk as the method, it would apply
    /// itself without end; that is refused, a root method is not.
    #[test]
    fn som_apply_takes_only_root_class_methods() {
        let l = Loader::new_mock();
        let obj = 0x0020_0000u32;
        let (md, args, ret) = (obj + 0x100, obj + 0x200, obj + 0x300);
        // The arguments: the target first (somApply's own four, for the loop).
        for (i, w) in [obj, ret, md, args].into_iter().enumerate() {
            l.guest_write::<u32>(args + 4 * i as u32, w).unwrap();
        }
        let apply = |method: u32| {
            l.guest_write::<u32>(md.wrapping_add(12), 0).unwrap(); // a token without an apply stub
            l.guest_write::<u32>(md.wrapping_add(16), method).unwrap();
            l.som_apply(0, &[obj, ret, md, args, 0, 0, 0, 0, 0, 0])
        };
        assert!(matches!(apply(thunk(3102)), ApiResult::Normal(0)), "somApply itself is no root method");
        assert!(matches!(apply(thunk(3103)), ApiResult::Normal(0)), "nor somVaBuf_create");
        assert!(!matches!(apply(thunk(3204)), ApiResult::Normal(_)), "somGetClassName is: a call is made");
        assert!(super::super::som::is_root_method(3224), "somDispatch is a method (nesting bounds it)");
    }

    /// A va_list is taken in whichever form leads to the target: GCC's
    /// (a pointer to the arguments) or Open Watcom's (a pointer to it).
    #[test]
    fn both_va_list_forms_are_taken() {
        let mem = std::collections::HashMap::from([(0x100u32, 0x5000u32), (0x200, 0x100), (0x300, 7)]);
        let read = |a: u32| mem.get(&a).copied();
        let is_target = |_args: u32, first: u32| first == 0x5000;
        assert_eq!(va_args(0x100, &read, &is_target), Some(0x100), "GCC: the arguments");
        assert_eq!(va_args(0x200, &read, &is_target), Some(0x100), "Open Watcom: a pointer to them");
        assert_eq!(va_args(0x300, &read, &is_target), None, "neither");
        assert_eq!(va_args(0, &read, &is_target), None);
    }
}
