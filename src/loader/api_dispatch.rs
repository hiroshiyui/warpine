// SPDX-License-Identifier: GPL-3.0-or-later

use super::constants::*;
use super::api_trace;
use super::api_registry;
use super::{ApiResult, ApiCallRecord};
use super::mutex_ext::MutexExt;
use super::vm_backend::VcpuBackend;
use tracing::{debug, warn};

/// The exit code of a process whose vCPU's registers could not be read.
const HOST_FAILURE_EXIT_CODE: u32 = 1;

/// A call whose vCPU failed on the host (its registers unreadable): the
/// process ends, never the host (ADR-0191).
pub(crate) fn host_failure() -> ApiResult {
    tracing::error!("the vCPU's registers could not be read; ending the process");
    ApiResult::ExitProcess(HOST_FAILURE_EXIT_CODE)
}

impl super::Loader {
    pub(crate) fn handle_api_call_ex(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> ApiResult {
        let Ok(regs) = vcpu.get_regs() else { return super::api_dispatch::host_failure() };
        let esp = regs.rsp;
        let ret_addr = self.guest_read::<u32>(esp as u32).unwrap_or(0);

        // OpenGL's calls are many and take doubles: they read their own
        // arguments and leave no trace but their own.
        if let Some(gl) = ordinal.checked_sub(OPENGL_BASE).filter(|_| ordinal < EGL_BASE) { return self.opengl_narrow(gl, esp as u32); }

        let api_name = api_trace::ordinal_to_name(ordinal);
        let api_mod  = api_trace::module_for_ordinal(ordinal);
        let _span = tracing::debug_span!(
            "api",
            vcpu   = vcpu_id,
            module = api_mod,
            ord    = ordinal,
            name   = api_name,
            eip    = ret_addr,
            esp    = esp as u32,
        ).entered();

        // Pre-read 10 stack args once (covers DosDevIOCtl's 9-arg maximum).
        // args[i] = guest u32 at ESP + 4 + i*4  (_System calling convention).
        let args: [u32; 10] = std::array::from_fn(|i| {
            self.guest_read::<u32>((esp + 4 + i as u64 * 4) as u32).unwrap_or(0)
        });

        // Always compute the formatted call string — used both for the strace
        // debug log and for the ring buffer (which must be populated regardless
        // of log level so crash dumps include the full recent call history).
        let call_str = api_trace::format_call(api_name, ordinal, &args,
            &|ptr| self.read_guest_string(ptr));

        if tracing::enabled!(tracing::Level::DEBUG) {
            debug!("{}", call_str);
        }

        let entry = api_registry::find(ordinal);
        let result = if (LIBUNI_BASE..PMMERGE_BASE).contains(&ordinal) && entry.is_some() {
            // One handler takes both widths' arguments (ADR-0234).
            let mut words = [0u64; super::libuni::ARGS];
            for (word, arg) in words.iter_mut().zip(args) { *word = u64::from(arg); }
            // UniStrfmon's, after its four words.
            let amount = |i: usize| {
                let at = u32::try_from(i.checked_mul(8)?).ok()?.checked_add(4 * (1 + 4))?.checked_add(esp as u32)?;
                self.guest_read::<f64>(at)
            };
            let rc = self.libuni(ordinal, words, &amount) as u32;
            self.check_call(vcpu_id, ordinal, super::table_checks::Watched::default(), Some(rc));
            ApiResult::Normal(rc)
        } else if let Some(entry) = entry {
            if super::tcpip32::is_tcpip32(ordinal) {
                self.tcpip32_enter(ordinal); // whose socket addresses it has (ADR-0182)
            }
            // What the call leaves behind is checked in debug builds
            // (ADR-0191 addendum, rule 5; ADR-0193 rule 8; ADR-0244 rule 4).
            let before = self.watch_call(vcpu_id, ordinal);
            let r = (entry.handler)(self, vcpu, vcpu_id, args);
            self.tell_h_errno(vcpu_id);
            self.check_call(vcpu_id, ordinal, before, if let ApiResult::Normal(rc) = &r { Some(*rc) } else { None });
            r
        } else {
            // Registry covers DOSCALLS, QUECALLS, NLS, and MDM.
            // Remaining subsystems use their own sub-dispatchers.
            match ordinal {
                o if (PMWIN_BASE..PMGPI_BASE).contains(&o) => {
                    self.handle_pmwin_call(vcpu, vcpu_id, o - PMWIN_BASE)
                }
                o if (PMGPI_BASE..KBDCALLS_BASE).contains(&o) => {
                    self.handle_pmgpi_call(vcpu, vcpu_id, o - PMGPI_BASE)
                }
                o if (KBDCALLS_BASE..VIOCALLS_BASE).contains(&o) => {
                    self.text_call_checked(vcpu_id, o, || self.handle_kbdcalls(vcpu, vcpu_id, o - KBDCALLS_BASE))
                }
                o if (VIOCALLS_BASE..SESMGR_BASE).contains(&o) => {
                    self.text_call_checked(vcpu_id, o, || self.handle_viocalls(vcpu, vcpu_id, o - VIOCALLS_BASE))
                }
                o if (MOUCALLS_BASE..PMSHAPI_BASE).contains(&o) => {
                    self.text_call_checked(vcpu_id, o, || self.handle_moucalls(vcpu, vcpu_id, o - MOUCALLS_BASE))
                }
                // A call of Warpine's own that ended (ADR-0246).
                o if let Some(name) = api_registry::retired(o) => {
                    warn!("{name} was called: it ended before Warpine 1.0, and the program needs a new build");
                    ApiResult::Normal(api_registry::RETIRED_ANSWER)
                }
                // A missing import that is to answer (ADR-0245).
                o if let Some(failure) = self.missing_answer(o) => ApiResult::Normal(failure),
                _ => {
                    // An entry point Warpine does not implement: the
                    // Control Program's modules return APIRET, so a clear
                    // error rather than NO_ERROR with outputs never written
                    // (code review 2026-12-03); the others return a BOOL or
                    // handle, where 0 is the failure.
                    warn!("[STUB] unimplemented API ordinal {} ({}) on VCPU {}", ordinal, api_name, vcpu_id);
                    ApiResult::Normal(if api_trace::returns_a_code(api_mod) { ERROR_INVALID_FUNCTION } else { super::libuni::unbuilt(ordinal) })
                }
            }
        };

        // What the windows are owed for a focus change this call made.
        let result = self.send_owed(vcpu_id, result, u64::from);

        let ret_val = match &result {
            ApiResult::Normal(v)               => { debug!(ret = v, "return"); *v }
            ApiResult::ExitThread(rc)          => { debug!(rc, "exit_thread"); *rc }
            ApiResult::ExitProcess(rc)         => { debug!(rc, "exit_process"); *rc }
            ApiResult::ExitListNext            => { debug!("exit_list_next"); 0 }
            ApiResult::Callback { wnd_proc, .. } => { debug!(wnd_proc, "callback"); 0 }
            ApiResult::WmCreateCallback { wnd_proc, .. } => { debug!(wnd_proc, "wm_create_callback"); 0 }
            ApiResult::MinMaxFrame { wnd_proc, .. } => { debug!(wnd_proc, "minmax_frame"); 0 }
            ApiResult::DlgRunLoop { dlg_proc, .. } => { debug!(dlg_proc, "dlg_run_loop"); 0 }
            ApiResult::DestroyWindows { wnd_proc, .. } => { debug!(wnd_proc, "destroy_windows"); 0 }
            ApiResult::CallChain(chain)        => { debug!(steps = chain.steps.len(), "call_chain"); 0 }
            ApiResult::ExceptionDispatch { handler_addr, .. } => {
                debug!(handler_addr, "exception_dispatch"); 0
            }
            ApiResult::Unwind(u)               => { debug!(target = u.target, "unwind"); 0 }
            ApiResult::Unhandled(report)       => { debug!(report, "unhandled"); 0 }
            ApiResult::CallbackFrames(q)       => { debug!(?q, "callback_frames"); 0 }
        };

        // A change of the active frame is the desktop server's before the
        // program goes on (ADR-0108).
        self.report_activation();

        // Push to ring buffer unconditionally (populated even in release/info builds).
        self.shared.api_ring.lock_or_recover().push(ApiCallRecord {
            ordinal,
            module: api_mod,
            name: api_name,
            call_str,
            ret_val: u64::from(ret_val),
            seq: 0, // overwritten by ApiRingBuffer::push()
        });

        result
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, ApiResult};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::constants::{KBDCALLS_BASE, VIOCALLS_BASE};

    /// Set up a minimal stack: fake return address at ESP, args at ESP+4, +8, …
    fn setup_stack(loader: &Loader, vcpu: &mut MockVcpu, esp: u32, args: &[u32]) {
        vcpu.regs.rsp = esp as u64;
        loader.guest_write::<u32>(esp, 0xCAFEBABE).unwrap(); // fake return address
        for (i, &arg) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, arg).unwrap();
        }
    }

    // ── KBDCALLS routing ─────────────────────────────────────────────────────

    /// DosFlatToSel / DosSelToFlat take EAX and answer in EAX, as Open
    /// Watcom's Far16 thunks call them; the stack is not read.
    #[test]
    fn flat_to_sel_and_back_go_through_eax() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        setup_stack(&loader, &mut vcpu, 0x1000, &[0xDEAD_BEEF]);
        vcpu.regs.rax = 0x001C_2699;
        let r = loader.handle_api_call_ex(&mut vcpu, 0, 425);
        assert!(matches!(r, ApiResult::Normal(v) if v == 0x00E7_2699), "the LDT tile of 0x1C0000, (0x1C << 3) | 7");
        vcpu.regs.rax = 0x00E7_2699;
        let r = loader.handle_api_call_ex(&mut vcpu, 0, 426);
        assert!(matches!(r, ApiResult::Normal(0x001C_2699)));
    }

    #[test]
    fn test_dispatch_routes_kbdcalls_kbd_get_status() {
        // KbdGetStatus = KBDCALLS_BASE + 10
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp = 0x1000u32;
        let p_status = 0x2000u32;
        // Pascal: ESP+4=hkbd=0, ESP+8=pStatus
        setup_stack(&loader, &mut vcpu, esp, &[0, p_status]);
        loader.guest_write::<u16>(p_status, 10).unwrap();
        let result = loader.handle_api_call_ex(&mut vcpu, 0, KBDCALLS_BASE + 10);
        assert!(matches!(result, ApiResult::Normal(0)));
        // KBDINFO.cb field should be 10
        assert_eq!(loader.guest_read::<u16>(p_status), Some(10));
    }

    // ── VIOCALLS routing ─────────────────────────────────────────────────────

    #[test]
    fn test_dispatch_routes_viocalls_vio_get_cur_type() {
        // VioGetCurType = VIOCALLS_BASE + 27
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp = 0x1000u32;
        let p_cur_data = 0x2000u32;
        // Pascal: ESP+4=hvio=0, ESP+8=pCurData
        setup_stack(&loader, &mut vcpu, esp, &[0, p_cur_data]);
        let result = loader.handle_api_call_ex(&mut vcpu, 0, VIOCALLS_BASE + 27);
        assert!(matches!(result, ApiResult::Normal(0)));
    }

    // ── DOSCALLS registry routing ────────────────────────────────────────────

    #[test]
    fn test_dispatch_routes_doscalls_query_h_type() {
        // DosQueryHType = ordinal 224
        // _System: args[0]=hfile, args[1]=pType, args[2]=pAttr at ESP+4, +8, +12
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp = 0x1000u32;
        let p_type = 0x2000u32;
        let p_attr = 0x2004u32;
        setup_stack(&loader, &mut vcpu, esp, &[0, p_type, p_attr]); // hfile=0 (stdin)
        let result = loader.handle_api_call_ex(&mut vcpu, 0, 224);
        assert!(matches!(result, ApiResult::Normal(0)));
        assert_eq!(loader.guest_read::<u32>(p_type), Some(1)); // stdin = char device
    }

    // ── Unknown ordinal ──────────────────────────────────────────────────────

    #[test]
    fn test_dispatch_unknown_ordinal_returns_ok() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp = 0x1000u32;
        setup_stack(&loader, &mut vcpu, esp, &[]);
        // 50000 is outside all known subsystem ranges
        let result = loader.handle_api_call_ex(&mut vcpu, 0, 50000);
        assert!(matches!(result, ApiResult::Normal(0)));
    }

    /// A call of LIBUNI that is not built says so; one that gives a count
    /// or a pointer has 0 for it, and so has a thunk no import has.
    #[test]
    fn libunis_missing_calls_fail() {
        use super::super::constants::{LIBUNI_BASE, STUB_AREA_SIZE};
        const ULS_NOTIMPLEMENTED: u32 = 0x2040C;
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        setup_stack(&loader, &mut vcpu, 0x1000, &[0; 6]);
        let mut call = |ordinal: u32| match loader.handle_api_call_ex(&mut vcpu, 0, ordinal) { ApiResult::Normal(v) => v, _ => panic!("no result") };
        for n in [152, 153, 154, 155] { assert_eq!(call(LIBUNI_BASE + n), ULS_NOTIMPLEMENTED, "LIBUNI.{n}"); }
        // UniGetOverride, which no public text describes, and none at all.
        assert_eq!([call(LIBUNI_BASE + 72), call(STUB_AREA_SIZE - 1)], [0, 0]);
    }
}
