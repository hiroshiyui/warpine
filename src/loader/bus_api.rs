// SPDX-License-Identifier: GPL-3.0-or-later

//! The system message bus's calls in `WARPINE.DLL` (ADR-0166, decision 5):
//! `WrpBusOpen` … `WrpBusFreeAny` (WARPINE.15–27), over the process's link
//! to the session's broker (`crate::bus::client`).
//!
//! - **Arguments** are a SOM `any` (ADR-0128): its TypeCode, read from the
//!   kernel's records (never from the guest's block), gives the type; the
//!   value is read from guest memory by the C layout of the SDK's
//!   compilers and encoded in CDR (`crate::bus::types`). Received values
//!   are decoded into `SOMMalloc` blocks with a new TypeCode, freed with
//!   `WrpBusFreeAny`. The types the bus carries: `void`, `boolean`,
//!   `char`, `octet`, `short`, `unsigned short`, `long`, `unsigned long`,
//!   `float`, `double`, strings, sequences, structs and enums.
//! - **Text** travels as UTF-8: names and string values are decoded from
//!   the sender's process codepage and encoded in the receiver's.
//! - **One link per process**, `WRPBUS_HANDLE`; a package's process opens
//!   it with its package's policy (decision 3), and a process kept from
//!   its guest's folders without one (started by a package) is refused.
//! - **Errors** are OS/2's: `ERROR_INVALID_HANDLE` (not open),
//!   `ERROR_BROKEN_PIPE` (no bus), `ERROR_DUP_NAME` (owned by another),
//!   `ERROR_NOT_OWNER`, `ERROR_FILE_NOT_FOUND` (no such name),
//!   `ERROR_ACCESS_DENIED` (the policy), `ERROR_NOT_ENOUGH_MEMORY` (a
//!   limit), `ERROR_INVALID_PARAMETER`, `ERROR_TIMEOUT`, `ERROR_INTERRUPT`,
//!   and `ERROR_GEN_FAILURE` for an error the callee answered (its name in
//!   the caller's buffer). All Warpine's own choices (unverified).
//! - **Activation** (decision 7, step 5): a call from a program outside
//!   packages to a well-known name nobody owns starts the program that
//!   provides it — the Workplace Shell for `org.warpine.Shell` and
//!   `org.warpine.Notifications`, else an installed package
//!   (`C:\WARPINE\APPS\*.WAP`) whose manifest's `[bus] provides` names it —
//!   and calls again until the name is owned, for at most
//!   [`ACTIVATION_TIMEOUT`]. The caller starts it, not the broker, whose
//!   confinement refuses `exec`; a package's process starts none (its
//!   confinement could not start an unconfined Shell or read other
//!   packages).

use std::sync::Arc;
use std::time::Duration;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::som_dispatch::tk;
use super::som_typecode::{TcParam, TypeCodeRec};
use super::{MutexExt, ApiResult};
use crate::bus::client::{BusLink, Outcome};
use crate::bus::proto::{self, Args, ClientMsg, Kind, Policy};
use crate::bus::types::{self, CdrReader, CdrWriter, Type};

/// The handle of the process's link (one per process).
pub const WRPBUS_HANDLE: u32 = 1;
/// `WM_WRPBUS`: a call or signal arrived (`mp1` the handle); Warpine's
/// own message number (unverified).
pub const WM_WRPBUS: u32 = 0x0FB0;
/// `WRPBUSMESSAGE.ulKind` of a method call.
pub const WRPBUS_CALL: u32 = 1;
/// `WRPBUSMESSAGE.ulKind` of a signal.
pub const WRPBUS_SIGNAL: u32 = 2;
/// `WrpBusQueryCallerAccess`'s flags: the caller may read the file.
pub const WRPBUS_ACCESS_READ: u32 = 0x0001;
/// The caller may change it.
pub const WRPBUS_ACCESS_WRITE: u32 = 0x0002;
/// The size of each name field of `WRPBUSMESSAGE`.
pub const WRPBUS_NAME_SIZE: u32 = 256;
/// `WRPBUSMESSAGE`: its size, kind, call id, then sender, path, interface, member and
/// the sender's package.
const WRPBUSMESSAGE_SIZE: u32 = 3 * size_of::<u32>() as u32 + 5 * WRPBUS_NAME_SIZE;
/// A call's timeout when the caller gives 0, and the longest it may give.
const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CALL_TIMEOUT: Duration = crate::bus::proto::MAX_CALL_WAIT;
/// `SEM_INDEFINITE_WAIT`.
const INDEFINITE: u32 = 0xFFFF_FFFF;

/// The process's bus: its link, and the policy it opens with.
#[derive(Default)]
pub struct BusState {
    pub link: Option<Arc<BusLink>>,
    /// The package's policy (ADR-0166, decision 4), set by Warpine before
    /// the guest runs when the process is a package's.
    pub policy: Option<Policy>,
    /// The window `WM_WRPBUS` goes to.
    pub hwnd: u32,
    /// The link's arrival hook is installed (at the guest's first
    /// `WrpBusOpen`: a link opened before the loader is shared, a
    /// package's early one, must not hold a reference to it yet).
    pub notify_set: bool,
    /// The providers this process started (step 5), by OS/2 path, and
    /// whether each still runs: one is not started again while it does.
    pub activated: std::collections::HashMap<String, Arc<std::sync::atomic::AtomicBool>>,
}

/// How long a call waits for the provider it started to own the name
/// (decision 7: 15 s), and how often it calls again meanwhile.
pub const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(15);
const ACTIVATION_POLL: Duration = Duration::from_millis(100);

/// The most values one encoding or freeing walks (the broker's bound).
fn steps_budget() -> usize { types::MAX_CHECK_STEPS }

/// The C layout of `t` in the SDK's compilers for a program whose words
/// (`long`, pointers) are `w` bytes: i386's, or a WE program's LP64
/// (ADR-0189: `long` and pointers 8 bytes, a sequence 24, `double`
/// 8-aligned): size and alignment.
fn c_layout(t: &Type, w: u32) -> (u32, u32) {
    match t {
        Type::Void => (0, 1),
        Type::Boolean | Type::Char | Type::Octet => (1, 1),
        Type::Short | Type::UShort => (2, 2),
        Type::Float | Type::Enum(..) => (4, 4),
        Type::Long | Type::ULong | Type::String(_) => (w, w),
        Type::Double => (8, w),
        Type::Sequence(..) => (3 * w, w),
        Type::Struct(_, members) => {
            let (mut at, mut align) = (0u32, 1u32);
            for (_, m) in members {
                let (s, a) = c_layout(m, w);
                at = at.div_ceil(a) * a + s;
                align = align.max(a);
            }
            (at.div_ceil(align) * align, align)
        }
    }
}

/// The bus type of TypeCode `tc` (from the kernel's records); `None` for a
/// kind the bus does not carry, or no TypeCode.
fn type_of(recs: &std::collections::HashMap<u32, TypeCodeRec>, tc: u32, level: u32) -> Option<Type> {
    if level > types::MAX_DEPTH { return None; }
    let rec = recs.get(&tc)?;
    let text = |i: usize| match rec.params.get(i) { Some(TcParam::Str(s)) => String::from_utf8(s.clone()).ok(), _ => None };
    let long = |i: usize| match rec.params.get(i) { Some(TcParam::Long(v)) => Some(*v as u32), _ => None };
    let child = |i: usize| match rec.params.get(i) { Some(TcParam::Tc(c)) => type_of(recs, *c, level + 1), _ => None };
    Some(match rec.kind {
        tk::NULL | tk::VOID => Type::Void,
        tk::BOOLEAN => Type::Boolean,
        tk::CHAR => Type::Char,
        tk::OCTET => Type::Octet,
        tk::SHORT => Type::Short,
        tk::USHORT => Type::UShort,
        tk::LONG => Type::Long,
        tk::ULONG => Type::ULong,
        tk::FLOAT => Type::Float,
        tk::DOUBLE => Type::Double,
        tk::STRING => Type::String(long(0).unwrap_or(0)),
        tk::SEQUENCE => Type::Sequence(Box::new(child(0)?), long(1)?),
        tk::STRUCT => {
            let mut members = Vec::new();
            for i in (1..rec.params.len()).step_by(2) { members.push((text(i)?, child(i + 1)?)); }
            Type::Struct(text(0)?, members)
        }
        tk::ENUM => Type::Enum(text(0)?, (1..rec.params.len()).map(text).collect::<Option<_>>()?),
        _ => return None,
    })
}

/// A `Done` code as an OS/2 error.
fn done_error(code: u32) -> u32 {
    match code {
        proto::DONE_OK => NO_ERROR,
        proto::DONE_NAME_TAKEN => ERROR_DUP_NAME,
        proto::DONE_NOT_OWNER => ERROR_NOT_OWNER,
        proto::DONE_NO_SUCH_NAME | proto::DONE_NO_LAUNCHER | proto::DONE_NOT_STARTED => ERROR_FILE_NOT_FOUND,
        proto::DONE_DENIED => ERROR_ACCESS_DENIED,
        proto::DONE_FULL => ERROR_NOT_ENOUGH_MEMORY,
        _ => ERROR_INVALID_PARAMETER,
    }
}

impl super::Loader {
    /// The open link, or the error for its handle.
    fn bus_link(&self, hbus: u32) -> Result<Arc<BusLink>, u32> {
        if hbus != WRPBUS_HANDLE { return Err(ERROR_INVALID_HANDLE); }
        let link = self.shared.bus.lock_or_recover().link.clone().ok_or(ERROR_INVALID_HANDLE)?;
        if link.lost() { Err(ERROR_BROKEN_PIPE) } else { Ok(link) }
    }

    /// Guest string `p` (at most a name long), decoded from the process
    /// codepage; `Some("")` for NULL when `optional`.
    fn bus_text(&self, p: u32, optional: bool) -> Result<String, u32> {
        if p == 0 { return if optional { Ok(String::new()) } else { Err(ERROR_INVALID_PARAMETER) }; }
        let raw = self.cstr_at(self.bus_at(p), proto::MAX_NAME + 1).ok_or(ERROR_INVALID_PARAMETER)?;
        if raw.len() > proto::MAX_NAME { return Err(ERROR_INVALID_PARAMETER); }
        Ok(super::codepage::cp_decode(&raw, self.process_codepage()))
    }

    /// Where a bus call's pointer `p` is in the program's memory: a WE
    /// program's into the reservation area reaches these handlers as its
    /// stand-in (`we_alias.rs`, ADR-0213 stage 5d), no memory to
    /// `guest_read` and `guest_write`.
    fn bus_at(&self, p: u32) -> GuestPtr { self.alias_ptr(p) }

    fn bus_stop(&self) -> bool { self.interrupted() || self.shutting_down() }

    /// `WrpBusOpen(PHBUS phbus)` (WARPINE.15): open the process's link to
    /// the session's bus (starting the broker if none runs) and give its
    /// handle; the same handle when it is open already.
    pub(crate) fn wrp_bus_open(&self, phbus: u32) -> u32 {
        if phbus == 0 || !self.output_ok_at(self.bus_at(phbus), 4) { return ERROR_INVALID_PARAMETER; }
        let rc = self.open_bus_link();
        if rc == NO_ERROR {
            self.bus_notify();
            // Checked writable above.
            if self.write_at::<u32>(self.bus_at(phbus), WRPBUS_HANDLE).is_none() { return ERROR_INVALID_PARAMETER; }
        }
        rc
    }

    /// Join the session's bus now, for a package's process before it
    /// confines itself (ADR-0167 amendment): the broker is started if none
    /// runs, and the link is kept for `WrpBusOpen` and the process's life,
    /// so its sandbox never needs to start one.
    pub(crate) fn join_bus_early(&self) {
        let rc = self.open_bus_link();
        if rc != NO_ERROR { log::warn!("[bus] a package's process could not join the bus before its sandbox closed ({rc})"); }
    }

    /// The process's link to the session's bus: the open one, or a new
    /// one with the process's policy.
    fn open_bus_link(&self) -> u32 {
        let policy = {
            let bus = self.shared.bus.lock_or_recover();
            if bus.link.as_ref().is_some_and(|l| !l.lost()) {
                return NO_ERROR;
            }
            bus.policy.clone()
        };
        // The link may have been opened before (a package's early one), or
        // lost: a new one replaces a lost one.
        // A process kept from its guest's folders is a package's or one it
        // started: without its package's policy it gets no bus.
        if policy.is_none() && super::inherit::guest_read_only() { return ERROR_ACCESS_DENIED; }
        // The broker lives in the session's services directory (ADR-0167
        // amendment), where a package's process can make no file.
        let Some(dir) = self.shared.npipes.lock_or_recover().services_dir() else { return ERROR_BROKEN_PIPE };
        let link = match BusLink::open(&dir, policy) {
            Ok(l) => l,
            Err(e) => { log::warn!("[bus] cannot open the session's bus: {e}"); return ERROR_BROKEN_PIPE; }
        };
        let mut bus = self.shared.bus.lock_or_recover();
        bus.link = Some(link);
        bus.notify_set = false;
        NO_ERROR
    }

    /// Install the link's arrival hook, once: `WM_WRPBUS` to the window
    /// `WrpBusSetWindow` named.
    fn bus_notify(&self) {
        let mut bus = self.shared.bus.lock_or_recover();
        if bus.notify_set { return; }
        let Some(link) = bus.link.clone() else { return };
        bus.notify_set = true;
        drop(bus);
        let shared = Arc::downgrade(&self.shared);
        link.set_notify(Some(Box::new(move || {
            let Some(shared) = shared.upgrade() else { return };
            let hwnd = shared.bus.lock_or_recover().hwnd;
            if hwnd != 0 { shared.window_mgr.lock_or_recover().post_msg(hwnd, WM_WRPBUS, WRPBUS_HANDLE, 0); }
        })));
    }

    /// `WrpBusClose(HBUS hbus)` (WARPINE.16): close the link; the names it
    /// owns go.
    pub(crate) fn wrp_bus_close(&self, hbus: u32) -> u32 {
        if hbus != WRPBUS_HANDLE { return ERROR_INVALID_HANDLE; }
        let mut bus = self.shared.bus.lock_or_recover();
        match bus.link.take() {
            Some(l) => { l.close(); bus.hwnd = 0; NO_ERROR }
            None => ERROR_INVALID_HANDLE,
        }
    }

    /// `WrpBusRequestName` / `WrpBusReleaseName(HBUS, PCSZ pszName)`
    /// (WARPINE.17 / 18).
    pub(crate) fn wrp_bus_name(&self, hbus: u32, psz: u32, request: bool) -> u32 {
        let (link, name) = match (self.bus_link(hbus), self.bus_text(psz, false)) {
            (Ok(l), Ok(n)) => (l, n),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        let outcome = link.request(|serial| if request { ClientMsg::RequestName { serial, name } }
                                            else { ClientMsg::ReleaseName { serial, name } });
        self.bus_outcome(outcome)
    }

    /// The OS/2 path of the program that provides bus name `name`: the
    /// Workplace Shell for its services, else the first installed package
    /// (by file name) whose manifest's `[bus] provides` lists it.
    fn bus_provider(&self, name: &str) -> Option<String> {
        // Listed under the drive manager's lock, each package read after it
        // (ADR-0168), through the drive (ADR-0009 addendum 2026-12-10).
        let files = crate::bus::launcher::package_files(&mut self.shared.drive_mgr.lock_or_recover());
        crate::bus::launcher::provider_in(&files, |p, max| {
            crate::loader::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, p, max).ok()
        }, name)
    }

    /// Whether `program`, started for activation before, still runs.
    fn bus_activated(&self, program: &str) -> bool {
        self.shared.bus.lock_or_recover().activated.get(program).is_some_and(|a| a.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Start `program` for activation; whether it started.
    fn bus_activate(&self, program: &str) -> bool {
        let Some(alive) = self.start_session_program(program) else { return false };
        log::debug!("[bus] started {program} for a call");
        self.shared.bus.lock_or_recover().activated.insert(program.to_string(), alive);
        true
    }

    fn bus_outcome(&self, o: Outcome) -> u32 {
        match o {
            Outcome::Done(code) => done_error(code),
            Outcome::Answer(_) | Outcome::Caller { .. } => NO_ERROR,
            Outcome::TimedOut => ERROR_TIMEOUT,
            Outcome::Lost => ERROR_BROKEN_PIPE,
            Outcome::Stopped => ERROR_INTERRUPT,
        }
    }

    /// `WrpBusSubscribe` / `WrpBusUnsubscribe(HBUS, PCSZ pszSender, PCSZ
    /// pszInterface, PCSZ pszMember)` (WARPINE.19 / 20): signals of
    /// `pszInterface` from `pszSender` (NULL: any), member `pszMember`
    /// (NULL: any).
    pub(crate) fn wrp_bus_subscribe(&self, hbus: u32, sender: u32, interface: u32, member: u32, subscribe: bool) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let (sender, interface, member) = match (self.bus_text(sender, true), self.bus_text(interface, false), self.bus_text(member, true)) {
            (Ok(s), Ok(i), Ok(m)) => (s, i, m),
            (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => return e,
        };
        self.bus_outcome(link.request(|serial| if subscribe {
            ClientMsg::Subscribe { serial, sender, interface, member }
        } else {
            ClientMsg::Unsubscribe { serial, sender, interface, member }
        }))
    }

    /// The `any` at `p` (NULL: no arguments) as bus arguments.
    fn bus_encode_any(&self, p: u32) -> Result<Args, u32> {
        if p == 0 { return Ok(Args::none()); }
        // An any: its TypeCode and value pointer, words of the program's
        // width (ADR-0189).
        let tc = self.som_word_at(p, 0).ok_or(ERROR_INVALID_PARAMETER)?;
        let value = self.som_word_at(p, 1).ok_or(ERROR_INVALID_PARAMETER)?;
        let t = {
            let som = self.shared.som.lock_or_recover();
            type_of(&som.typecodes.recs, tc, 0).ok_or(ERROR_INVALID_PARAMETER)?
        };
        let mut w = CdrWriter::default();
        if t != Type::Void { self.bus_put(&t, self.bus_at(value), &mut w, 0, &mut steps_budget())?; }
        let mut signature = Vec::new();
        types::encode_type(&t, &mut signature);
        let args = Args { signature, body: w.bytes };
        if args.body.len() > types::MAX_BODY || !args.well_formed() { return Err(ERROR_INVALID_PARAMETER); }
        Ok(args)
    }

    /// Encode the value of type `t` at guest `at`, visiting at most
    /// `steps` values (as the broker's check, `types::MAX_CHECK_STEPS`):
    /// values that take no bytes (`seq<seq<struct{}>>`) cannot keep the
    /// thread walking for billions of steps.
    fn bus_put(&self, t: &Type, at: GuestPtr, w: &mut CdrWriter, level: u32, steps: &mut usize) -> Result<(), u32> {
        if level > types::MAX_DEPTH || w.bytes.len() > types::MAX_BODY { return Err(ERROR_NOT_ENOUGH_MEMORY); }
        *steps = steps.checked_sub(1).ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
        let bad = ERROR_INVALID_PARAMETER;
        let ww = self.som_w();
        match t {
            Type::Void => {}
            Type::Boolean => w.u8(u8::from(self.read_at::<u8>(at).ok_or(bad)? != 0)),
            Type::Char | Type::Octet => w.u8(self.read_at::<u8>(at).ok_or(bad)?),
            Type::Short | Type::UShort => w.u16(self.read_at::<u16>(at).ok_or(bad)?),
            Type::Float => w.u32(self.read_at::<u32>(at).ok_or(bad)?),
            // A WE program's long is 64 bits: CDR's is 32, so the value
            // must fit (ADR-0189).
            Type::Long if ww == super::som::SOM_WORD_64 => {
                let v = self.read_at::<u64>(at).ok_or(bad)? as i64;
                w.u32(i32::try_from(v).map_err(|_| bad)? as u32);
            }
            Type::ULong if ww == super::som::SOM_WORD_64 => {
                w.u32(u32::try_from(self.read_at::<u64>(at).ok_or(bad)?).map_err(|_| bad)?);
            }
            Type::Long | Type::ULong => w.u32(self.read_at::<u32>(at).ok_or(bad)?),
            // SOM's C mapping numbers an enum's values from 1 (somidl's
            // bindings), CDR from 0.
            Type::Enum(_, members) => {
                let v = self.read_at::<u32>(at).ok_or(bad)?;
                if v == 0 || v as usize > members.len() { return Err(bad); }
                w.u32(v - 1);
            }
            Type::Double => {
                let lo = self.read_at::<u32>(at).ok_or(bad)?;
                let hi = self.u32_at(at, 4).ok_or(bad)?;
                w.u64(u64::from(lo) | u64::from(hi) << 32);
            }
            Type::String(bound) => {
                let p = self.som_word_in(at).ok_or(bad)?;
                let raw = self.cstr_at(self.bus_at(p), types::MAX_BODY).ok_or(bad)?;
                let text = super::codepage::cp_decode(&raw, self.process_codepage());
                if *bound != 0 && text.len() > *bound as usize { return Err(bad); }
                w.string(text.as_bytes());
            }
            Type::Sequence(e, bound) => {
                let word = |i: u32| self.som_word_in(at.checked_add(u64::from(i * ww))?);
                let len = word(1).ok_or(bad)?;
                let buffer = self.bus_at(word(2).ok_or(bad)?);
                if (*bound != 0 && len > *bound) || len as usize > types::MAX_BODY { return Err(bad); }
                let (size, _) = c_layout(e, ww);
                w.u32(len);
                for i in 0..len {
                    self.bus_put(e, buffer.checked_add(u64::from(i) * u64::from(size)).ok_or(bad)?, w, level + 1, steps)?;
                    if w.bytes.len() > types::MAX_BODY { return Err(ERROR_NOT_ENOUGH_MEMORY); }
                }
            }
            Type::Struct(_, members) => {
                let mut off = 0u32;
                for (_, m) in members {
                    let (s, a) = c_layout(m, ww);
                    off = off.div_ceil(a) * a;
                    self.bus_put(m, at.checked_add(u64::from(off)).ok_or(bad)?, w, level + 1, steps)?;
                    off += s;
                }
            }
        }
        Ok(())
    }

    /// A TypeCode for `t` (a constant for a primitive), owned by the caller.
    fn bus_typecode(&self, t: &Type) -> Option<u32> {
        let name = |s: &str| TcParam::Str(s.as_bytes().to_vec());
        let store = |kind, params| self.tc_store(kind, params, Vec::new(), None, false);
        Some(match t {
            Type::Void => self.tc_constant(tk::VOID),
            Type::Boolean => self.tc_constant(tk::BOOLEAN),
            Type::Char => self.tc_constant(tk::CHAR),
            Type::Octet => self.tc_constant(tk::OCTET),
            Type::Short => self.tc_constant(tk::SHORT),
            Type::UShort => self.tc_constant(tk::USHORT),
            Type::Long => self.tc_constant(tk::LONG),
            Type::ULong => self.tc_constant(tk::ULONG),
            Type::Float => self.tc_constant(tk::FLOAT),
            Type::Double => self.tc_constant(tk::DOUBLE),
            Type::String(0) => self.tc_constant(tk::STRING),
            Type::String(bound) => store(tk::STRING, vec![TcParam::Long(*bound as i32)])?,
            Type::Sequence(e, bound) => store(tk::SEQUENCE, vec![TcParam::Tc(self.bus_typecode(e)?), TcParam::Long(*bound as i32)])?,
            Type::Struct(n, members) => {
                let mut params = vec![name(n)];
                for (m, mt) in members { params.push(name(m)); params.push(TcParam::Tc(self.bus_typecode(mt)?)); }
                store(tk::STRUCT, params)?
            }
            Type::Enum(n, members) => store(tk::ENUM, std::iter::once(name(n)).chain(members.iter().map(|m| name(m))).collect())?,
        })
    }

    /// Decode `args` into the `any` at `p`: a new TypeCode and a value in
    /// `SOMMalloc` blocks (freed with `WrpBusFreeAny`).
    fn bus_decode_any(&self, args: &Args, p: u32) -> Result<(), u32> {
        if !self.output_ok_at(self.bus_at(p), 2 * self.som_w() as usize) { return Err(ERROR_INVALID_PARAMETER); }
        let t = types::decode_type(&args.signature).ok_or(ERROR_INVALID_PARAMETER)?;
        let tc = self.bus_typecode(&t).ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
        let value = if t == Type::Void { 0 } else {
            let (size, _) = c_layout(&t, self.som_w());
            let at = self.som_malloc(size.max(1)).ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
            let mut r = CdrReader::new(&args.body);
            if self.bus_take(&t, &mut r, at, 0).is_none() {
                self.bus_free_value(&t, at, 0, &mut steps_budget());
                self.som_free_mem(at);
                self.tc_free(tc);
                return Err(ERROR_NOT_ENOUGH_MEMORY);
            }
            at
        };
        self.set_som_word_at(p, 0, tc);
        self.set_som_word_at(p, 1, value);
        Ok(())
    }

    /// Write the value of `t` read from `r` at guest `at` (zeroed first,
    /// so a failure leaves only pointers to free or NULL).
    fn bus_take(&self, t: &Type, r: &mut CdrReader, at: u32, level: u32) -> Option<()> {
        if level > types::MAX_DEPTH { return None; }
        let ww = self.som_w();
        let (size, _) = c_layout(t, ww);
        self.guest_write_bytes(at, &vec![0u8; size as usize])?;
        match t {
            Type::Void => {}
            Type::Boolean | Type::Char | Type::Octet => { self.guest_write::<u8>(at, r.u8()?)?; }
            Type::Short | Type::UShort => { self.guest_write::<u16>(at, r.u16()?)?; }
            Type::Float => { self.guest_write::<u32>(at, r.u32()?)?; }
            // A WE program's long: 64 bits, sign-extended (ADR-0189).
            Type::Long if ww == super::som::SOM_WORD_64 => { self.guest_write::<u64>(at, r.u32()? as i32 as i64 as u64)?; }
            Type::ULong if ww == super::som::SOM_WORD_64 => { self.guest_write::<u64>(at, u64::from(r.u32()?))?; }
            Type::Long | Type::ULong => { self.guest_write::<u32>(at, r.u32()?)?; }
            // Checked below the member count already; from 1 in C.
            Type::Enum(..) => { self.guest_write::<u32>(at, r.u32()?.wrapping_add(1))?; }
            Type::Double => {
                let v = r.u64()?;
                self.guest_write::<u32>(at, v as u32)?;
                self.guest_write::<u32>(at.wrapping_add(4), (v >> 32) as u32)?;
            }
            Type::String(_) => {
                let text = std::str::from_utf8(r.string()?).ok()?;
                let mut bytes = super::codepage::cp_encode(text, self.process_codepage());
                bytes.push(0);
                let p = self.som_malloc(bytes.len() as u32)?;
                self.guest_write_bytes(p, &bytes)?;
                self.set_som_word(at, p)?;
            }
            Type::Sequence(e, _) => {
                let len = r.u32()?;
                let (esize, _) = c_layout(e, ww);
                if len > 0 {
                    let total = len.checked_mul(esize.max(1))?;
                    let buffer = self.som_malloc(total)?;
                    self.set_som_word_at(at, 2, buffer)?;
                    self.set_som_word_at(at, 0, len)?;
                    for i in 0..len {
                        self.bus_take(e, r, buffer.wrapping_add(i * esize), level + 1)?;
                        self.set_som_word_at(at, 1, i + 1)?;
                    }
                }
            }
            Type::Struct(_, members) => {
                let mut off = 0u32;
                for (_, m) in members {
                    let (s, a) = c_layout(m, ww);
                    off = off.div_ceil(a) * a;
                    self.bus_take(m, r, at.wrapping_add(off), level + 1)?;
                    off += s;
                }
            }
        }
        Some(())
    }

    /// Free what `bus_take` allocated inside the value of `t` at `at` (not
    /// the value's own block), visiting at most `steps` values: what
    /// `bus_take` made never needs more, and a value the program built
    /// itself cannot keep the thread walking (a block past them leaks).
    fn bus_free_value(&self, t: &Type, at: u32, level: u32, steps: &mut usize) {
        if level > types::MAX_DEPTH { return; }
        let Some(left) = steps.checked_sub(1) else { return };
        *steps = left;
        let ww = self.som_w();
        match t {
            Type::String(_) => {
                if let Some(p) = self.som_word(at).filter(|&p| p != 0) { self.som_free_mem(p); }
            }
            Type::Sequence(e, _) => {
                let (Some(len), Some(buffer)) = (self.som_word_at(at, 1), self.som_word_at(at, 2)) else { return };
                if buffer == 0 { return; }
                let (esize, _) = c_layout(e, ww);
                for i in 0..len.min(types::MAX_BODY as u32) {
                    if *steps == 0 { break; }
                    self.bus_free_value(e, buffer.wrapping_add(i.wrapping_mul(esize)), level + 1, steps);
                }
                self.som_free_mem(buffer);
            }
            Type::Struct(_, members) => {
                let mut off = 0u32;
                for (_, m) in members {
                    let (s, a) = c_layout(m, ww);
                    off = off.div_ceil(a) * a;
                    self.bus_free_value(m, at.wrapping_add(off), level + 1, steps);
                    off += s;
                }
            }
            _ => {}
        }
    }

    /// `WrpBusFreeAny(any *p)` (WARPINE.27): free an `any` the bus filled
    /// (its value's blocks and its TypeCode), and clear it.
    pub(crate) fn wrp_bus_free_any(&self, p: u32) -> u32 {
        let (Some(tc), Some(value)) = (self.som_word_at(p, 0), self.som_word_at(p, 1)) else {
            return ERROR_INVALID_PARAMETER;
        };
        let t = { let som = self.shared.som.lock_or_recover(); type_of(&som.typecodes.recs, tc, 0) };
        let Some(t) = t else { return ERROR_INVALID_PARAMETER };
        if value != 0 {
            self.bus_free_value(&t, value, 0, &mut steps_budget());
            self.som_free_mem(value);
        }
        self.tc_free(tc);
        self.set_som_word_at(p, 0, 0);
        self.set_som_word_at(p, 1, 0);
        NO_ERROR
    }

    /// `WrpBusCall(HBUS, PCSZ pszDestination, PCSZ pszPath, PCSZ
    /// pszInterface, PCSZ pszMember, any *pArgs, any *pResult, ULONG
    /// ulTimeout, PSZ pszError, ULONG cbError)` (WARPINE.21): call a
    /// method and wait for its reply (`ulTimeout` ms, 0 for 5 s, at most
    /// 60 s). The result goes to `*pResult` (NULL: dropped); an error the
    /// callee answered gives `ERROR_GEN_FAILURE`, its name in `pszError`.
    pub(crate) fn wrp_bus_call(&self, a: &[u32]) -> u32 {
        let [hbus, dest, path, iface, member, p_args, p_result, timeout, p_error, cb_error] = a[..10] else { return ERROR_INVALID_PARAMETER };
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let texts = (self.bus_text(dest, false), self.bus_text(path, false), self.bus_text(iface, false), self.bus_text(member, false));
        let (dest, path, iface, member) = match texts {
            (Ok(d), Ok(p), Ok(i), Ok(m)) => (d, p, i, m),
            (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (.., Err(e)) => return e,
        };
        if p_result != 0 && !self.output_ok_at(self.bus_at(p_result), 8) { return ERROR_INVALID_PARAMETER; }
        // The error name's buffer too, before the call is sent (ADR-0193
        // rule 6).
        if p_error != 0 && cb_error > 0 && !self.output_ok_at(self.bus_at(p_error), cb_error as usize) { return ERROR_INVALID_PARAMETER; }
        let args = match self.bus_encode_any(p_args) { Ok(a) => a, Err(e) => return e };
        let wait = if timeout == 0 { DEFAULT_CALL_TIMEOUT } else { Duration::from_millis(u64::from(timeout)).min(MAX_CALL_TIMEOUT) };
        let to = crate::bus::client::Target { destination: dest, path, interface: iface, member };
        // Activation: only a program outside packages starts a provider.
        // With a launcher the broker does it (ADR-0167 step 2); this is the
        // fallback, and what is left when the broker lost it (ADR-0223).
        let may_activate = !to.destination.starts_with(':') && self.shared.bus.lock_or_recover().policy.is_none()
            && !super::inherit::guest_read_only();
        // Its provider, until when it may take to own the name, and how
        // often it may start still: one that ends at once starts again, as
        // the launcher would have it.
        let mut provider: Option<(String, std::time::Instant)> = None;
        let mut starts_left = crate::bus::launcher::SESSION_STARTS;
        let outcome = loop {
            let o = link.call(&to, args.clone(), wait, &|| self.bus_stop());
            let nobody = match o {
                Outcome::Done(proto::DONE_NO_LAUNCHER) => true,
                Outcome::Done(proto::DONE_NO_SUCH_NAME) => !link.activates,
                _ => false,
            };
            if !nobody || !may_activate { break o; }
            if provider.is_none() {
                provider = self.bus_provider(&to.destination).map(|p| (p, std::time::Instant::now() + ACTIVATION_TIMEOUT));
            }
            let Some((program, until)) = &provider else { break o };
            if !self.bus_activated(program) {
                if starts_left == 0 || !self.bus_activate(program) { break o; }
                starts_left -= 1;
            }
            if std::time::Instant::now() >= *until || self.bus_stop() { break o; }
            std::thread::sleep(ACTIVATION_POLL);
        };
        match outcome {
            Outcome::Answer(d) if d.kind == Kind::Reply => {
                if p_result != 0 && let Err(e) = self.bus_decode_any(&d.args, p_result) { return e; }
                NO_ERROR
            }
            Outcome::Answer(d) => {
                if p_error != 0 && cb_error > 0 {
                    let mut name = super::codepage::cp_encode(&d.error, self.process_codepage());
                    name.truncate(cb_error as usize - 1);
                    name.push(0);
                    // Checked writable before the call was sent.
                    if self.write_bytes_at(self.bus_at(p_error), &name).is_none() { log::debug!("[bus] the error name's buffer is no longer writable"); }
                }
                ERROR_GEN_FAILURE
            }
            o => self.bus_outcome(o),
        }
    }

    /// `WrpBusEmit(HBUS, PCSZ pszPath, PCSZ pszInterface, PCSZ pszMember,
    /// any *pArgs)` (WARPINE.22): send a signal to its subscribers.
    pub(crate) fn wrp_bus_emit(&self, hbus: u32, path: u32, iface: u32, member: u32, p_args: u32) -> u32 {
        self.wrp_bus_emit_to(hbus, 0, path, iface, member, p_args)
    }

    /// `WrpBusEmitTo(HBUS, PCSZ pszDestination, PCSZ pszPath, PCSZ
    /// pszInterface, PCSZ pszMember, any *pArgs)` (WARPINE.41, ADR-0171
    /// addendum): the same signal to the client owning `pszDestination`
    /// alone (a unique name `:n` or an owned one), if it subscribes;
    /// `destination` 0 (WrpBusEmit) sends it to every subscriber.
    pub(crate) fn wrp_bus_emit_to(&self, hbus: u32, destination: u32, path: u32, iface: u32, member: u32, p_args: u32) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let destination = if destination == 0 { None } else {
            match self.bus_text(destination, false) {
                Ok(d) if proto::valid_bus_name(&d) || proto::valid_unique_name(&d) => Some(d),
                Ok(_) => return ERROR_INVALID_PARAMETER,
                Err(e) => return e,
            }
        };
        let (path, interface, member) = match (self.bus_text(path, false), self.bus_text(iface, false), self.bus_text(member, false)) {
            (Ok(p), Ok(i), Ok(m)) => (p, i, m),
            (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => return e,
        };
        if !proto::valid_path(&path) || !proto::valid_interface(&interface) || !proto::valid_member(&member) {
            return ERROR_INVALID_PARAMETER;
        }
        let args = match self.bus_encode_any(p_args) { Ok(a) => a, Err(e) => return e };
        let msg = match destination {
            Some(destination) => ClientMsg::EmitTo { destination, path, interface, member, args },
            None => ClientMsg::Emit { path, interface, member, args },
        };
        if link.send(&msg) { NO_ERROR } else { ERROR_BROKEN_PIPE }
    }

    /// `WrpBusGetMessage(HBUS, PWRPBUSMESSAGE pMsg, any *pArgs, ULONG
    /// ulTimeout)` (WARPINE.66, ADR-0246): the next call or signal, waiting `ulTimeout` ms
    /// (`SEM_INDEFINITE_WAIT`: until one comes; 0: none waits): its kind,
    /// call id (to reply with), sender, path, interface, member and the
    /// sender's package (empty outside packages) in
    /// `*pMsg` after its size, its arguments in `*pArgs` (NULL: dropped).
    pub(crate) fn wrp_bus_get_message(&self, hbus: u32, p_msg: u32, p_args: u32, timeout: u32) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let at = self.bus_at(p_msg);
        let Some(room) = self.sized_room(at, WRPBUSMESSAGE_SIZE, WRPBUSMESSAGE_SIZE) else { return ERROR_INVALID_PARAMETER };
        if p_args != 0 && !self.output_ok_at(self.bus_at(p_args), 2 * self.som_w() as usize) {
            return ERROR_INVALID_PARAMETER;
        }
        let wait = if timeout == INDEFINITE { Duration::MAX } else { Duration::from_millis(u64::from(timeout)) };
        let Some(d) = link.receive(wait, &|| self.bus_stop()) else {
            return if link.lost() { ERROR_BROKEN_PIPE } else if self.bus_stop() { ERROR_INTERRUPT } else { ERROR_TIMEOUT };
        };
        let mut msg = Vec::with_capacity(WRPBUSMESSAGE_SIZE as usize);
        msg.extend((if d.kind == Kind::Call { WRPBUS_CALL } else { WRPBUS_SIGNAL }).to_le_bytes());
        msg.extend(d.serial.to_le_bytes());
        for s in [&d.sender, &d.path, &d.interface, &d.member, &d.package] {
            let mut field = super::codepage::cp_encode(s, self.process_codepage());
            field.truncate(WRPBUS_NAME_SIZE as usize - 1);
            field.resize(WRPBUS_NAME_SIZE as usize, 0);
            msg.extend(field);
        }
        if self.fill_sized(at, room, &msg).is_none() { return ERROR_INVALID_PARAMETER; }
        if p_args != 0 && let Err(e) = self.bus_decode_any(&d.args, p_args) { return e; }
        NO_ERROR
    }

    /// `WrpBusReply(HBUS, ULONG ulCall, any *pResult)` (WARPINE.24):
    /// answer call `ulCall` (from `WRPBUSMESSAGE.ulCall`).
    pub(crate) fn wrp_bus_reply(&self, hbus: u32, call: u32, p_result: u32) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let args = match self.bus_encode_any(p_result) { Ok(a) => a, Err(e) => return e };
        if link.send(&ClientMsg::Reply { call, args }) { NO_ERROR } else { ERROR_BROKEN_PIPE }
    }

    /// `WrpBusReplyError(HBUS, ULONG ulCall, PCSZ pszName, PCSZ pszText)`
    /// (WARPINE.25): answer call `ulCall` with error `pszName` (an
    /// interface-like name) and a text (NULL: none).
    pub(crate) fn wrp_bus_reply_error(&self, hbus: u32, call: u32, name: u32, text: u32) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        let name = match self.bus_text(name, false) { Ok(n) if proto::valid_interface(&n) => n, Ok(_) => return ERROR_INVALID_PARAMETER, Err(e) => return e };
        let text = if text == 0 { String::new() } else {
            match self.cstr_at(self.bus_at(text), proto::MAX_ERROR_TEXT) {
                Some(t) => super::codepage::cp_decode(&t, self.process_codepage()),
                None => return ERROR_INVALID_PARAMETER,
            }
        };
        if link.send(&ClientMsg::Error { call, name, text }) { NO_ERROR } else { ERROR_BROKEN_PIPE }
    }

    /// `WrpBusSetWindow(HBUS, HWND hwnd)` (WARPINE.26): post `WM_WRPBUS`
    /// to `hwnd` whenever a call or signal arrives (NULLHANDLE: stop).
    pub(crate) fn wrp_bus_set_window(&self, hbus: u32, hwnd: u32) -> u32 {
        if let Err(e) = self.bus_link(hbus) { return e; }
        if hwnd != 0 && !self.shared.window_mgr.lock_or_recover().is_window(hwnd) { return ERROR_INVALID_PARAMETER; }
        self.shared.bus.lock_or_recover().hwnd = hwnd;
        NO_ERROR
    }

    /// `WrpBusQueryCallerAccess(HBUS, ULONG ulCall, PCSZ pszPath, PULONG
    /// pflAccess)` (WARPINE.28, ADR-0167 step 3): what the caller of call
    /// `ulCall`, which this program serves and has not answered, may do
    /// with file `pszPath`. The broker tells the caller's package and
    /// grants only to a program outside packages; the comparison is made
    /// here, on the host's real names (`vfs_package::package_access`).
    pub(crate) fn wrp_bus_query_caller_access(&self, hbus: u32, call: u32, path: u32, p_access: u32) -> u32 {
        let link = match self.bus_link(hbus) { Ok(l) => l, Err(e) => return e };
        if p_access == 0 { return ERROR_INVALID_PARAMETER; }
        let Some(raw) = self.cstr_at(self.bus_at(path), proto::MAX_GRANT_PATH) else { return ERROR_INVALID_PARAMETER };
        let path = super::codepage::cp_decode(&raw, self.process_codepage());
        let (package, grants) = match link.query_caller(call).map_err(|o| *o) {
            Ok(c) => c,
            Err(Outcome::Done(proto::DONE_DENIED)) => return ERROR_ACCESS_DENIED,
            Err(Outcome::Done(_)) => return ERROR_INVALID_PARAMETER,
            Err(o) => return self.bus_outcome(o),
        };
        let access = if package.is_empty() { WRPBUS_ACCESS_READ | WRPBUS_ACCESS_WRITE } else {
            let resolve = |p: &str| self.shared.drive_mgr.lock_or_recover().resolve_to_host_path(p);
            super::vfs_package::package_access(&resolve, &package, &grants.read, &grants.write, &path)
        };
        log::debug!("[bus] call {call}'s caller {package:?} may {access:#x} {path}");
        if self.write_at::<u32>(self.bus_at(p_access), access).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// The dispatch of WARPINE.15–28, 41 and 66.
    pub(crate) fn wrp_bus_api(&self, ordinal: u32, a: &[u32]) -> ApiResult {
        ApiResult::Normal(match ordinal {
            15 => self.wrp_bus_open(a[0]),
            16 => self.wrp_bus_close(a[0]),
            17 => self.wrp_bus_name(a[0], a[1], true),
            18 => self.wrp_bus_name(a[0], a[1], false),
            19 => self.wrp_bus_subscribe(a[0], a[1], a[2], a[3], true),
            20 => self.wrp_bus_subscribe(a[0], a[1], a[2], a[3], false),
            21 => self.wrp_bus_call(a),
            22 => self.wrp_bus_emit(a[0], a[1], a[2], a[3], a[4]),
            24 => self.wrp_bus_reply(a[0], a[1], a[2]),
            25 => self.wrp_bus_reply_error(a[0], a[1], a[2], a[3]),
            26 => self.wrp_bus_set_window(a[0], a[1]),
            27 => self.wrp_bus_free_any(a[0]),
            28 => self.wrp_bus_query_caller_access(a[0], a[1], a[2], a[3]),
            41 => self.wrp_bus_emit_to(a[0], a[1], a[2], a[3], a[4], a[5]),
            66 => self.wrp_bus_get_message(a[0], a[1], a[2], a[3]),
            _ => ERROR_INVALID_FUNCTION,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    /// An `any` round trip: a struct with a long, a string and a sequence
    /// of shorts, encoded from guest memory, then decoded into new blocks
    /// and freed.
    #[test]
    fn a_we_programs_values_have_lp64_layouts() {
        // ADR-0189: long and strings a word, a sequence three, double
        // aligned to 8; i386's as before.
        let seq = Type::Sequence(Box::new(Type::Short), 0);
        assert_eq!((c_layout(&Type::Long, 8), c_layout(&Type::String(0), 8), c_layout(&seq, 8), c_layout(&Type::Double, 8)),
                   ((8, 8), (8, 8), (24, 8), (8, 8)));
        assert_eq!((c_layout(&Type::Long, 4), c_layout(&seq, 4), c_layout(&Type::Double, 4)), ((4, 4), (12, 4), (8, 4)));
        let s = Type::Struct("s".into(), vec![("a".into(), Type::Char), ("b".into(), Type::Long), ("c".into(), Type::Float)]);
        assert_eq!((c_layout(&s, 8), c_layout(&s, 4)), ((24, 8), (12, 4)));
    }

    #[test]
    fn values_cross_as_cdr_and_come_back() {
        let l = Loader::new_mock();
        let t = Type::Struct("Point".into(), vec![("x".into(), Type::Long), ("name".into(), Type::String(0)),
                                                  ("tags".into(), Type::Sequence(Box::new(Type::Short), 0))]);
        let tc = l.bus_typecode(&t).expect("a TypeCode");
        // The value: x = -7, name = "origin", tags = {1, 2, 3}.
        let (value, name, tags, any) = (0x5000, 0x5100, 0x5200, 0x5300);
        l.guest_write::<i32>(value, -7).unwrap();
        l.guest_write_bytes(name, b"origin\0").unwrap();
        l.guest_write::<u32>(value + 4, name).unwrap();
        l.guest_write::<u32>(value + 8, 3).unwrap();
        l.guest_write::<u32>(value + 12, 3).unwrap();
        l.guest_write::<u32>(value + 16, tags).unwrap();
        for (i, v) in [1u16, 2, 3].iter().enumerate() { l.guest_write::<u16>(tags + 2 * i as u32, *v).unwrap(); }
        l.guest_write::<u32>(any, tc).unwrap();
        l.guest_write::<u32>(any + 4, value).unwrap();
        let args = l.bus_encode_any(any).expect("encoded");
        assert!(args.well_formed());
        assert_eq!(types::decode_type(&args.signature), Some(t.clone()));
        let out = 0x5400;
        l.bus_decode_any(&args, out).expect("decoded");
        let v = l.guest_read::<u32>(out + 4).unwrap();
        assert_eq!(l.guest_read::<i32>(v), Some(-7));
        let s = l.guest_read::<u32>(v + 4).unwrap();
        assert_eq!(l.guest_cstr(s, 16).as_deref(), Some(&b"origin"[..]));
        let buffer = l.guest_read::<u32>(v + 16).unwrap();
        assert_eq!((l.guest_read::<u32>(v + 8), l.guest_read::<u16>(buffer + 4)), (Some(3), Some(3)));
        assert_eq!(l.wrp_bus_free_any(out), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(out), Some(0));
        // A kind the bus does not carry, and a bad TypeCode.
        l.guest_write::<u32>(any, l.tc_constant(tk::ANY)).unwrap();
        assert_eq!(l.bus_encode_any(any), Err(ERROR_INVALID_PARAMETER));
        l.guest_write::<u32>(any, 0x1234).unwrap();
        assert_eq!(l.bus_encode_any(any), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(l.bus_encode_any(0), Ok(Args::none()));
    }

    /// An enum is numbered from 1 in C (SOM's mapping), from 0 on the
    /// bus: 0 and values past the last are refused.
    #[test]
    fn enums_count_from_one_in_c() {
        let l = Loader::new_mock();
        let t = Type::Enum("Colour".into(), vec!["red".into(), "green".into(), "blue".into()]);
        let tc = l.bus_typecode(&t).expect("a TypeCode");
        let (value, any, out) = (0x5000, 0x5100, 0x5200);
        l.guest_write::<u32>(any, tc).unwrap();
        l.guest_write::<u32>(any + 4, value).unwrap();
        l.guest_write::<u32>(value, 3).unwrap();
        let args = l.bus_encode_any(any).expect("blue");
        assert_eq!(args.body, 2u32.to_le_bytes());
        l.bus_decode_any(&args, out).expect("decoded");
        assert_eq!(l.guest_read::<u32>(l.guest_read::<u32>(out + 4).unwrap()), Some(3));
        assert_eq!(l.wrp_bus_free_any(out), NO_ERROR);
        for bad in [0, 4] {
            l.guest_write::<u32>(value, bad).unwrap();
            assert_eq!(l.bus_encode_any(any), Err(ERROR_INVALID_PARAMETER), "{bad}");
        }
    }

    /// A value whose elements take no bytes (`seq<seq<struct{}>>`, 16384
    /// inner sequences of 65535 each) is refused after the step budget,
    /// not walked a billion times (review finding 8a, the program's side).
    #[test]
    fn values_of_empty_elements_are_refused_quickly() {
        let l = Loader::new_mock();
        let t = Type::Sequence(Box::new(Type::Sequence(Box::new(Type::Struct("E".into(), vec![])), 0)), 0);
        let tc = l.bus_typecode(&t).expect("a TypeCode");
        let inner_count = 16384u32;
        let (seq_size, _) = c_layout(&Type::Sequence(Box::new(Type::Octet), 0), 4);
        let buffer = l.alloc_zeroed(inner_count * seq_size).expect("guest memory");
        for i in 0..inner_count {
            let at = buffer + i * seq_size;
            l.guest_write::<u32>(at, 0xFFFF).unwrap();
            l.guest_write::<u32>(at + 4, 0xFFFF).unwrap();
            l.guest_write::<u32>(at + 8, buffer).unwrap();
        }
        let (value, any) = (0x5000, 0x5100);
        l.guest_write::<u32>(value, inner_count).unwrap();
        l.guest_write::<u32>(value + 4, inner_count).unwrap();
        l.guest_write::<u32>(value + 8, buffer).unwrap();
        l.guest_write::<u32>(any, tc).unwrap();
        l.guest_write::<u32>(any + 4, value).unwrap();
        let started = std::time::Instant::now();
        assert_eq!(l.bus_encode_any(any), Err(ERROR_NOT_ENOUGH_MEMORY));
        let mut steps = steps_budget();
        l.bus_free_value(&t, value, 0, &mut steps);
        assert_eq!(steps, 0, "the walk stopped at the budget");
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    }

    /// Activation (step 5): the Shell provides its services; a package
    /// provides what its manifest says, found by its file name.
    #[test]
    fn providers_are_the_shell_or_a_package() {
        assert!(crate::bus::launcher::is_package_file("CALC.WAP") && crate::bus::launcher::is_package_file("calc.wap") && !crate::bus::launcher::is_package_file(".wap") && !crate::bus::launcher::is_package_file("CALC.EXE"));
        assert!(!crate::bus::launcher::is_package_file("é.wa"));
        let l = Loader::new_mock();
        assert_eq!(l.bus_provider("org.warpine.Shell").as_deref(), Some(super::super::pmwp_objects::SHELL_PROGRAM));
        assert_eq!(l.bus_provider("org.warpine.Notifications").as_deref(), Some(super::super::pmwp_objects::SHELL_PROGRAM));
        assert_eq!(l.bus_provider("org.warpine.Settings"), None, "the desktop server's: never started for a call");
    }

    #[test]
    fn calls_need_an_open_link() {
        let l = Loader::new_mock();
        assert_eq!(l.wrp_bus_name(WRPBUS_HANDLE, 0x5000, true), ERROR_INVALID_HANDLE);
        assert_eq!(l.wrp_bus_close(2), ERROR_INVALID_HANDLE);
        assert_eq!(l.wrp_bus_open(0), ERROR_INVALID_PARAMETER);
        assert_eq!(c_layout(&Type::Struct("S".into(), vec![("c".into(), Type::Char), ("d".into(), Type::Double)]), 4), (12, 4));
    }

    /// ADR-0213 stage 5d: a WE program's `any`, its value, its string
    /// and its sequence's elements in the reservation area encode as the
    /// same value does below 4 GB, and a result is written there.
    #[test]
    fn a_value_in_the_area_crosses_as_one_below_4_gb() {
        use crate::loader::guest_ptr::GuestPtr;
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut far = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
        let t = Type::Struct("Point".into(), vec![("x".into(), Type::Long), ("name".into(), Type::String(0)),
                                                  ("tags".into(), Type::Sequence(Box::new(Type::Short), 0))]);
        let tc = l.bus_typecode(&t).expect("a TypeCode");
        // The value at `base`: x = -7, name = "origin", 300 tags, the
        // last far past a stand-in's step.
        const TAGS: u64 = 300;
        let put = |base: u64| {
            let w = |off: u64, v: u64| l.write_at::<u64>(GuestPtr::wide(base + off), v).expect("memory");
            let (value, name, tags, any) = (base, base + 0x100, base + 0x1000, base + 0x200);
            w(0, -7i64 as u64);
            l.write_bytes_at(GuestPtr::wide(name), b"origin\0").unwrap();
            w(8, name);
            w(16, TAGS);
            w(24, TAGS);
            w(32, tags);
            for i in 0..TAGS { l.write_at::<u16>(GuestPtr::wide(tags + 2 * i), i as u16).unwrap(); }
            w(0x200, u64::from(tc));
            w(0x208, value);
            any
        };
        let low = l.bus_encode_any(u32::try_from(put(0x0030_0000)).unwrap()).expect("below 4 GB");
        let area = l.bus_encode_any(l.alias_lower(put(far)).expect("a stand-in")).expect("in the area");
        assert_eq!((&area.signature, &area.body), (&low.signature, &low.body));
        assert_eq!(area.body[area.body.len() - 2..], 299u16.to_le_bytes());
        // A result's any written in the area: its TypeCode and value.
        let out = far + 0x3000;
        l.bus_decode_any(&area, l.alias_lower(out).unwrap()).expect("decoded");
        let value = l.read_at::<u64>(GuestPtr::wide(out + 8)).unwrap();
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(value)), Some(-7i64 as u64), "the value, in the kernel's heap");
        assert_eq!(l.wrp_bus_free_any(l.alias_lower(out).unwrap()), NO_ERROR);
        assert_eq!(l.read_at::<u64>(GuestPtr::wide(out + 8)), Some(0));
        // No memory there: refused, as an address that is none below 4 GB.
        assert_eq!(l.bus_encode_any(l.alias_lower(far + 0x10_0000).unwrap()), Err(ERROR_INVALID_PARAMETER));
    }
}
