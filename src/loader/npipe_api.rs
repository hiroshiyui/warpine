// SPDX-License-Identifier: GPL-3.0-or-later
//
// The named-pipe calls of DOSCALLS on top of `npipe.rs`: DosCreateNPipe,
// DosConnectNPipe, DosDisConnectNPipe, DosPeekNPipe, DosTransactNPipe,
// DosCallNPipe, DosWaitNPipe, DosQueryNPHState, DosSetNPHState,
// DosQueryNPipeInfo, and the client end opened by `DosOpen("\PIPE\…")`.
// `DosRead` / `DosWrite` / `DosClose` / `DosDupHandle` reach the ends through
// the pipe table (`HandleManager`, `PipeObject::Server` / `Client`).
//
// Behaviour from the IBM Control Program Reference (EDM2 pages of each
// call); where it is silent the choice is marked "unverified".

use std::sync::Arc;
use std::sync::atomic::Ordering;

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::managers::{PipeHandle, PipeObject};
use super::mutex_ext::MutexExt;
use super::npipe::{self, BlockedGuard, ClientEnd, EndMode, NoEnd, PipeSpec, ReadOut, ServerInstance};

/// A named-pipe end behind a handle.
#[derive(Clone)]
pub(crate) enum NpEnd {
    Server(Arc<ServerInstance>),
    Client(Arc<ClientEnd>),
}

/// Bits of `DosCreateNPipe`'s open mode that may be set.
const NP_OPEN_MODE_BITS: u32 = NP_NOWRITEBEHIND | NP_NOINHERIT | 0x7;
/// Bits of `DosCreateNPipe`'s pipe mode that may be set.
const NP_PIPE_MODE_BITS: u32 = NP_NOWAIT | 0x0C00 | 0x0300 | NP_ICOUNT;
/// Bits `DosSetNPHState` may set.
const NP_SET_STATE_BITS: u32 = NP_NOWAIT | 0x0300;
/// Bytes `DosPeekNPipe` counts for each message's header (unverified:
/// "including message headers", the header size is not documented).
const NP_MESSAGE_HEADER: usize = 2;
/// Largest single read or peek from a named pipe.
pub(super) const NP_MAX_READ: u32 = 64 * 1024 * 1024;

impl NpEnd {
    pub(crate) fn spec(&self) -> &PipeSpec {
        match self {
            NpEnd::Server(i) => &i.pipe.spec,
            NpEnd::Client(c) => &c.spec,
        }
    }

    pub(super) fn mode(&self) -> EndMode {
        match self {
            NpEnd::Server(i) => i.mode(),
            NpEnd::Client(c) => *c.mode.lock_or_recover(),
        }
    }

    fn set_mode(&self, mode: EndMode) {
        match self {
            NpEnd::Server(i) => i.st.lock_or_recover().mode = mode,
            NpEnd::Client(c) => *c.mode.lock_or_recover() = mode,
        }
    }

    fn blocked(&self) -> &std::sync::atomic::AtomicU32 {
        match self {
            NpEnd::Server(i) => &i.blocked,
            NpEnd::Client(c) => &c.blocked,
        }
    }

    /// The end as a handle holds it.
    fn object(&self) -> PipeObject {
        match self {
            NpEnd::Server(i) => PipeObject::Server(i.clone()),
            NpEnd::Client(c) => PipeObject::Client(c.clone()),
        }
    }

    /// Whether this is a client the server has disconnected.
    pub(super) fn cut_off(&self) -> bool {
        matches!(self, NpEnd::Client(c) if c.conn.disconnected())
    }

    /// The connection to read and write, or the error of an end without
    /// one: a server not connected (`ERROR_PIPE_NOT_CONNECTED`, unverified
    /// for DosRead / DosWrite).
    pub(crate) fn conn(&self) -> Result<Arc<npipe::Conn>, u32> {
        match self {
            NpEnd::Server(i) => i.conn().ok_or(ERROR_PIPE_NOT_CONNECTED),
            NpEnd::Client(c) => Ok(c.conn.clone()),
        }
    }

    /// The state `DosPeekNPipe` reports.
    fn state(&self) -> u32 {
        match self {
            NpEnd::Server(i) => i.state(),
            NpEnd::Client(c) => {
                if c.conn.peer_closed() || c.conn.disconnected() { NP_STATE_CLOSING } else { NP_STATE_CONNECTED }
            }
        }
    }

    /// Whether this end may read (`handle_access`: the client's `DosOpen`
    /// access) — inbound pipes carry data from the client to the server.
    pub(super) fn may_read(&self, handle_access: u32) -> bool {
        let a = self.spec().access();
        match self {
            NpEnd::Server(_) => a == NP_ACCESS_INBOUND || a == NP_ACCESS_DUPLEX,
            NpEnd::Client(_) => (a == NP_ACCESS_OUTBOUND || a == NP_ACCESS_DUPLEX)
                && handle_access != OPEN_ACCESS_WRITEONLY,
        }
    }

    pub(crate) fn may_write(&self, handle_access: u32) -> bool {
        let a = self.spec().access();
        match self {
            NpEnd::Server(_) => a == NP_ACCESS_OUTBOUND || a == NP_ACCESS_DUPLEX,
            NpEnd::Client(_) => (a == NP_ACCESS_INBOUND || a == NP_ACCESS_DUPLEX)
                && handle_access != OPEN_ACCESS_READONLY,
        }
    }

    /// `DosQueryNPHState`'s value.
    fn nph_state(&self) -> u32 {
        let mode = self.mode();
        let spec = self.spec();
        let mut s = spec.pipe_mode & (NP_TYPE_MESSAGE | NP_ICOUNT);
        if mode.nowait { s |= NP_NOWAIT; }
        if mode.read_message { s |= NP_READMODE_MESSAGE; }
        if matches!(self, NpEnd::Server(_)) { s |= NP_END_SERVER; }
        s
    }
}

/// The `DosQueryFHState` value of a server end created with `open_mode`.
fn server_fh_state(open_mode: u32) -> u32 {
    let access = match open_mode & 0x7 {
        NP_ACCESS_INBOUND => OPEN_ACCESS_READONLY,
        NP_ACCESS_OUTBOUND => OPEN_ACCESS_WRITEONLY,
        _ => OPEN_ACCESS_READWRITE,
    };
    access | (open_mode & (NP_NOINHERIT | NP_NOWRITEBEHIND))
}

/// Split raw message records (`[len u16 LE][bytes]`); None when one runs
/// past the end.
fn raw_records(mut data: &[u8]) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let header = data.get(..npipe::RAW_HEADER)?;
        let len = u16::from_le_bytes([header[0], header[1]]) as usize;
        out.push(data.get(npipe::RAW_HEADER..npipe::RAW_HEADER + len)?);
        data = &data[npipe::RAW_HEADER + len..];
    }
    Some(out)
}

impl super::Loader {
    /// The named-pipe end behind handle `h`, with its handle state.
    pub(crate) fn np_end(&self, h: u32) -> Option<(NpEnd, u32)> {
        let hm = self.shared.handle_mgr.lock_or_recover();
        let e = hm.entry(h)?;
        match &e.obj {
            PipeObject::Server(i) => Some((NpEnd::Server(i.clone()), e.fh_state)),
            PipeObject::Client(c) => Some((NpEnd::Client(c.clone()), e.fh_state)),
            PipeObject::Host(_) => None,
        }
    }

    /// Whether pipe end `obj` has lost its last handle: a call of another
    /// thread that waits on it ends with `ERROR_INVALID_HANDLE`, as the
    /// next one would (unverified, ADR-0247).
    pub(super) fn pipe_closed(&self, obj: &PipeObject) -> bool {
        !self.shared.handle_mgr.lock_or_recover().holds(obj)
    }

    /// Whether a blocked named-pipe call should give up.
    fn np_stop(&self) -> bool {
        self.shutting_down()
    }

    /// A blocked pipe write is interrupted (ADR-0035, ADR-0093): with
    /// nothing written yet (`fresh`) the call is made again after the
    /// signal; later it stops with what it wrote, a frame cut in its middle
    /// sent in the background.
    fn np_interrupt(&self, fresh: bool) -> bool {
        if fresh { self.interrupt_restart() } else { self.interrupted() }
    }

    /// `DosRead` on a named-pipe end: `ERROR_MORE_DATA` with the first part
    /// of a message that did not fit. The buffer is read into where the
    /// program has it, at either width.
    pub(crate) fn np_read(&self, end: &NpEnd, fh_state: u32, buf: GuestPtr, len: u32, actual: GuestPtr) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if !self.place_ok_at(actual, 4) { return ERROR_INVALID_PARAMETER; }
        if !end.may_read(fh_state & 0x7) {
            return ERROR_ACCESS_DENIED;
        }
        let conn = match end.conn() { Ok(c) => c, Err(e) => return e };
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        let mode = end.mode();
        let message = mode.read_message && end.spec().message_type();
        let _blocked = BlockedGuard::new(end.blocked());
        let len = len.min(NP_MAX_READ);
        // The buffer first: a read into one the program may not write must
        // not take the data (code review 2026-12-04, as for anonymous pipes).
        if len > 0 && !self.room_ok_at(buf, len) { return ERROR_INVALID_PARAMETER; }
        let obj = end.object();
        match conn.read(len as usize, message, mode.nowait, &|| self.pipe_closed(&obj) || self.stop_or_restart()) {
            Ok(ReadOut { data, more, .. }) => {
                if !data.is_empty() && self.write_bytes_at(buf, &data).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                self.write_out_at::<u32>(actual, data.len() as u32);
                if more { ERROR_MORE_DATA } else { NO_ERROR }
            }
            Err(ERROR_INTERRUPT) if self.pipe_closed(&obj) => ERROR_INVALID_HANDLE,
            Err(e) => {
                self.write_out_at::<u32>(actual, 0);
                e
            }
        }
    }

    /// `DosWrite` on a named-pipe end: one message per call on a message
    /// pipe; a non-blocking end that is full writes nothing.
    pub(crate) fn np_write(&self, end: &NpEnd, fh_state: u32, data: &[u8]) -> Result<u32, u32> {
        if !end.may_write(fh_state & 0x7) {
            return Err(ERROR_ACCESS_DENIED);
        }
        let conn = end.conn()?;
        let mode = end.mode();
        let _blocked = BlockedGuard::new(end.blocked());
        let obj = end.object();
        let interrupt = |fresh| self.pipe_closed(&obj) || self.np_interrupt(fresh);
        match conn.write(data, end.spec().message_type(), mode.nowait, &|| self.np_stop(), &interrupt) {
            Err(ERROR_INTERRUPT) if self.pipe_closed(&obj) => Err(ERROR_INVALID_HANDLE),
            Err(ERROR_BROKEN_PIPE) if conn.peer_left_data() => Err(ERROR_DISCARDED),
            done => done.map(|n| n as u32),
        }
    }

    /// `DosResetBuffer` on a named-pipe end: waits until the other end has
    /// read all that was written to this one, also on a non-blocking end.
    /// Without a client nothing waits to be read.
    pub(crate) fn np_reset(&self, end: &NpEnd) -> u32 {
        let Ok(conn) = end.conn() else { return NO_ERROR };
        let _blocked = BlockedGuard::new(end.blocked());
        let obj = end.object();
        match conn.wait_until_read(&|| self.pipe_closed(&obj) || self.np_stop() || self.np_interrupt(true)) {
            Ok(()) => NO_ERROR,
            Err(ERROR_INTERRUPT) if self.pipe_closed(&obj) => ERROR_INVALID_HANDLE,
            Err(rc) => rc,
        }
    }

    /// DosCreateNPipe (ordinal 243): create an instance of a named pipe
    /// (state disconnected).
    #[allow(clippy::too_many_arguments)]
    pub fn dos_create_npipe(&self, psz_name: u32, ph: u32, open_mode: u32, pipe_mode: u32,
                            cb_out: u32, cb_in: u32, timeout: u32) -> u32 {
        let name = self.read_guest_string(psz_name);
        debug!("  DosCreateNPipe('{}', open=0x{:X}, pipe=0x{:X}, out={}, in={}, timeout={})",
               name, open_mode, pipe_mode, cb_out, cb_in, timeout);
        if !npipe::is_pipe_name(&name) {
            return ERROR_PATH_NOT_FOUND;
        }
        let type_bits = (pipe_mode >> 10) & 0x3;
        let read_bits = (pipe_mode >> 8) & 0x3;
        if open_mode & !NP_OPEN_MODE_BITS != 0 || open_mode & 0x7 > NP_ACCESS_DUPLEX
            || pipe_mode & !NP_PIPE_MODE_BITS != 0 || type_bits > 1 || read_bits > 1
            || pipe_mode & NP_ICOUNT == 0
            || (type_bits == 0 && read_bits == 1) // a byte pipe is read as bytes
            || ph == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let spec = PipeSpec {
            name: name.replace('/', "\\"),
            open_mode,
            pipe_mode: pipe_mode & (NP_TYPE_MESSAGE | NP_ICOUNT),
            cb_out, cb_in,
            timeout: if timeout == 0 { npipe::DEFAULT_WAIT_MS } else { timeout },
        };
        let mode = EndMode { nowait: pipe_mode & NP_NOWAIT != 0, read_message: read_bits == 1 };
        let shell = spec.name.eq_ignore_ascii_case(super::pmwp_objects::WPS_PIPE);
        // Only the Workplace Shell installed in C:\WARPINE\SHELL, which no
        // guest may change, serves its pipe (ADR-0162 addendum): no other
        // program can pose as the shell and receive the others' object
        // calls. A package's process is kept from Warpine's pipes already.
        if shell && !self.os2_exe_path().eq_ignore_ascii_case(super::pmwp_objects::SHELL_PROGRAM) {
            tracing::warn!("{} may not serve the Workplace Shell's pipe: only {} does", self.os2_exe_path(), super::pmwp_objects::SHELL_PROGRAM);
            return ERROR_ACCESS_DENIED;
        }
        let inst = match self.shared.npipes.lock_or_recover().create(spec, mode) {
            Ok(i) => i,
            Err(e) => return e,
        };
        if shell { self.shared.wps_shell.store(true, Ordering::SeqCst); }
        // No handle left: the instance goes with the entry refused.
        let h = match self.add_pipe_handle(PipeHandle {
            obj: PipeObject::Server(inst),
            fh_state: server_fh_state(open_mode),
        }) { Ok(h) => h, Err(e) => return e };
        if self.guest_write::<u32>(ph, h).is_none() {
            self.close_pipe_handle(h);
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// `DosOpen` of `\PIPE\name`: the client end, in blocking byte-read
    /// mode (CP Reference, DosQueryNPHState). `ERROR_FILE_NOT_FOUND` when
    /// no process of the session serves the name (unverified),
    /// `ERROR_PIPE_BUSY` when no instance listens.
    pub(crate) fn np_open_client(&self, name: &str, phf: u32, pul_action: u32, open_mode: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if !self.guest_output_ok(phf, 4) || (pul_action != 0 && !self.guest_output_ok(pul_action, 4)) { return ERROR_INVALID_PARAMETER; }
        let path = match self.shared.npipes.lock_or_recover().socket_path(name) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let end = match npipe::open_client(&path, &name.replace('/', "\\"), &self.os2_exe_path()) {
            Ok(c) => c,
            Err(e) => return e,
        };
        let h = match self.add_pipe_handle(PipeHandle {
            obj: PipeObject::Client(Arc::new(end)),
            fh_state: open_mode & !0x0F00,
        }) { Ok(h) => h, Err(e) => return e };
        if self.guest_write::<u32>(phf, h).is_none() {
            self.close_pipe_handle(h);
            return ERROR_INVALID_PARAMETER;
        }
        if pul_action != 0 { self.write_out::<u32>(pul_action, FILE_EXISTED); }
        NO_ERROR
    }

    /// DosConnectNPipe (ordinal 241): listen for a client. Blocking: wait
    /// until one opens the pipe; non-blocking: `ERROR_PIPE_NOT_CONNECTED`
    /// but listening. A client that came and went: `ERROR_BROKEN_PIPE`.
    /// Another thread closing the instance's last handle ends the wait with
    /// what the next call on it gets, `ERROR_BAD_PIPE` (ADR-0244,
    /// unverified): else the closed pipe listened until a client came.
    pub fn dos_connect_npipe(&self, h: u32) -> u32 {
        let Some((NpEnd::Server(inst), _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let mut st = inst.st.lock_or_recover();
        match st.state {
            NP_STATE_CONNECTED => {
                return match &st.conn {
                    Some(c) if c.peer_closed() => ERROR_BROKEN_PIPE,
                    _ => NO_ERROR,
                };
            }
            NP_STATE_DISCONNECTED => st.state = NP_STATE_LISTENING,
            _ => {}
        }
        if st.mode.nowait {
            return ERROR_PIPE_NOT_CONNECTED;
        }
        let _blocked = BlockedGuard::new(&inst.blocked);
        let served = PipeObject::Server(inst.clone());
        loop {
            match st.state {
                NP_STATE_CONNECTED => return NO_ERROR,
                // DosDisConnectNPipe from another thread.
                NP_STATE_DISCONNECTED => return ERROR_PIPE_NOT_CONNECTED,
                _ => {}
            }
            if self.np_stop() || self.interrupted() {
                return ERROR_INTERRUPT;
            }
            drop(inst.cond.wait_timeout(st, std::time::Duration::from_millis(100)));
            // The handle table comes before an instance's lock.
            if self.pipe_closed(&served) { return ERROR_BAD_PIPE; }
            st = inst.st.lock_or_recover();
        }
    }

    /// `WrpQueryPipeClient(hpipe, pszProgram, cb)` (WARPINE.38, ADR-0162
    /// addendum 2026-12-11): the OS/2 program path of the client connected
    /// to server end `hpipe`, as the client's Warpine process named it when
    /// it opened the pipe (a guest cannot choose it). `ERROR_BAD_PIPE` for
    /// a handle that is no pipe's server end, `ERROR_PIPE_NOT_CONNECTED`
    /// without a client, `ERROR_BUFFER_OVERFLOW` when it does not fit in
    /// `cb` bytes with its NUL.
    pub fn wrp_query_pipe_client(&self, h: u32, buf: u32, cb: u32) -> u32 {
        let Some((NpEnd::Server(inst), _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let Some(program) = inst.client_program() else { return ERROR_PIPE_NOT_CONNECTED };
        let mut bytes = program.into_bytes();
        bytes.push(0);
        if bytes.len() > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        if self.guest_write_bytes(buf, &bytes).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }

    /// DosDisConnectNPipe (ordinal 242): end the client's connection (its
    /// unread data is lost, it sees errors from then on) and go back to the
    /// disconnected state.
    pub fn dos_disconnect_npipe(&self, h: u32) -> u32 {
        let Some((NpEnd::Server(inst), _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        // The connection is ended without the instance's lock, which the
        // pipe's other clients ask for.
        let conn = {
            let mut st = inst.st.lock_or_recover();
            st.client_program = None;
            st.state = NP_STATE_DISCONNECTED;
            inst.cond.notify_all();
            st.conn.take()
        };
        if let Some(conn) = conn { conn.disconnect(); }
        NO_ERROR
    }

    /// DosPeekNPipe (ordinal 244): look at the data and state without
    /// taking anything; never blocks. The client of an inbound pipe is
    /// refused, and one the server disconnected is told so; a server's end
    /// without a client succeeds and tells its state (unverified: the page
    /// has both the states and `ERROR_PIPE_NOT_CONNECTED`).
    pub fn dos_peek_npipe(&self, h: u32, buf: u32, cb: u32, pcb_actual: u32, p_avail: u32, p_state: u32) -> u32 {
        let at = GuestPtr::narrow;
        self.dos_peek_npipe_at(h, at(buf), cb, at(pcb_actual), at(p_avail), at(p_state))
    }

    /// [`Self::dos_peek_npipe`] with its pointers at the program's width.
    pub(crate) fn dos_peek_npipe_at(&self, h: u32, buf: GuestPtr, cb: u32, actual: GuestPtr, avail: GuestPtr, p_state: GuestPtr) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if ![actual, avail, p_state].iter().all(|&p| self.place_ok_at(p, 4)) { return ERROR_INVALID_PARAMETER; }
        let Some((end, _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        if matches!(end, NpEnd::Client(_)) && end.spec().access() == NP_ACCESS_INBOUND { return ERROR_ACCESS_DENIED; }
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        let state = end.state();
        let (data, bytes, current) = match end.conn() {
            Ok(conn) => {
                let mode = end.mode();
                let message = end.spec().message_type();
                let p = conn.peek(cb.min(NP_MAX_READ) as usize, message && mode.read_message);
                let headers = if message { p.messages * NP_MESSAGE_HEADER } else { 0 };
                (p.data, p.bytes + headers, if message { p.current } else { 0 })
            }
            // Not connected: no data, the state says why.
            Err(_) => (Vec::new(), 0, 0),
        };
        if !data.is_empty() && self.write_bytes_at(buf, &data).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        self.write_out_at::<u32>(actual, data.len() as u32);
        // AVAILDATA: cbpipe, cbmessage (USHORTs).
        self.write_out_at::<u32>(avail, bytes.min(0xFFFF) as u32 | (current.min(0xFFFF) as u32) << 16);
        self.write_out_at::<u32>(p_state, state);
        NO_ERROR
    }

    /// DosRawReadNPipe (ordinal 246): read a message pipe's messages as
    /// raw records, each a USHORT length and the bytes (`npipe::Conn::read_raw`);
    /// a byte pipe reads as `DosRead`. Undocumented beyond its prototype:
    /// the record format and `ERROR_MORE_DATA` for a cut record are
    /// Warpine's (unverified). Blocks as the end's mode says.
    pub fn dos_raw_read_npipe(&self, h: u32, buf: u32, cb: u32, pcb_actual: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if pcb_actual != 0 && !self.guest_output_ok(pcb_actual, 4) { return ERROR_INVALID_PARAMETER; }
        let Some((end, fh_state)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        if !end.spec().message_type() {
            return self.np_read(&end, fh_state, GuestPtr::narrow(buf), cb, GuestPtr::narrow(pcb_actual));
        }
        if !end.may_read(fh_state & 0x7) {
            return ERROR_ACCESS_DENIED;
        }
        let conn = match end.conn() { Ok(c) => c, Err(e) => return e };
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        let _blocked = BlockedGuard::new(end.blocked());
        let len = cb.min(NP_MAX_READ) as usize;
        if len > 0 && self.guest_slice_mut(buf, len).is_none() { return ERROR_INVALID_PARAMETER; }
        let obj = end.object();
        match conn.read_raw(len, end.mode().nowait, &|| self.pipe_closed(&obj) || self.stop_or_restart()) {
            Ok(ReadOut { data, more, .. }) => {
                if self.guest_write_bytes(buf, &data).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                if pcb_actual != 0 { self.write_out::<u32>(pcb_actual, data.len() as u32); }
                if more { ERROR_MORE_DATA } else { NO_ERROR }
            }
            Err(ERROR_INTERRUPT) if self.pipe_closed(&obj) => ERROR_INVALID_HANDLE,
            Err(e) => {
                if pcb_actual != 0 { self.write_out::<u32>(pcb_actual, 0); }
                e
            }
        }
    }

    /// DosRawWriteNPipe (ordinal 247): write raw records (a USHORT length
    /// and the bytes) to a message pipe, each as one message; a byte pipe
    /// writes as `DosWrite`. Records that run past `cb` are
    /// `ERROR_INVALID_PARAMETER` with nothing written; a full non-blocking
    /// pipe stops after the records written so far (unverified, as
    /// `DosRawReadNPipe`). `*pcbActual` counts the records' bytes, headers
    /// included.
    pub fn dos_raw_write_npipe(&self, h: u32, buf: u32, cb: u32, pcb_actual: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if pcb_actual != 0 && !self.guest_output_ok(pcb_actual, 4) { return ERROR_INVALID_PARAMETER; }
        let Some((end, fh_state)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let Some(data) = self.guest_read_bytes(buf, cb as usize) else { return ERROR_INVALID_PARAMETER };
        let records = if end.spec().message_type() {
            match raw_records(&data) { Some(r) => r, None => return ERROR_INVALID_PARAMETER }
        } else {
            vec![&data[..]]
        };
        let header = if end.spec().message_type() { npipe::RAW_HEADER as u32 } else { 0 };
        let mut written = 0u32;
        let mut rc = NO_ERROR;
        for record in records {
            match self.np_write(&end, fh_state, record) {
                Ok(n) if n as usize == record.len() => written += header + n,
                // A full non-blocking pipe: a message pipe wrote nothing of
                // this record, a byte pipe part of it.
                Ok(n) => { written += n; break; }
                Err(e) => { rc = e; break; }
            }
        }
        if pcb_actual != 0 { self.write_out::<u32>(pcb_actual, written); }
        rc
    }

    /// Write a message and read the reply on a duplex message pipe in
    /// message-read mode (DosTransactNPipe / DosCallNPipe). `closed` tells
    /// that another thread closed the end meanwhile.
    #[allow(clippy::too_many_arguments)]
    fn np_transact(&self, end: &NpEnd, fh_state: u32, out: GuestPtr, cb_out: u32,
                   inb: GuestPtr, cb_in: u32, pcb_read: GuestPtr, closed: &dyn Fn() -> bool) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if !self.place_ok_at(pcb_read, 4) { return ERROR_INVALID_PARAMETER; }
        let spec = end.spec();
        // The client of a one-way pipe has an error of its own.
        if matches!(end, NpEnd::Client(_)) && spec.access() != NP_ACCESS_DUPLEX { return ERROR_ACCESS_DENIED; }
        if spec.access() != NP_ACCESS_DUPLEX || !spec.message_type() || !end.mode().read_message {
            return ERROR_BAD_FORMAT;
        }
        if !end.may_write(fh_state & 0x7) || !end.may_read(fh_state & 0x7) {
            return ERROR_ACCESS_DENIED;
        }
        let conn = match end.conn() { Ok(c) => c, Err(e) => return e };
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        if conn.has_unread() {
            // "fails if the pipe still has unread data" (error unverified).
            return ERROR_PIPE_BUSY;
        }
        let Some(msg) = self.read_bytes_at(out, cb_out.min(npipe::MAX_MESSAGE as u32 + 1) as usize) else {
            return ERROR_INVALID_PARAMETER;
        };
        // The reply's buffer is checked before the message goes out.
        let reply_len = cb_in.min(NP_MAX_READ);
        if reply_len > 0 && !self.room_ok_at(inb, reply_len) { return ERROR_INVALID_PARAMETER; }
        let _blocked = BlockedGuard::new(end.blocked());
        // Non-blocking mode has no effect on a transaction.
        match conn.write(&msg, true, false, &|| self.np_stop(), &|fresh| closed() || self.np_interrupt(fresh)) {
            Err(ERROR_BROKEN_PIPE) if conn.peer_left_data() => return ERROR_DISCARDED,
            Err(ERROR_INTERRUPT) if closed() => return ERROR_INVALID_HANDLE,
            Err(e) => return e,
            Ok(_) => {}
        }
        // The message is out, so the transaction cannot be made again: an
        // interrupted wait for the reply fails with ERROR_INTERRUPT
        // (unverified; ADR-0093).
        match conn.read(reply_len as usize, true, false, &|| closed() || self.np_stop() || self.interrupted()) {
            // The other end went instead of answering.
            Ok(ReadOut { end: true, .. }) => ERROR_PIPE_NOT_CONNECTED,
            Ok(ReadOut { data, more, .. }) => {
                if !data.is_empty() && self.write_bytes_at(inb, &data).is_none() {
                    return ERROR_INVALID_PARAMETER;
                }
                self.write_out_at::<u32>(pcb_read, data.len() as u32);
                if more { ERROR_MORE_DATA } else { NO_ERROR }
            }
            Err(ERROR_INTERRUPT) if closed() => ERROR_INVALID_HANDLE,
            Err(e) => e,
        }
    }

    /// DosTransactNPipe (ordinal 252).
    pub fn dos_transact_npipe(&self, h: u32, out: u32, cb_out: u32, inb: u32, cb_in: u32, pcb_read: u32) -> u32 {
        let at = GuestPtr::narrow;
        self.dos_transact_npipe_at(h, at(out), cb_out, at(inb), cb_in, at(pcb_read))
    }

    /// [`Self::dos_transact_npipe`] with its pointers at the program's width.
    pub(crate) fn dos_transact_npipe_at(&self, h: u32, out: GuestPtr, cb_out: u32, inb: GuestPtr, cb_in: u32, pcb_read: GuestPtr) -> u32 {
        let Some((end, fh_state)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let obj = end.object();
        self.np_transact(&end, fh_state, out, cb_out, inb, cb_in, pcb_read, &|| self.pipe_closed(&obj))
    }

    /// DosCallNPipe (ordinal 240): open, transact and close in one call,
    /// waiting up to `msec` for a free instance. Then none: `ERROR_INTERRUPT`,
    /// or `ERROR_PIPE_BUSY` when one is there whose server does not listen.
    #[allow(clippy::too_many_arguments)]
    pub fn dos_call_npipe(&self, psz_name: u32, inb: u32, cb_in: u32, out: u32, cb_out: u32,
                          pcb_actual: u32, msec: u32) -> u32 {
        let at = GuestPtr::narrow;
        self.dos_call_npipe_at(at(psz_name), at(inb), cb_in, at(out), cb_out, at(pcb_actual), msec)
    }

    /// [`Self::dos_call_npipe`] with its pointers at the program's width.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dos_call_npipe_at(&self, psz_name: GuestPtr, inb: GuestPtr, cb_in: u32, out: GuestPtr, cb_out: u32,
                                    pcb_actual: GuestPtr, msec: u32) -> u32 {
        let name = self.string_at(psz_name);
        debug!("  DosCallNPipe('{}', cbIn={}, cbOut={}, msec={})", name, cb_in, cb_out, msec);
        if !npipe::is_pipe_name(&name) {
            return ERROR_FILE_NOT_FOUND;
        }
        let name = name.replace('/', "\\");
        let path = match self.shared.npipes.lock_or_recover().socket_path(&name) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(msec as u64);
        let end = loop {
            match npipe::try_open_client(&path, &name, &self.os2_exe_path()) {
                Ok(c) => break c,
                Err(NoEnd::NotFound) => return ERROR_FILE_NOT_FOUND,
                Err(why) if std::time::Instant::now() >= deadline => {
                    return if why == NoEnd::NotListening { ERROR_PIPE_BUSY } else { ERROR_INTERRUPT };
                }
                Err(_) => {
                    if self.np_stop() || self.interrupted() { return ERROR_INTERRUPT; }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };
        *end.mode.lock_or_recover() = EndMode { nowait: false, read_message: true };
        let end = NpEnd::Client(Arc::new(end));
        // The pipe's input buffer is the caller's output (pInbuf is written).
        self.np_transact(&end, OPEN_ACCESS_READWRITE, inb, cb_in, out, cb_out, pcb_actual, &|| false)
    }

    /// DosWaitNPipe (ordinal 253): wait until an instance of the pipe
    /// listens; `ERROR_SEM_TIMEOUT` when none did in time.
    pub fn dos_wait_npipe(&self, psz_name: u32, msec: u32) -> u32 {
        let name = self.read_guest_string(psz_name);
        debug!("  DosWaitNPipe('{}', {})", name, msec);
        if !npipe::is_pipe_name(&name) {
            return ERROR_BAD_PIPE;
        }
        let name = name.replace('/', "\\");
        let path = match self.shared.npipes.lock_or_recover().socket_path(&name) {
            Ok(p) => p,
            Err(e) => return e,
        };
        match npipe::wait_for_instance(&path, &name, msec, &|| self.np_stop() || self.interrupted()) {
            Ok(()) => NO_ERROR,
            Err(e) => e,
        }
    }

    /// DosQueryNPHState (ordinal 245).
    pub fn dos_query_nph_state(&self, h: u32, p_state: u32) -> u32 {
        let Some((end, _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        if p_state == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        if self.guest_write::<u32>(p_state, end.nph_state()).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// DosSetNPHState (ordinal 250): blocking and read mode, both given.
    /// A byte pipe cannot be read as messages; an end with a blocked
    /// thread cannot become non-blocking (`ERROR_PIPE_BUSY`).
    pub fn dos_set_nph_state(&self, h: u32, state: u32) -> u32 {
        let Some((end, _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let read_bits = (state >> 8) & 0x3;
        if state & !NP_SET_STATE_BITS != 0 || read_bits > 1
            || (read_bits == 1 && !end.spec().message_type()) {
            return ERROR_INVALID_PARAMETER;
        }
        if end.cut_off() { return ERROR_PIPE_NOT_CONNECTED; }
        let new = EndMode { nowait: state & NP_NOWAIT != 0, read_message: read_bits == 1 };
        if new.nowait && !end.mode().nowait && end.blocked().load(Ordering::SeqCst) > 0 {
            return ERROR_PIPE_BUSY;
        }
        end.set_mode(new);
        NO_ERROR
    }

    /// DosQueryNPipeInfo (ordinal 248): level 1 = PIPEINFO, level 2 = the
    /// 4-byte client id (0 for local pipes). What does not fit is cut
    /// off with `ERROR_BUFFER_OVERFLOW`.
    pub fn dos_query_npipe_info(&self, h: u32, level: u32, buf: u32, cb: u32) -> u32 {
        let Some((end, _)) = self.np_end(h) else { return ERROR_BAD_PIPE };
        let info = match level {
            1 => {
                let spec = end.spec();
                let cur = match &end {
                    NpEnd::Server(i) => i.pipe.instance_count() as u32,
                    // When the client connected (another process may serve
                    // the pipe).
                    NpEnd::Client(c) => c.cur_inst,
                };
                let name = super::codepage::cp_encode(&spec.name,
                    self.shared.active_codepage.load(Ordering::Relaxed));
                let mut v = Vec::with_capacity(8 + name.len());
                v.extend_from_slice(&(spec.cb_out.min(0xFFFF) as u16).to_le_bytes());
                v.extend_from_slice(&(spec.cb_in.min(0xFFFF) as u16).to_le_bytes());
                v.push(spec.max_instances() as u8);
                v.push(cur.min(0xFF) as u8);
                // A name over 255 bytes has length 0 (CP Reference).
                v.push(if name.len() > 255 { 0 } else { name.len() as u8 });
                v.extend_from_slice(&name);
                v.push(0);
                v
            }
            2 => vec![0; 4],
            _ => return ERROR_INVALID_LEVEL,
        };
        let n = info.len().min(cb as usize);
        if n > 0 && self.guest_write_bytes(buf, &info[..n]).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        if n < info.len() { ERROR_BUFFER_OVERFLOW } else { NO_ERROR }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;
    use super::super::npipe::{NamedPipes, PipeDir};
    use std::time::{Duration, Instant};

    const PH: u32 = 0x3000;
    const PCB: u32 = 0x3004;
    const PAVAIL: u32 = 0x3008;
    const PSTATE: u32 = 0x300C;
    const PACTION: u32 = 0x3010;
    const NAME: u32 = 0x3100;
    const BUF: u32 = 0x4000;
    const BUF2: u32 = 0x5000;

    /// A mock loader whose pipes live in a temporary directory.
    fn loader() -> (Loader, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let l = Loader::new_mock();
        *l.shared.npipes.lock().unwrap() = NamedPipes::new(PipeDir::at(dir.path().join("p")));
        (l, dir)
    }

    fn put(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, s.as_bytes()).unwrap();
        l.guest_write::<u8>(at + s.len() as u32, 0).unwrap();
        at
    }

    fn create(l: &Loader, name: &str, open: u32, pipe: u32) -> Result<u32, u32> {
        put(l, NAME, name);
        match l.dos_create_npipe(NAME, PH, open, pipe, 4096, 4096, 0) {
            NO_ERROR => Ok(l.guest_read::<u32>(PH).unwrap()),
            e => Err(e),
        }
    }

    fn open(l: &Loader, name: &str, mode: u32) -> Result<u32, u32> {
        put(l, NAME, name);
        match l.dos_open(NAME, PH, PACTION, 0x01, mode | OPEN_SHARE_DENYNONE) {
            NO_ERROR => Ok(l.guest_read::<u32>(PH).unwrap()),
            e => Err(e),
        }
    }

    fn write(l: &Loader, h: u32, data: &[u8]) -> u32 {
        l.guest_write_bytes(BUF, data).unwrap();
        l.dos_write(h, BUF, data.len() as u32, PCB)
    }

    fn read(l: &Loader, h: u32, len: u32) -> (u32, Vec<u8>) {
        let rc = l.dos_read(h, BUF2, len, PCB);
        let n = l.guest_read::<u32>(PCB).unwrap();
        (rc, l.guest_read_bytes(BUF2, n as usize).unwrap())
    }

    /// Listen in the background, open, and wait until connected.
    fn connect(l: &Arc<Loader>, hs: u32, name: &str, mode: u32) -> u32 {
        let l2 = l.clone();
        let t = std::thread::spawn(move || l2.dos_connect_npipe(hs));
        let deadline = Instant::now() + Duration::from_secs(5);
        let hc = loop {
            match open(l, name, mode) {
                Ok(h) => break h,
                Err(ERROR_PIPE_BUSY) => {
                    assert!(Instant::now() < deadline, "never listened");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("DosOpen: {e}"),
            }
        };
        assert_eq!(t.join().unwrap(), NO_ERROR);
        hc
    }

    /// Whether the client's end `h` hears that the server closed its own.
    fn hears_the_close(l: &Loader, h: u32) -> bool {
        l.np_end(h).unwrap().0.conn().unwrap_or_else(|e| panic!("{e}")).hears_the_close()
    }

    #[test]
    fn create_checks_its_arguments() {
        let (l, _d) = loader();
        assert_eq!(create(&l, "\\SEM32\\X", NP_ACCESS_DUPLEX, 1), Err(ERROR_PATH_NOT_FOUND));
        assert_eq!(create(&l, "\\PIPE\\A", 3, 1), Err(ERROR_INVALID_PARAMETER), "access 3");
        assert_eq!(create(&l, "\\PIPE\\A", 0x0008, 1), Err(ERROR_INVALID_PARAMETER), "reserved bit");
        assert_eq!(create(&l, "\\PIPE\\A", 0, 0), Err(ERROR_INVALID_PARAMETER), "icount 0");
        assert_eq!(create(&l, "\\PIPE\\A", 0, 0x0800 | 1), Err(ERROR_INVALID_PARAMETER), "type 2");
        assert_eq!(create(&l, "\\PIPE\\A", 0, NP_READMODE_MESSAGE | 1), Err(ERROR_INVALID_PARAMETER),
                   "byte pipe read as messages");
        put(&l, NAME, "\\PIPE\\A");
        assert_eq!(l.dos_create_npipe(NAME, 0, 0, 1, 0, 0, 0), ERROR_INVALID_PARAMETER);
        let h = create(&l, "\\PIPE\\A", NP_ACCESS_DUPLEX, 2).unwrap();
        assert!(create(&l, "\\pipe\\a", NP_ACCESS_DUPLEX, 2).is_ok(), "second instance");
        assert_eq!(create(&l, "\\PIPE\\A", NP_ACCESS_DUPLEX, 2), Err(ERROR_PIPE_BUSY), "two at most");
        assert_eq!(l.dos_query_h_type(h, PCB, 0), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PCB), Some(HANDTYPE_PIPE));
        // Not a named pipe.
        assert_eq!(l.dos_connect_npipe(1), ERROR_BAD_PIPE);
        assert_eq!(l.dos_query_nph_state(0x7777, PSTATE), ERROR_BAD_PIPE);
    }

    /// ADR-0244: DosClose by another thread ends DosConnectNPipe's wait
    /// (it listened on, and a client could open the closed pipe); a
    /// duplicate handle keeps the pipe listening.
    #[test]
    fn closing_a_listening_pipe_ends_the_wait() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let hs = create(&l, "\\PIPE\\SHUT", NP_ACCESS_DUPLEX, 1).unwrap();
        l.guest_write::<u32>(PH, u32::MAX).unwrap();
        assert_eq!(l.dos_dup_handle(hs, PH), NO_ERROR);
        let twin = l.guest_read::<u32>(PH).unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        let l2 = l.clone();
        let t = std::thread::spawn(move || done.send(l2.dos_connect_npipe(hs)).unwrap());
        let listening = || {
            assert_eq!(l.dos_peek_npipe(hs, BUF2, 16, PCB, PAVAIL, PSTATE), NO_ERROR);
            l.guest_read::<u32>(PSTATE) == Some(NP_STATE_LISTENING)
        };
        while !listening() { std::thread::yield_now(); }
        assert_eq!(l.dos_close(hs), NO_ERROR);
        assert!(ended.recv_timeout(Duration::from_millis(400)).is_err(), "the other handle listens");
        assert_eq!(l.dos_close(twin), NO_ERROR);
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(ERROR_BAD_PIPE));
        t.join().unwrap();
        // Its name goes with the accepting thread's next step.
        let deadline = Instant::now() + Duration::from_secs(5);
        while open(&l, "\\PIPE\\SHUT", OPEN_ACCESS_READWRITE) != Err(ERROR_FILE_NOT_FOUND) {
            assert!(Instant::now() < deadline, "the name stays");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Server and client in one process: states, messages, peek, modes,
    /// info, transaction, disconnect.
    #[test]
    fn message_pipe_round_trip() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let hs = create(&l, "\\PIPE\\RT", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1).unwrap();
        assert_eq!(l.dos_peek_npipe(hs, BUF2, 16, PCB, PAVAIL, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_STATE_DISCONNECTED));
        assert_eq!(open(&l, "\\PIPE\\RT", OPEN_ACCESS_READWRITE), Err(ERROR_PIPE_BUSY), "not listening");
        assert_eq!(open(&l, "\\PIPE\\NOPE", OPEN_ACCESS_READWRITE), Err(ERROR_FILE_NOT_FOUND));
        let hc = connect(&l, hs, "\\pipe\\rt", OPEN_ACCESS_READWRITE);
        assert_eq!(l.guest_read::<u32>(PACTION), Some(FILE_EXISTED));
        assert_eq!(l.dos_connect_npipe(hs), NO_ERROR, "already connected");
        assert_eq!(l.dos_connect_npipe(hc), ERROR_BAD_PIPE, "a client cannot connect");

        // States.
        assert_eq!(l.dos_query_nph_state(hs, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_END_SERVER | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1));
        assert_eq!(l.dos_query_nph_state(hc, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_TYPE_MESSAGE | 1), "client: blocking, byte read");
        assert_eq!(l.dos_query_nph_state(hc, 0), ERROR_INVALID_PARAMETER);

        // Client → server messages; a short read leaves the rest.
        assert_eq!(write(&l, hc, b"first"), NO_ERROR);
        assert_eq!(write(&l, hc, b"second"), NO_ERROR);
        assert_eq!(l.dos_peek_npipe(hs, BUF2, 3, PCB, PAVAIL, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PCB), Some(3));
        assert_eq!(l.guest_read::<u16>(PAVAIL), Some(11 + 2 * 2), "bytes + message headers");
        assert_eq!(l.guest_read::<u16>(PAVAIL + 2), Some(5));
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_STATE_CONNECTED));
        assert_eq!(read(&l, hs, 3), (ERROR_MORE_DATA, b"fir".to_vec()));
        assert_eq!(read(&l, hs, 64), (NO_ERROR, b"st".to_vec()));
        assert_eq!(read(&l, hs, 64), (NO_ERROR, b"second".to_vec()));
        // Non-blocking and empty.
        assert_eq!(l.dos_set_nph_state(hs, NP_NOWAIT | NP_READMODE_MESSAGE), NO_ERROR);
        assert_eq!(read(&l, hs, 64).0, ERROR_NO_DATA);
        assert_eq!(l.dos_set_nph_state(hs, NP_READMODE_MESSAGE), NO_ERROR);
        assert_eq!(l.dos_set_nph_state(hs, 0x0001), ERROR_INVALID_PARAMETER);

        // Transaction: client asks, server answers.
        let srv = {
            let l = l.clone();
            std::thread::spawn(move || {
                let (rc, q) = read(&l, hs, 64);
                assert_eq!((rc, q.as_slice()), (NO_ERROR, &b"question"[..]));
                write(&l, hs, b"answer")
            })
        };
        assert_eq!(l.dos_transact_npipe(hc, BUF, 0, BUF2, 64, PCB), ERROR_BAD_FORMAT, "client in byte-read mode");
        assert_eq!(l.dos_set_nph_state(hc, NP_READMODE_MESSAGE), NO_ERROR);
        l.guest_write_bytes(BUF, b"question").unwrap();
        assert_eq!(l.dos_transact_npipe(hc, BUF, 8, BUF2, 64, PCB), NO_ERROR);
        assert_eq!(srv.join().unwrap(), NO_ERROR);
        assert_eq!(l.guest_read_bytes(BUF2, 6).unwrap(), b"answer");

        // Info, level 1.
        assert_eq!(l.dos_query_npipe_info(hs, 1, BUF2, 64), NO_ERROR);
        let info = l.guest_read_bytes(BUF2, 16).unwrap();
        assert_eq!(&info[..7], &[0x00, 0x10, 0x00, 0x10, 1, 1, 8]);
        assert_eq!(&info[7..16], b"\\PIPE\\RT\0");
        assert_eq!(l.dos_query_npipe_info(hs, 1, BUF2, 5), ERROR_BUFFER_OVERFLOW);
        assert_eq!(l.dos_query_npipe_info(hs, 2, BUF2, 4), NO_ERROR);
        assert_eq!(l.dos_query_npipe_info(hs, 3, BUF2, 64), ERROR_INVALID_LEVEL);

        // Server disconnects: the client's data is gone, it gets errors.
        assert_eq!(write(&l, hs, b"unread"), NO_ERROR);
        assert_eq!(l.dos_disconnect_npipe(hs), NO_ERROR);
        assert_eq!(l.dos_disconnect_npipe(hc), ERROR_BAD_PIPE);
        assert_eq!(read(&l, hc, 64).0, ERROR_PIPE_NOT_CONNECTED);
        assert_eq!(write(&l, hc, b"x"), ERROR_BROKEN_PIPE);
        assert_eq!(l.dos_peek_npipe(hs, BUF2, 16, PCB, PAVAIL, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_STATE_DISCONNECTED));
        assert_eq!(read(&l, hs, 64).0, ERROR_PIPE_NOT_CONNECTED);
        assert_eq!(l.dos_close(hc), NO_ERROR);

        // Listen again for a new client, which then closes: closing state.
        let hc2 = connect(&l, hs, "\\PIPE\\RT", OPEN_ACCESS_READWRITE);
        assert_eq!(l.dos_close(hc2), NO_ERROR);
        assert_eq!(l.dos_peek_npipe(hs, BUF2, 16, PCB, PAVAIL, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PSTATE), Some(NP_STATE_CLOSING));
        assert_eq!(read(&l, hs, 64), (NO_ERROR, vec![]), "end of data");
        assert_eq!(write(&l, hs, b"x"), ERROR_BROKEN_PIPE);
        assert_eq!(l.dos_connect_npipe(hs), ERROR_BROKEN_PIPE);
        assert_eq!(l.dos_close(hs), NO_ERROR);
    }

    /// A WE program's buffers in the reservation area (round forty-two):
    /// messages as long as a pipe takes and rooms past 1 MB, read and
    /// written where they are. A message longer than its reader's room
    /// gives its first part, one a pipe does not take sends nothing, and
    /// a room that is not all the program's takes no message.
    #[test]
    fn pipes_reach_buffers_in_the_area() {
        use super::super::constants::{PAG_COMMIT, PAG_READ, PAG_WRITE};
        const MESSAGE: u32 = npipe::MAX_MESSAGE as u32;
        const ROOM: u32 = 2 * MESSAGE;
        let (l, _d) = loader();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let l = Arc::new(l);
        let area = |len: u32| {
            let mut at = 0u64;
            assert_eq!(l.ext_alloc_mem(u64::from(len), PAG_COMMIT | PAG_READ | PAG_WRITE, |va| { at = va; true }), NO_ERROR);
            at
        };
        let (question, answer, places) = (area(ROOM), area(ROOM), area(0x1000));
        let wide = GuestPtr::wide;
        let count = || l.read_at::<u32>(wide(places)).unwrap();
        let bytes = |at: u64, n: u32| l.read_bytes_at(wide(at), n as usize).unwrap();
        let long: Vec<u8> = (0..MESSAGE).map(|i| (i % 251) as u8).collect();
        l.write_bytes_at(wide(question), &long).unwrap();

        let hs = create(&l, "\\PIPE\\AREA", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1).unwrap();
        let hc = connect(&l, hs, "\\PIPE\\AREA", OPEN_ACCESS_READWRITE);
        assert_eq!(l.dos_set_nph_state(hc, NP_READMODE_MESSAGE), NO_ERROR);

        // The longest message there and back, into rooms of twice as much.
        let srv = {
            let (l, long) = (l.clone(), long.clone());
            std::thread::spawn(move || {
                let end = l.np_end(hs).unwrap().0;
                let got = end.conn().unwrap().read(ROOM as usize, true, false, &|| false).unwrap().data;
                assert!(got == long, "{} bytes asked", got.len());
                let turned: Vec<u8> = got.iter().rev().copied().collect();
                l.np_write(&end, OPEN_ACCESS_READWRITE, &turned)
            })
        };
        assert_eq!(l.dos_transact_npipe_at(hc, wide(question), MESSAGE, wide(answer), ROOM, wide(places)), NO_ERROR);
        assert_eq!(srv.join().unwrap(), Ok(MESSAGE));
        assert_eq!(count(), MESSAGE);
        assert!(bytes(answer, MESSAGE).iter().eq(long.iter().rev()));

        // DosWrite of it, peeked at whole, read in two parts.
        let writer = { let l = l.clone(); std::thread::spawn(move || l.dos_write_at(hc, wide(question), MESSAGE, wide(places + 8))) };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert_eq!(l.dos_peek_npipe_at(hs, wide(answer), ROOM, wide(places), wide(places + 12), wide(places + 16)), NO_ERROR);
            if count() == MESSAGE { break; }
            assert!(Instant::now() < deadline, "peeked {}", count());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(bytes(answer, MESSAGE) == long);
        assert_eq!(l.read_at::<u32>(wide(places + 16)), Some(NP_STATE_CONNECTED));
        assert_eq!(writer.join().unwrap(), NO_ERROR);
        assert_eq!(l.dos_read_at(hs, wide(answer), 100, wide(places)), ERROR_MORE_DATA);
        assert_eq!((count(), bytes(answer, 100)), (100, long[..100].to_vec()), "the first part of a longer message");
        assert_eq!(l.dos_read_at(hs, wide(answer), ROOM, wide(places)), NO_ERROR);
        assert_eq!(count(), MESSAGE - 100);
        assert!(bytes(answer, MESSAGE - 100) == long[100..]);

        // A byte more than a message holds is refused, not sent as two.
        assert_eq!(l.dos_write_at(hc, wide(question), MESSAGE + 1, wide(places)), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_transact_npipe_at(hc, wide(question), MESSAGE + 1, wide(answer), 16, wide(places)), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_peek_npipe_at(hs, wide(answer), 16, wide(places), wide(0), wide(0)), NO_ERROR);
        assert_eq!(count(), 0, "nothing was sent");

        // A room running past the block's end takes nothing.
        l.write_bytes_at(wide(question), b"kept").unwrap();
        assert_eq!(l.dos_write_at(hc, wide(question), 4, wide(0)), NO_ERROR);
        for room in [wide(places + 0x800), wide(0x7000_0000_0000)] {
            assert_eq!(l.dos_read_at(hs, room, 0x1000, wide(places)), ERROR_INVALID_PARAMETER);
        }
        assert_eq!(l.dos_read_at(hs, wide(answer), ROOM, wide(places)), NO_ERROR);
        assert_eq!((count(), bytes(answer, 4)), (4, b"kept".to_vec()));
        // DosCallNPipe's name and rooms there too; no such pipe.
        l.write_bytes_at(wide(places + 0x100), b"\\PIPE\\NOBODY\0").unwrap();
        assert_eq!(l.dos_call_npipe_at(wide(places + 0x100), wide(question), 4, wide(answer), ROOM, wide(places), 1), ERROR_FILE_NOT_FOUND);
        for h in [hc, hs] { assert_eq!(l.dos_close(h), NO_ERROR); }
    }

    /// Byte pipes: data flows as a stream; access directions are enforced;
    /// non-blocking connect listens.
    /// Raw records: what DosRawWriteNPipe writes arrives as messages, and
    /// DosRawReadNPipe gives messages back as records (unverified format).
    #[test]
    fn raw_reads_and_writes() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let hs = create(&l, "\\PIPE\\RAW", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1).unwrap();
        let hc = connect(&l, hs, "\\PIPE\\RAW", OPEN_ACCESS_READWRITE);
        let records = b"\x02\x00hi\x00\x00\x03\x00abc";
        l.guest_write_bytes(BUF, records).unwrap();
        assert_eq!(l.dos_raw_write_npipe(hc, BUF, records.len() as u32, PCB), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PCB), Some(records.len() as u32));
        assert_eq!(read(&l, hs, 64), (NO_ERROR, b"hi".to_vec()), "one message per record");
        assert_eq!(l.dos_raw_read_npipe(hs, BUF2, 64, PCB), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(PCB), Some(7));
        assert_eq!(l.guest_read_bytes(BUF2, 7).unwrap(), b"\x00\x00\x03\x00abc");
        // A record running past the buffer writes nothing.
        l.guest_write_bytes(BUF, b"\x01\x00x\x09\x00ab").unwrap();
        assert_eq!(l.dos_raw_write_npipe(hc, BUF, 7, PCB), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_peek_npipe(hs, BUF2, 16, PCB, PAVAIL, PSTATE), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(PAVAIL), Some(0));
        // A cut record: ERROR_MORE_DATA, the rest as the next record.
        assert_eq!(write(&l, hc, b"abcdef"), NO_ERROR);
        assert_eq!(l.dos_raw_read_npipe(hs, BUF2, 4, PCB), ERROR_MORE_DATA);
        assert_eq!(l.guest_read_bytes(BUF2, 4).unwrap(), b"\x02\x00ab");
        assert_eq!(l.dos_raw_read_npipe(hs, BUF2, 64, PCB), NO_ERROR);
        assert_eq!(l.guest_read_bytes(BUF2, 6).unwrap(), b"\x04\x00cdef");
        assert_eq!(l.dos_raw_read_npipe(0x7777, BUF2, 64, PCB), ERROR_BAD_PIPE);
    }

    #[test]
    fn byte_pipe_and_access() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let hs = create(&l, "\\PIPE\\IN", NP_ACCESS_INBOUND, NP_NOWAIT | 1).unwrap();
        assert_eq!(l.dos_connect_npipe(hs), ERROR_PIPE_NOT_CONNECTED, "non-blocking");
        let hc = open(&l, "\\PIPE\\IN", OPEN_ACCESS_WRITEONLY).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while l.dos_connect_npipe(hs) != NO_ERROR {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(write(&l, hc, b"ab"), NO_ERROR);
        assert_eq!(write(&l, hc, b"cd"), NO_ERROR);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while got.len() < 4 {
            assert!(Instant::now() < deadline);
            let (rc, d) = read(&l, hs, 64);
            assert!(rc == NO_ERROR || rc == ERROR_NO_DATA);
            got.extend(d);
        }
        assert_eq!(got, b"abcd");
        // Code review 2026-12-04: a read into a buffer the program may not
        // write fails without taking the data.
        assert_eq!(write(&l, hc, b"ef"), NO_ERROR);
        assert_eq!(l.dos_read(hs, 0xFFFF_F000, 64, PCB), ERROR_INVALID_PARAMETER);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while got.len() < 2 {
            assert!(Instant::now() < deadline);
            got.extend(read(&l, hs, 64).1);
        }
        assert_eq!(got, b"ef", "still there");
        assert_eq!(write(&l, hs, b"x"), ERROR_ACCESS_DENIED, "inbound: server only reads");
        assert_eq!(read(&l, hc, 4).0, ERROR_ACCESS_DENIED, "inbound: client only writes");
        assert_eq!(l.dos_set_nph_state(hs, NP_READMODE_MESSAGE), ERROR_INVALID_PARAMETER, "byte pipe");
        assert_eq!(l.dos_transact_npipe(hc, BUF, 1, BUF2, 1, PCB), ERROR_ACCESS_DENIED, "a one-way pipe's client");
    }

    /// DosWaitNPipe times out until an instance listens; DosCallNPipe does
    /// the whole exchange.
    #[test]
    fn wait_and_call() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        put(&l, NAME, "\\PIPE\\NONE");
        assert_eq!(l.dos_wait_npipe(NAME, 10), ERROR_FILE_NOT_FOUND);
        put(&l, NAME, "\\QUEUES\\X");
        assert_eq!(l.dos_wait_npipe(NAME, 10), ERROR_BAD_PIPE);
        let hs = create(&l, "\\PIPE\\CALL", NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1).unwrap();
        put(&l, NAME, "\\PIPE\\CALL");
        assert_eq!(l.dos_wait_npipe(NAME, 20), ERROR_SEM_TIMEOUT);
        let server = {
            let l = l.clone();
            std::thread::spawn(move || {
                assert_eq!(l.dos_connect_npipe(hs), NO_ERROR);
                let (rc, q) = read(&l, hs, 64);
                assert_eq!(rc, NO_ERROR);
                let mut reply = b"re:".to_vec();
                reply.extend(q);
                assert_eq!(write(&l, hs, &reply), NO_ERROR);
            })
        };
        assert_eq!(l.dos_wait_npipe(NAME, NP_INDEFINITE_WAIT), NO_ERROR);
        let name = put(&l, 0x3200, "\\PIPE\\CALL");
        l.guest_write_bytes(BUF, b"hi").unwrap();
        assert_eq!(l.dos_call_npipe(name, BUF, 2, BUF2, 3, PCB, 1000), ERROR_MORE_DATA, "reply too long");
        assert_eq!(l.guest_read_bytes(BUF2, 3).unwrap(), b"re:");
        server.join().unwrap();
    }

    /// A message pipe `name` with both its ends, the client's in
    /// message-read mode; the server's does not wait. The client is
    /// connected as soon as its DosOpen returns.
    fn message_pair(l: &Loader, name: &str, access: u32) -> (u32, u32) {
        let hs = create(l, name, access, NP_NOWAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1).unwrap();
        assert_eq!(l.dos_connect_npipe(hs), ERROR_PIPE_NOT_CONNECTED);
        let hc = open(l, name, OPEN_ACCESS_READWRITE).unwrap();
        assert_eq!(l.dos_connect_npipe(hs), NO_ERROR, "connected with the client's open");
        assert_eq!(l.dos_set_nph_state(hc, NP_READMODE_MESSAGE), NO_ERROR);
        (hs, hc)
    }

    /// Round 6c: each way a pipe call cannot go on has the error its page
    /// gives it.
    #[test]
    fn a_pipe_says_why_a_call_cannot_go_on() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let ask = |h| l.dos_transact_npipe(h, BUF, 1, BUF2, 64, PCB);
        let peek = |h| l.dos_peek_npipe(h, BUF2, 64, PCB, PAVAIL, PSTATE);

        // One-way pipes, from the client's side and the server's.
        for (name, access, looks) in [("\\PIPE\\W\\IN", NP_ACCESS_INBOUND, ERROR_ACCESS_DENIED), ("\\PIPE\\W\\OUT", NP_ACCESS_OUTBOUND, NO_ERROR)] {
            let (hs, hc) = message_pair(&l, name, access);
            assert_eq!((ask(hc), ask(hs), peek(hc), peek(hs)), (ERROR_ACCESS_DENIED, ERROR_BAD_FORMAT, looks, NO_ERROR), "{name}");
        }

        // The other end closed, with everything read and without.
        let (hs, hc) = message_pair(&l, "\\PIPE\\W\\GONE", NP_ACCESS_DUPLEX);
        assert_eq!(write(&l, hc, b"read"), NO_ERROR);
        assert_eq!(read(&l, hs, 64).0, NO_ERROR);
        assert_eq!(l.dos_close(hs), NO_ERROR);
        assert!(hears_the_close(&l, hc));
        assert_eq!((ask(hc), write(&l, hc, b"x")), (ERROR_BROKEN_PIPE, ERROR_BROKEN_PIPE));
        for looked_at in [false, true] {
            let name = format!("\\PIPE\\W\\LEFT{looked_at}");
            let (hs, hc) = message_pair(&l, &name, NP_ACCESS_DUPLEX);
            assert_eq!(write(&l, hc, b"never read"), NO_ERROR);
            // Still in the socket, or taken out of it by a look.
            if looked_at { assert_eq!(peek(hs), NO_ERROR); }
            assert_eq!(l.dos_close(hs), NO_ERROR);
            assert!(hears_the_close(&l, hc));
            assert_eq!((ask(hc), write(&l, hc, b"x")), (ERROR_DISCARDED, ERROR_DISCARDED), "{looked_at}");
        }

        // The server disconnects the client.
        let (hs, hc) = message_pair(&l, "\\PIPE\\W\\CUT", NP_ACCESS_DUPLEX);
        assert_eq!(l.dos_disconnect_npipe(hs), NO_ERROR);
        assert_eq!((ask(hc), ask(hs), peek(hc), peek(hs)), (ERROR_PIPE_NOT_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_PIPE_NOT_CONNECTED, NO_ERROR));

        // It closes or disconnects instead of answering.
        for closes in [true, false] {
            let (hs, hc) = message_pair(&l, &format!("\\PIPE\\W\\MUTE{closes}"), NP_ACCESS_DUPLEX);
            let l2 = l.clone();
            let server = std::thread::spawn(move || {
                let conn = l2.np_end(hs).unwrap().0.conn().unwrap();
                assert_eq!(conn.read(64, true, false, &|| false).unwrap().data.len(), 1);
                drop(conn);
                if closes { l2.dos_close(hs) } else { l2.dos_disconnect_npipe(hs) }
            });
            assert_eq!(ask(hc), ERROR_PIPE_NOT_CONNECTED, "closes: {closes}");
            assert_eq!(server.join().unwrap(), NO_ERROR);
        }

        // DosCallNPipe finds nobody to talk to in time: every instance has
        // its client, or the server does not listen.
        let (hs, _hc) = message_pair(&l, "\\PIPE\\W\\CALL", NP_ACCESS_DUPLEX);
        let name = put(&l, 0x3200, "\\PIPE\\W\\CALL");
        let call = || l.dos_call_npipe(name, BUF, 1, BUF2, 64, PCB, 30);
        assert_eq!(call(), ERROR_INTERRUPT);
        assert_eq!(l.dos_disconnect_npipe(hs), NO_ERROR);
        assert_eq!(call(), ERROR_PIPE_BUSY);
    }

    /// Round 6c: a thread that waits on a pipe goes on when another one
    /// closes the last handle of its end, not before.
    #[test]
    fn closing_a_pipe_ends_the_calls_that_wait_on_it() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        type Call = fn(&Loader, u32) -> u32;
        let reads: Call = |l, h| l.dos_read(h, BUF2, 64, PCB);
        let fills: Call = |l, h| loop {
            let rc = l.dos_write(h, BUF, 4096, 0);
            if rc != NO_ERROR { return rc; }
        };
        let asks: Call = |l, h| l.dos_transact_npipe(h, BUF, 1, BUF2, 64, PCB);
        let (_s1, reader) = message_pair(&l, "\\PIPE\\C\\READ", NP_ACCESS_DUPLEX);
        let (_s2, writer) = message_pair(&l, "\\PIPE\\C\\WRITE", NP_ACCESS_DUPLEX);
        let (_s3, asker) = message_pair(&l, "\\PIPE\\C\\ASK", NP_ACCESS_DUPLEX);
        let anonymous = || {
            assert_eq!(l.dos_create_pipe(PH, PAVAIL, 0), NO_ERROR);
            (l.guest_read::<u32>(PH).unwrap(), l.guest_read::<u32>(PAVAIL).unwrap())
        };
        let ((empty, _w), (_r, full)) = (anonymous(), anonymous());
        for (what, h, call) in [("a read", reader, reads), ("a write", writer, fills), ("a question", asker, asks),
                                ("an anonymous read", empty, reads), ("an anonymous write", full, fills)] {
            l.guest_write::<u32>(PSTATE, u32::MAX).unwrap();
            assert_eq!(l.dos_dup_handle(h, PSTATE), NO_ERROR);
            let twin = l.guest_read::<u32>(PSTATE).unwrap();
            let (done, ended) = std::sync::mpsc::channel();
            let l2 = l.clone();
            let t = std::thread::spawn(move || done.send(call(&l2, h)).unwrap());
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(l.dos_close(twin), NO_ERROR);
            assert!(ended.recv_timeout(Duration::from_millis(250)).is_err(), "{what} waits while a handle is left");
            assert_eq!(l.dos_close(h), NO_ERROR);
            assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(ERROR_INVALID_HANDLE), "{what}");
            t.join().unwrap();
        }
    }

    /// A server that closes its end lets the client go at once, whoever
    /// else looks at the end (the thread that accepted the client did, now
    /// and then).
    #[test]
    fn a_closed_server_end_lets_its_client_go() {
        let (l, _d) = loader();
        let (hs, hc) = message_pair(&l, "\\PIPE\\C\\HELD", NP_ACCESS_DUPLEX);
        let held = l.np_end(hs);
        assert_eq!(l.dos_close(hs), NO_ERROR);
        assert!(hears_the_close(&l, hc));
        assert_eq!(write(&l, hc, b"x"), ERROR_BROKEN_PIPE);
        drop(held);
    }

    /// Nothing else keeps the connection open once the client has its end: the
    /// thread that accepted it had a second descriptor for a moment more, and
    /// a question asked after the server closed went out (CI, 2027-01-02).
    /// Nor does the closed end count as one that is there: the name was taken.
    #[test]
    fn a_server_end_closed_at_once_is_closed() {
        // On one core, where the client goes on before that thread does, and
        // in a process of its own: one that another test starts has a copy of
        // every socket until it runs.
        const ALONE: &str = "NPIPE_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let cores = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).unwrap().trim();
            let core = cores.split(['-', ',']).next().unwrap();
            let out = std::process::Command::new("taskset").args(["-c", core]).arg(std::env::current_exe().unwrap())
                .args(["--exact", "loader::npipe_api::tests::a_server_end_closed_at_once_is_closed"]).env(ALONE, "1").output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        let (l, _d) = loader();
        for i in 0..300 {
            let (hs, hc) = message_pair(&l, "\\PIPE\\C\\ATONCE", NP_ACCESS_DUPLEX);
            assert_eq!(l.dos_close(hs), NO_ERROR);
            assert_eq!(l.dos_transact_npipe(hc, BUF, 1, BUF2, 64, PCB), ERROR_BROKEN_PIPE, "pipe {i}");
            assert_eq!(l.dos_close(hc), NO_ERROR);
        }
    }

    /// Review of round 6c: DosDisConnectNPipe hung as long as another thread
    /// waited to write to the client.
    #[test]
    fn a_disconnect_ends_the_servers_write() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let (hs, hc) = message_pair(&l, "\\PIPE\\C\\GONE", NP_ACCESS_DUPLEX);
        let (done, ended) = std::sync::mpsc::channel();
        let l2 = l.clone();
        let t = std::thread::spawn(move || loop {
            let rc = l2.dos_write(hs, BUF, 4096, 0);
            if rc != NO_ERROR { break done.send(rc).unwrap(); }
        });
        std::thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        assert_eq!(l.dos_disconnect_npipe(hs), NO_ERROR);
        assert!(start.elapsed() < Duration::from_secs(2), "it waited for the writer");
        let rc = ended.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!([ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED].contains(&rc), "{rc}");
        t.join().unwrap();
        while l.dos_read(hc, BUF2, 4096, PCB) == NO_ERROR && l.guest_read::<u32>(PCB) != Some(0) {}
        assert_eq!(l.dos_read(hc, BUF2, 4096, PCB), ERROR_PIPE_NOT_CONNECTED);
    }

    /// `DosResetBuffer` returns once the other end has read all, from both
    /// ends of a pipe opened by its name; not waiting for a handle that is
    /// closed meanwhile, or without a client.
    #[test]
    fn a_pipe_is_flushed_when_the_other_end_has_read() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let alone = create(&l, "\\PIPE\\F\\ALONE", NP_ACCESS_DUPLEX, NP_NOWAIT | 1).unwrap();
        assert_eq!(l.dos_reset_buffer(alone), NO_ERROR);
        let (hs, hc) = message_pair(&l, "\\PIPE\\F\\BOTH", NP_ACCESS_DUPLEX);
        for (from, to) in [(hs, hc), (hc, hs)] {
            assert_eq!(l.dos_reset_buffer(from), NO_ERROR);
            assert_eq!(write(&l, from, b"read me"), NO_ERROR);
            let (done, ended) = std::sync::mpsc::channel();
            let l2 = l.clone();
            let t = std::thread::spawn(move || done.send(l2.dos_reset_buffer(from)).unwrap());
            assert!(ended.recv_timeout(Duration::from_millis(100)).is_err(), "it waits");
            assert_eq!(read(&l, to, 64), (NO_ERROR, b"read me".to_vec()));
            assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(NO_ERROR));
            t.join().unwrap();
        }
        assert_eq!(write(&l, hc, b"never read"), NO_ERROR);
        let (done, ended) = std::sync::mpsc::channel();
        let l2 = l.clone();
        let t = std::thread::spawn(move || done.send(l2.dos_reset_buffer(hc)).unwrap());
        assert!(ended.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(l.dos_close(hc), NO_ERROR);
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)), Ok(ERROR_INVALID_HANDLE));
        t.join().unwrap();
    }

    /// A duplicated handle shares the end; the end closes with its last
    /// handle.
    #[test]
    fn dup_and_close() {
        let (l, _d) = loader();
        let l = Arc::new(l);
        let hs = create(&l, "\\PIPE\\DUP", NP_ACCESS_DUPLEX, 1).unwrap();
        let hc = connect(&l, hs, "\\PIPE\\DUP", OPEN_ACCESS_READWRITE);
        l.guest_write::<u32>(PCB, NEW_HANDLE_REQUEST).unwrap();
        assert_eq!(l.dos_dup_handle(hc, PCB), NO_ERROR);
        let hd = l.guest_read::<u32>(PCB).unwrap();
        assert_eq!(l.dos_close(hc), NO_ERROR);
        assert_eq!(write(&l, hd, b"via dup"), NO_ERROR);
        assert_eq!(read(&l, hs, 64), (NO_ERROR, b"via dup".to_vec()));
        assert_eq!(l.dos_close(hd), NO_ERROR);
        assert_eq!(read(&l, hs, 64), (NO_ERROR, vec![]), "the client end is closed");
    }

    /// A process that ends without closing the end it shares with another
    /// one leaves nothing for the server to wait for.
    #[test]
    fn the_end_of_a_process_settles_its_pipes() {
        let l = Loader::new_mock();
        let (server, parent) = npipe::Conn::pair();
        let (sock, unread) = parent.try_clone_end().unwrap();
        let spec = PipeSpec { name: "\\PIPE\\X".into(), open_mode: 2, pipe_mode: 1, cb_out: 64, cb_in: 64, timeout: 0 };
        let child = Arc::new(npipe::client_end(spec, 1, npipe::Conn::inherited(sock, unread).unwrap()));
        l.add_pipe_handle(PipeHandle { obj: PipeObject::Client(child.clone()), fh_state: 0 }).unwrap();
        server.write(b"taken", true, false, &|| false, &|_| false).unwrap();
        assert!(child.conn.has_unread());
        assert!(server.wait_until_read(&|| true).is_err());
        l.shared.end_pipes();
        assert_eq!(server.wait_until_read(&|| true), Ok(()));
    }
}
