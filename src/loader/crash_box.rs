// SPDX-License-Identifier: GPL-3.0-or-later

//! The crash box (ADR-0151): when a PM program ends because of an error it
//! did not handle, Warpine tells the user so in a message box of its own,
//! instead of the windows just vanishing.
//!
//! The box names the program, the error and the crash report's file
//! (`crash_dump.rs`), with Close and Show details; Show details opens a
//! second box with the fault's address and the registers. Close, Alt+F4
//! or Esc end it, and the process ends after it.
//!
//! The program's own threads cannot run it: the one that trapped is dead.
//! The crashing thread runs it on the host instead: a message queue of its
//! own (`CRASH_BOX_TID`), a message box built as `WinMessageBox` builds
//! one, and a loop that reads its messages as `WinGetMsg` does and passes
//! them to Warpine's built-in windows. The rest of the program waits.
//!
//! Shown only with a PM desktop; never for text-mode programs in a
//! terminal or headless runs. `WARPINE_CRASH_DIALOG=off` turns it off (the
//! test harness does, so a deliberate trap does not wait for a click).
//!
//! Unverified (Warpine's own): the wording, the buttons, which crashes show
//! it (CPU exceptions without a handler), and the details shown.

use super::constants::*;
use super::crash_dump::{CrashContext, CrashReport};
use super::mutex_ext::MutexExt;
use super::pm_msgbox::BoxSpec;
use super::ApiResult;
use super::missing::Why;
use crate::texts;

/// The pseudo thread id of the crash box's message queue: no vCPU has it.
pub const CRASH_BOX_TID: u32 = 0xFFFF_FF00;
/// The environment variable that turns the box off (`off`).
pub const CRASH_DIALOG_ENV: &str = "WARPINE_CRASH_DIALOG";
/// The buttons' values.
const ID_CLOSE: u32 = 1;
const ID_DETAILS: u32 = 2;
/// The longest the box waits for the user (then the process ends anyway).
const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(600);

/// The program's name as the box shows it: the executable's file name.
pub fn program_name(exe: &str) -> String {
    let base = exe.rsplit(['/', '\\']).next().unwrap_or(exe);
    if base.is_empty() { texts::CRASH_THE_PROGRAM.shown().to_string() } else { base.to_uppercase() }
}

/// The first box's text.
pub fn crash_summary(exe: &str, context: &CrashContext, dump_path: &str) -> String {
    let what = match context {
        CrashContext::GuestException { vector, fault_cs, fault_eip, .. } => texts::fill(
            texts::CRASH_AT.shown(), &[("what", &super::crash_dump::exception_name(*vector)), ("place", &format!("{fault_cs:04X}:{fault_eip:08X}"))]),
        CrashContext::TripleFault => texts::CRASH_TRIPLE_FAULT.shown().to_string(),
        CrashContext::UnhandledVmexit { description } | CrashContext::KvmRunError { description } => description.clone(),
        CrashContext::UnexpectedBreakpoint => texts::CRASH_BREAKPOINT.shown().to_string(),
        // Never shown: a requested dump ends nothing (DosDumpProcess).
        CrashContext::Requested => "a process dump it asked for".to_string(),
        CrashContext::PassedOn { exception, address } => texts::fill(
            texts::CRASH_PASSED_ON.shown(), &[("what", &format!("{} (0x{exception:08X})", super::crash_dump::xcpt_name(*exception))), ("place", &format!("{address:08X}"))]),
        CrashContext::MissingCall { call, why } => {
            let text = match why {
                Why::NoCall => &texts::CRASH_MISSING_CALL,
                Why::NoExport => &texts::CRASH_MISSING_EXPORT,
                Why::NoModule | Why::Circle => &texts::CRASH_MISSING_MODULE,
            };
            texts::fill(text.shown(), &[("call", call), ("version", &env!("CARGO_PKG_VERSION"))])
        }
    };
    texts::fill(texts::CRASH_SUMMARY.shown(), &[("program", &program_name(exe)), ("what", &what), ("file", &dump_path)])
}

/// The details box's text: the fault and the registers.
pub fn crash_details(r: &CrashReport) -> String {
    let regs = &r.regs;
    let mut out = String::new();
    if let CrashContext::GuestException { vector, error_code, fault_eip, fault_cs, fault_eflags } = &r.context {
        out.push_str(&format!("Exception {vector}: {}\nCS:EIP {fault_cs:04X}:{fault_eip:08X}  error code {error_code:08X}\nEFLAGS {fault_eflags:08X}\n",
                              super::crash_dump::exception_name(*vector)));
    }
    if r.wide {
        let named = [("RIP", regs.rip), ("RSP", regs.rsp), ("RAX", regs.rax), ("RBX", regs.rbx), ("RCX", regs.rcx),
                     ("RDX", regs.rdx), ("RSI", regs.rsi), ("RDI", regs.rdi), ("RBP", regs.rbp), ("CR2", r.sregs.cr2)];
        for pair in named.chunks(2) {
            out.push_str(&format!("{} {:016X}  {} {:016X}\n", pair[0].0, pair[0].1, pair[1].0, pair[1].1));
        }
        return out;
    }
    out.push_str(&format!(
        "EAX {:08X}  EBX {:08X}  ECX {:08X}  EDX {:08X}\nESI {:08X}  EDI {:08X}  EBP {:08X}  ESP {:08X}\nCR2 {:08X}",
        regs.rax as u32, regs.rbx as u32, regs.rcx as u32, regs.rdx as u32,
        regs.rsi as u32, regs.rdi as u32, regs.rbp as u32, regs.rsp as u32, r.sregs.cr2 as u32));
    out
}

/// `DosError`: windows for hard errors, of which Warpine has none.
pub const FERR_ENABLEHARDERR: u32 = 1;
/// `DosError`: no window when an exception ends the program.
pub const FERR_DISABLEEXCEPTION: u32 = 2;

/// Whether the environment asks for no box (`WARPINE_CRASH_DIALOG=off`).
fn turned_off(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("off") || v == "0")
}

impl super::Loader {
    /// DosError (ordinal 212): which errors of this process the user is
    /// told of. The switch for exceptions decides whether the crash box
    /// appears, beside the user's own `WARPINE_CRASH_DIALOG`; the crash
    /// report is written in any case.
    pub fn dos_error(&self, flags: u32) -> u32 {
        log::debug!("  DosError({:#x})", flags);
        if flags & !(FERR_ENABLEHARDERR | FERR_DISABLEEXCEPTION) != 0 { return ERROR_INVALID_PARAMETER; }
        self.shared.error_windows.store(flags, std::sync::atomic::Ordering::Release);
        NO_ERROR
    }

    /// An exception every handler of the chain passed on (ADR-0151
    /// addendum): its crash report, with the registers of its context
    /// record, written as a CPU exception's is, and the crash box shown.
    /// A signal (`XCPT_SIGNAL`) ends the program as asked, not on an
    /// error: no report. Called before the exception's records are freed.
    pub(crate) fn report_passed_on(&self, vcpu: &dyn super::vm_backend::VcpuBackend, vcpu_id: u32,
                                   exc_report: u32, ctx_record: u32) {
        let Some(exception) = self.guest_read::<u32>(exc_report.wrapping_add(ERR_NUM)) else { return };
        if exception == XCPT_SIGNAL { return; }
        let address = self.guest_read::<u32>(exc_report.wrapping_add(ERR_ADDR)).unwrap_or(0);
        let ctx = self.read_context_record(ctx_record);
        let mut report = self.collect_crash_report(vcpu, vcpu_id, CrashContext::PassedOn { exception, address });
        let r = &mut report.regs;
        (r.rax, r.rbx, r.rcx, r.rdx) = (ctx.eax.into(), ctx.ebx.into(), ctx.ecx.into(), ctx.edx.into());
        (r.rsi, r.rdi, r.rbp, r.rsp) = (ctx.esi.into(), ctx.edi.into(), ctx.ebp.into(), ctx.esp.into());
        (r.rip, r.rflags) = (ctx.eip.into(), ctx.eflags.into());
        // The context record's ESP is the guest's: read as it would
        // (code review 2026-12-04).
        report.stack_words = self.crash_stack_words(u64::from(ctx.esp));
        let path = self.dump_crash_report(&report);
        self.show_crash_box(&report, &path);
    }

    /// Whether the user (`WARPINE_CRASH_DIALOG` is `setting`) and the
    /// program (`DosError`) let the crash box appear.
    fn may_show_crash_box(&self, setting: Option<std::ffi::OsString>) -> bool {
        !turned_off(setting) && self.shared.error_windows.load(std::sync::atomic::Ordering::Acquire) & FERR_DISABLEEXCEPTION == 0
    }

    /// Show the crash box for `report` (written to `dump_path`), when the
    /// process has a PM desktop and the box is not turned off; returns when
    /// the user closed it. Not when the program turned it off (`DosError`).
    pub(crate) fn show_crash_box(&self, report: &CrashReport, dump_path: &str) {
        if !self.may_show_crash_box(std::env::var_os(CRASH_DIALOG_ENV)) { return; }
        if self.shared.window_mgr.lock_or_recover().gui_tx.is_none() { return; }
        let hmq = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.thread_queue(CRASH_BOX_TID).is_some() { return; }
            let hmq = wm.create_mq(self.process_codepage());
            wm.tid_to_hmq.insert(CRASH_BOX_TID, hmq);
            hmq
        };
        let summary = crash_summary(&report.exe_name, &report.context, dump_path);
        let buttons = vec![(ID_CLOSE, texts::CLOSE.shown().to_string()), (ID_DETAILS, texts::CRASH_DETAILS.shown().to_string())];
        if self.run_crash_box(hmq, &summary, buttons) == ID_DETAILS {
            self.run_crash_box(hmq, &crash_details(report), vec![(ID_CLOSE, texts::CLOSE.shown().to_string())]);
        }
        self.shared.window_mgr.lock_or_recover().destroy_mq(CRASH_BOX_TID, hmq);
    }

    /// One box of `text` with `buttons` (the first the default) on queue
    /// `hmq`, run to its
    /// end on this host thread; the value of the button that ended it
    /// (`MBID_CANCEL` for Close, Esc or a timeout).
    fn run_crash_box(&self, hmq: u32, text: &str, buttons: Vec<(u32, String)>) -> u32 {
        let spec = BoxSpec { style: MB_MOVEABLE | MB_ERROR, icon: SPTR_ICONERROR, hicon: 0, buttons, default: 0,
                             id_window: 0, notify: 0 };
        let ApiResult::DlgRunLoop { hwnd_dlg, .. } =
            self.message_box_spec(CRASH_BOX_TID, HWND_DESKTOP, texts::CRASH_TITLE.shown().to_string(), text, spec)
        else { return MBID_CANCEL };
        let start = std::time::Instant::now();
        loop {
            let dismissed = self.shared.window_mgr.lock_or_recover().get_window(hwnd_dlg).is_none_or(|w| w.dialog_dismissed);
            if dismissed || start.elapsed() > MAX_WAIT { break; }
            match self.take_message(CRASH_BOX_TID, 0, 0, 0, PM_REMOVE, false, false, false) {
                Some(super::pm_msgqueue::Taken::Message(m)) => {
                    let builtin = self.shared.window_mgr.lock_or_recover().get_window(m.hwnd).is_some_and(|w| w.pfn_wp == 0);
                    // As a modal dialog's loop passes them (vcpu.rs).
                    if builtin && !(m.msg == WM_PAINT && self.repaint_control(m.hwnd)) {
                        let _ = self.dispatch_builtin_control(m.hwnd, m.msg, m.mp1, m.mp2);
                    }
                }
                Some(super::pm_msgqueue::Taken::HitTest(a)) => {
                    self.shared.window_mgr.lock_or_recover().hit_test_answered(a.hwnd, super::pm_input::HT_NORMAL);
                }
                // Nothing sends to Warpine's own box; nothing waits for it.
                Some(super::pm_msgqueue::Taken::Sent(_)) => {}
                // No interest is set for Warpine's own box.
                Some(super::pm_msgqueue::Taken::AutoDispatch(..) | super::pm_msgqueue::Taken::CheckFilter) => {}
                None => {
                    // Wait for input as WinGetMsg does, a little at a time.
                    let mq = self.shared.window_mgr.lock_or_recover().get_mq(hmq);
                    let Some(mq) = mq else { break };
                    let (cond, lock) = { let q = mq.lock_or_recover(); (std::sync::Arc::clone(&q.cond), std::sync::Arc::clone(&q.lock)) };
                    let guard = lock.lock_or_recover();
                    let _ = cond.wait_timeout(guard, std::time::Duration::from_millis(50));
                }
            }
        }
        let (result, _) = self.shared.window_mgr.lock_or_recover().end_modal_dialog(hwnd_dlg);
        let _ = self.destroy_dialog(hwnd_dlg, result);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_names_the_program_the_error_and_the_report() {
        let ctx = CrashContext::GuestException { vector: 14, error_code: 4, fault_eip: 0x0001_2345, fault_cs: 0x5B,
                                                 fault_eflags: 0x202 };
        let s = crash_summary("/home/u/apps/myapp.exe", &ctx, "/home/u/.local/state/warpine/warpine-crash-7.txt");
        assert!(s.starts_with("MYAPP.EXE has ended because of an error it did not handle:"), "{s}");
        assert!(s.contains("at 005B:00012345"), "{s}");
        assert!(s.contains(super::super::crash_dump::exception_name(14)), "{s}");
        assert!(s.ends_with("warpine-crash-7.txt"), "{s}");
        assert_eq!(program_name("C:\\APPS\\X.EXE"), "X.EXE");
        let passed = CrashContext::PassedOn { exception: XCPT_ACCESS_VIOLATION, address: 0x0001_0040 };
        let s = crash_summary("x.exe", &passed, "r.txt");
        assert!(s.contains("XCPT_ACCESS_VIOLATION (0xC0000005) at 00010040, which its exception handlers passed on"), "{s}");
        assert_eq!(program_name(""), "The program");
        let missing = CrashContext::MissingCall { call: "PMGPI.366 GpiCorrelateChain".into(), why: Why::NoCall };
        let s = crash_summary("x.exe", &missing, "r.txt");
        assert!(s.contains(&format!("it called PMGPI.366 GpiCorrelateChain, which Warpine {} does not have.", env!("CARGO_PKG_VERSION"))), "{s}");
    }

    #[test]
    fn the_box_can_be_turned_off() {
        assert!(turned_off(Some("off".into())));
        assert!(turned_off(Some("OFF".into())));
        assert!(turned_off(Some("0".into())));
        assert!(!turned_off(Some("on".into())));
        assert!(!turned_off(None));
    }

    /// The program's own switch (`DosError`) holds beside the user's: the
    /// report is written, and no box waits on a desktop that is there.
    #[test]
    fn a_program_turns_its_box_off() {
        let loader = super::super::Loader::new_mock();
        let kept = || loader.shared.error_windows.load(std::sync::atomic::Ordering::Acquire);
        assert_eq!(kept(), FERR_ENABLEHARDERR, "both kinds shown at first");
        assert_eq!(loader.dos_error(4), ERROR_INVALID_PARAMETER);
        assert_eq!(kept(), FERR_ENABLEHARDERR, "a refused call changes nothing");
        assert_eq!(loader.dos_error(FERR_DISABLEEXCEPTION), NO_ERROR);
        assert_eq!(kept(), FERR_DISABLEEXCEPTION);
        assert!(!loader.may_show_crash_box(None));
        assert_eq!(loader.dos_error(FERR_ENABLEHARDERR), NO_ERROR);
        assert!(loader.may_show_crash_box(None) && !loader.may_show_crash_box(Some("off".into())));
    }

    /// Without a PM desktop nothing is shown and nothing waits.
    #[test]
    fn without_a_desktop_there_is_no_box() {
        let loader = super::super::Loader::new_mock();
        let report = CrashReport {
            upper: [0; 8],
            vcpu_id: 1, context: CrashContext::TripleFault, regs: Default::default(), wide: false, sregs: Default::default(),
            stack_words: vec![], code_bytes: vec![], code_addr: 0, exe_name: "A.EXE".into(),
            timestamp: std::time::SystemTime::now(), api_history: vec![], paging: super::super::paging::PagingStatus::Own,
        };
        loader.show_crash_box(&report, "/tmp/x.txt");
        assert!(loader.shared.window_mgr.lock_or_recover().thread_queue(CRASH_BOX_TID).is_none());
        assert!(crash_details(&report).contains("EAX 00000000"));
        // A WE program's registers, whole.
        let mut wide = CrashReport { wide: true, ..report };
        wide.regs.rsp = 0x200_0000_1000;
        let details = crash_details(&wide);
        assert!(details.contains("RSP 0000020000001000") && !details.contains("EAX"), "{details}");
    }
}
