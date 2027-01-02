// SPDX-License-Identifier: GPL-3.0-or-later
//! Every kind of call Warpine makes into a program, and what it is for a
//! WE program (round thirty; the other direction is `we_calls.rs`, the
//! calls a WE program may make).
//!
//! A call into a WE program is a System V call into 64-bit code
//! (`vcpu.rs`'s `set_up_guest_call`, ADR-0188): its arguments whole in
//! registers and on the stack, a pointer at 8 bytes, a structure at the
//! program's layout. The code that makes each kind is spread over the
//! modules of what it belongs to; this table names them all in one
//! place, each with how a WE program gets it and the sample check that
//! shows it:
//!
//! * [`We::Made`]: made for a WE program, with its [`Check`];
//! * [`We::Refused`]: a WE program cannot set it up, and the reason;
//! * [`We::NotReached`]: code of the 32-bit or 16-bit world only, and
//!   what a WE program has in its place.
//!
//! The tests hold the table to the code: every hook kind
//! (`pm_hook::KNOWN_HOOKS`), every owner call (`OwnerCallKind`) and every
//! result that enters the program (`ApiResult`) has its row, by matches
//! the compiler keeps whole; every module that builds a call step is
//! named by a row; every row's code and every check's text exist. A new
//! kind fails them until it is decided here. The module is built for the
//! tests only: it decides nothing at run time (`called_hook_kind` is the
//! rule `WinSetHook` applies, held to this table).

use super::pm_hook::*;
use super::pm_owner::OwnerCallKind;
use super::ApiResult;

/// What shows a kind made for a WE program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    /// A check of a sample built as a WE program: its source under
    /// `samples/`, and the check's text.
    Sample(&'static str, &'static str),
    /// No check of its own, and why one of another row shows it: the
    /// same frame and arguments that are values, or a structure laid out
    /// alike at both widths.
    Shared(&'static str),
}

/// What a kind of call is for a WE program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum We {
    Made(Check),
    Refused(&'static str),
    NotReached(&'static str),
}

/// One kind of call into a program.
pub(crate) struct CallIn {
    pub name: &'static str,
    /// The source file under `src/loader/` that makes it, and text of
    /// that file at the place.
    pub made_in: (&'static str, &'static str),
    /// What the program is given.
    pub given: &'static str,
    pub we: We,
}

const fn made(name: &'static str, made_in: (&'static str, &'static str), given: &'static str, sample: &'static str,
              text: &'static str) -> CallIn {
    CallIn { name, made_in, given, we: We::Made(Check::Sample(sample, text)) }
}

const fn shared(name: &'static str, made_in: (&'static str, &'static str), given: &'static str, why: &'static str) -> CallIn {
    CallIn { name, made_in, given, we: We::Made(Check::Shared(why)) }
}

const fn refused_hook(name: &'static str) -> CallIn {
    CallIn { name, made_in: ("pm_hook.rs", "fn called_hook_kind"), given: "nothing: WinSetHook refuses it",
             we: We::Refused(NEVER_CALLED) }
}

/// The sample check that shows the refusals.
const REFUSED_CHECK: (&str, &str) = (CALLIN, "the seven hook kinds Warpine calls for no program are refused by name");

/// Why `WinSetHook` refuses a WE program the kinds Warpine calls for no
/// program: a 32-bit program's is stored and never called, which a new
/// platform need not copy, and a kind Warpine comes to call stays
/// refused until its arguments are decided at 64 bits.
pub(crate) const NEVER_CALLED: &str = "Warpine calls this hook for no program; WinSetHook fails with PMERR_INVALID_PARAMETERS";

const VALUES: &str = "values only, in the frame every call shares (set_up_guest_call)";

const CALLIN: &str = "we_callin_test/we_callin_test.c";
const PM: &str = "we_pm_test/we_pm_test.c";
const CONTROLS: &str = "we_pm_controls/we_pm_controls.c";
const INPUT: &str = "we_input_test/we_input_test.c";
const CNR: &str = "we_cnr_test/we_cnr_test.c";
const HELLO: &str = "we_hello/we_hello.c";
const XCPT: &str = "we_xcpt_test/we_xcpt_test.c";
const DLL: &str = "we_dll_test/we_dll_test.c";
const THREAD_END: &str = "thread_end_test/thread_end_test.c";

/// The kinds, by where they come from: the process and its threads, PM's
/// messages, hooks, the calls a control makes on its owner, SOM.
pub(crate) static CALLS_IN: &[CallIn] = &[
    // ── The process, its threads, modules and exceptions ──
    made("program entry", ("we_thread.rs", "fn create_initial_vcpu_we"), "the module handle, 0, the environment, the command line",
         HELLO, "the program's name is argv[0]"),
    made("_DLL_InitTerm before the entry", ("warpine_api.rs", "fn start_process"), "the module handle, 0",
         DLL, "the DLL initialized once, before the program"),
    made("_DLL_InitTerm at DosLoadModule and DosFreeModule", ("module_load.rs", "fn init_chain"), "the module handle, 0 or 1",
         DLL, "its _DLL_InitTerm got its module handle"),
    made("_DLL_InitTerm at WinLoadLibrary and WinDeleteLibrary", ("module_load.rs", "fn init_chain"),
         "the module handle, 0 or 1", DLL, "its _DLL_InitTerm got the HLIB"),
    made("thread function", ("doscalls.rs", "fn create_thread"), "DosCreateThread's parameter, whole",
         HELLO, "DosCreateThread runs a WE thread"),
    made("exit-list routine", ("exitlist.rs", "fn call_we_from_initial_stack"), "the termination code",
         HELLO, "DosExitList adds an exit routine"),
    made("routine at a thread's end", ("exitlist.rs", "fn call_we_from_initial_stack"), "WrpAtThreadEnd's argument, whole",
         THREAD_END, "a thread that returns runs its routines, the newest first"),
    made("exception handler", ("we_xcpt.rs", "fn we_call_handler"),
         "the report, the registration record, the context (64-bit records below the red zone), 0",
         XCPT, "DosRaiseException returns after a continue"),
    made("exception handler at an unwind", ("we_xcpt.rs", "fn we_unwind_exception"), "as a handler, EH_UNWINDING set",
         XCPT, "DosUnwindException unwinds the inner handler"),
    made("exception handler for a signal", ("signals.rs", "SignalAction::We"), "as a handler, XCPT_SIGNAL",
         XCPT, "a signal reaches the handler"),
    CallIn { name: "32-bit exception dispatch and unwind", made_in: ("seh.rs", "fn chain_dispatch"),
             given: "four pointers to 32-bit records, a 32-bit frame",
             we: We::NotReached("a WE program's handlers are called by we_xcpt.rs; we_return ends a process that would get this") },
    CallIn { name: "REXX handlers", made_in: ("rexxapi.rs", "CallStep::hook(proc_addr, args"),
             given: "32-bit arguments", we: We::NotReached("REXX has no row in WE_CALLS: a WE program can register none") },

    // ── PM: messages to the program's procedures ──
    made("sent message", ("pm_message.rs", "fn win_send_msg"), "hwnd, msg, both MPARAMs whole; the MRESULT whole back",
         PM, "WinSendMsg: MPARAMs in, the MRESULT back"),
    made("message sent by WinSendDlgItemMsg", ("pm_dialog.rs", "we_exec::mparam(3, mp1)"), "as a sent message",
         CALLIN, "WinSendDlgItemMsg: MPARAMs of 64 bits in, the MRESULT whole back"),
    made("dispatched message", ("pm_message.rs", "qmsg_mparams([mp1, mp2])"), "the 64-bit QMSG's hwnd, msg and MPARAMs",
         PM, "the posted message through WinGetMsg / WinDispatchMsg"),
    made("message sent to another thread's window", ("pm_send.rs", "CallStep::send_whole"), "as a sent message",
         CONTROLS, "WinSendMsg to another thread's window: MPARAMs past 32 bits, whole"),
    made("message another program sent", ("pm_remote.rs", "fn run_sent"), "MPARAMs whole (desktop protocol 30), the MRESULT whole back",
         "we_xproc_test/we_xproc_test.c", "WinSendMsg to another WE program: both parameters whole"),
    made("message dispatched by interest", ("pm_msgqueue.rs", "fn auto_dispatch"), "as a dispatched message",
         CALLIN, "a message of SMI_AUTODISPATCH goes to the procedure, the loop gets the next"),
    made("WM_CREATE", ("vcpu.rs", "create.words_we("), "mp1 the control data, mp2 a 64-bit CREATESTRUCT below the caller's stack",
         PM, "... with a 64-bit CREATESTRUCT in mp2"),
    made("WM_CREATE for a dialog template's window of the program's class", ("pm_dlgbuild.rs", "fn dialog_item_chain"),
         "as WM_CREATE", INPUT, "WM_CREATE for a dialog item of the program's class, its 64-bit CREATESTRUCT"),
    made("WM_CREATE for a notebook page dialog's item of the program's class", ("pm_dlgbuild.rs", "fn dialog_item_setup"),
         "as WM_CREATE", CALLIN, "a notebook page's item gets WM_CREATE: its 64-bit CREATESTRUCT and control data"),
    made("WM_SUBSTITUTESTRING for WinSubstituteStrings", ("pm_subst.rs", "CallStep::send"), "values; the string's address whole back",
         "pm_dlgloop_test/pm_dlgloop_test.c", "WinSubstituteStrings gives the length"),
    made("WM_SUBSTITUTESTRING for a dialog template's texts", ("pm_dlgbuild.rs", "WM_SUBSTITUTESTRING, digit.into()"), "as for the call",
         "pm_dlgloop_test/pm_dlgloop_test.c", "an item's text has the procedure's parts"),
    made("WM_MINMAXFRAME", ("pm_minmax.rs", "fn send_minmax"), "mp1 an SWP below the caller's stack",
         CALLIN, "WinSetWindowPos(SWP_MAXIMIZE) asks the client: WM_MINMAXFRAME with its SWP"),
    made("WM_MINMAXFRAME from WinSetMultWindowPos", ("pm_frame.rs", "ChainThen::MultMinMax"), "as WM_MINMAXFRAME, in a chain",
         CALLIN, "WinSetMultWindowPos asks it too, in a chain of calls"),
    made("WM_ADJUSTWINDOWPOS", ("pm_place.rs", "WM_ADJUSTWINDOWPOS, swp_words("), "mp1 an SWP below the caller's stack, read back",
         CALLIN, "WM_ADJUSTWINDOWPOS: the procedure's SWP is the window's place"),
    made("WM_CALCVALIDRECTS", ("pm_place.rs", "WM_CALCVALIDRECTS, block"), "mp1 two RECTLs, mp2 an SWP, below the caller's stack",
         CALLIN, "WM_CALCVALIDRECTS: the old and the new rectangle and the SWP"),
    made("WM_WINDOWPOSCHANGED", ("pm_place.rs", "WM_WINDOWPOSCHANGED, block"), "mp1 two SWPs below the caller's stack",
         CALLIN, "WM_WINDOWPOSCHANGED: the new and the old SWP"),
    made("the clipboard's messages", ("pm_clipboard.rs", "fn clip_steps"), "the format, 0",
         "pm_clipshare_test/pm_clipshare_test.c", "a promised format arrives when it is read"),
    made("WM_DESTROY", ("pm_destroy.rs", "fn call_args"), "hwnd, WM_DESTROY, 0, 0", PM, "WinDestroyWindow calls WM_DESTROY"),
    made("dialog procedure in a modal loop", ("vcpu.rs", "fn dispatch_dlg_message"), "as a dispatched message",
         CONTROLS, "BM_CLICK, WM_COMMAND and WinDismissDlg's result from WinDlgBox"),
    made("WM_INITDLG", ("pm_dlgbuild.rs", "fn dialog_init_chain"), "mp1 the focus window, mp2 the creation parameters whole",
         CONTROLS, "WM_INITDLG carries WinDlgBox's creation parameters above 4 GB"),
    made("standard dialog's procedure", ("pm_stddlg.rs", "fn std_dialog_start"), "WM_INITDLG with the program's own FILEDLG or FONTDLG",
         PM, "WinFileDlg with a 64-bit FILEDLG"),
    shared("standard dialog's FDM_ and FNTM_ messages", ("pm_stddlg.rs", "CallStep::send"),
           "strings and a block of 32-bit fields in Warpine's memory below 4 GB",
           "the addresses are below 4 GB and the block holds no pointer; the custom procedures of we_pm_test pass them on"),
    made("WM_SETWINDOWPARAMS and WM_QUERYWINDOWPARAMS", ("pm_window.rs", "fn ask_params_through_proc"),
         "mp1 a 64-bit WNDPARAMS in Warpine's memory", PM, "WinSetWindowText sends a 64-bit WNDPARAMS, refused by the procedure"),
    made("WM_CALCFRAMERECT to a subclassed frame", ("pm_frame.rs", "self.mparam_of(prcl)"), "mp1 the program's own RECTL, whole",
         PM, "WinCalcFrameRect through a subclass, its rectangle past 4 GB"),
    made("WM_PRESPARAMCHANGED", ("pm_presparam.rs", "(h, pfn, WM_PRESPARAMCHANGED, id)"), "the parameter's id",
         CALLIN, "WinSetPresParam tells the window: WM_PRESPARAMCHANGED with the parameter's id"),
    made("WM_QUERYTRACKINFO", ("pm_track.rs", "WM_QUERYTRACKINFO"), "mp2 a TRACKINFO in Warpine's memory",
         INPUT, "WM_QUERYTRACKINFO with its TRACKINFO"),
    shared("the tracking loop's message filter", ("pm_track.rs", "HK_MSGFILTER"), "hab, a 64-bit QMSG, MSGF_TRACK",
           "the step HK_MSGFILTER's row checks, its QMSG copied by the same code (a unit test of pm_track.rs holds the MPARAMs whole)"),
    shared("WM_HITTEST from another program", ("pm_remote.rs", "fn hit_test_chain"), "values", VALUES),
    shared("a format rectangle's WM_CONTROL", ("pm_controls.rs", "CallStep::send"), "values", VALUES),
    shared("a focus change's WM_FOCUSCHANGE, WM_SETFOCUS, WM_SETSELECTION and WM_ACTIVATE", ("pm_focus.rs", "CallStep::send"), "values", VALUES),
    shared("WM_JOURNALNOTIFY to the journal-record hooks", ("pm_journalnotify.rs", "CallStep::hook_with_block"), "hab, a 64-bit QMSG",
           "its QMSG copied by the same code as HK_JOURNALRECORD's own; pm_journal_test checks it as a WE program"),
    shared("an MLE's MLN_MARGIN and MLN_SEARCHPAUSE", ("pm_mlenotice.rs", "CallStep::send_block"), "values and a block of 32-bit fields",
           "MLEMARGSTRUCT has no pointer; pm_fields_test reads it as a WE program"),
    shared("WM_CTLCOLORCHANGE and the windows told of a colour or a parameter", ("pm_ctlcolor.rs", "CallStep::send"), "values", VALUES),
    shared("a control's WM_CONTROL", ("pm_notice.rs", "CallStep::send"), "values", VALUES),
    shared("a dialog's WM_MATCHMNEMONIC, BM_CLICK and BM_SETCHECK to the program's controls", ("pm_dialog.rs", "CallStep::send"),
           "values", VALUES),
    made("what a help window asks: HM_NOTIFY, HM_QUERY_DDF_DATA, HM_TUTORIAL", ("help_ask.rs", "ChainThen::HelpAsked"),
         "values, or the tutorial's name in Warpine's memory below 4 GB", "pm_ddf_test/pm_ddf_test.c", "HM_QUERY_DDF_DATA for both places"),
    shared("help's messages to the active window", ("helpmgr.rs", "HM_ERROR"), "values", VALUES),
    shared("a message box's messages", ("pm_msgbox.rs", "dlg_proc: 0"), "none: the box has no procedure of the program's",
           "its hooks and its owner's repaint are the rows of those kinds"),
    made("WM_DDE_INITIATE and WM_DDE_INITIATEACK", ("pm_dde.rs", "fn dde_send_steps"),
         "mp2 a DDEINIT at the program's layout (24 bytes), its names beside it",
         CALLIN, "... WM_DDE_INITIATE with a 64-bit DDEINIT: both names and the conversation context"),
    made("drag messages to the target", ("pm_drag.rs", "fn drag_step"),
         "mp1 a DRAGINFO in the session's arena (16- and 32-bit fields); a DRAGTRANSFER converted for its receiver",
         "pm_xdrag_test/pm_xdrag_test.c", "the other program got DM_DRAGOVER"),

    // ── PM: procedures that are no window procedures ──
    made("container's sort procedure", ("pm_container.rs", "fn sort_chain"), "two records, pStorage whole", CNR, "CM_SORTRECORD"),
    made("container's filter procedure", ("pm_container.rs", "STORAGE_ARG_FILTER"), "a record, pStorage whole",
         CNR, "CM_FILTER with a pStorage above 4 GB"),
    made("GLU's callbacks", ("glu_calls.rs", "CallStep::hook_values"), "values, and the program's own data whole; a new corner's place, the data it is made of at 8 bytes each",
         "gl_glu_test/gl_glu_test.c", "a corner's data is the program's"),
    made("find-word text given back", ("pm_drawtext.rs", "CallStep::hook_whole"), "the program's text whole",
         PM, "HK_FINDWORD gets the program's text above 4 GB whole"),

    // ── PM: hooks (`called_hook_kind`) ──
    made("HK_SENDMSG", ("pm_hook.rs", "fn send_hook_steps"), "hab, a 64-bit SMHSTRUCT below the caller's stack, fInterTask",
         PM, "... it gets a 64-bit SMHSTRUCT, both MPARAMs whole"),
    made("HK_INPUT", ("pm_hook.rs", "fn input_hook_chain"), "hab, a 64-bit QMSG, fs",
         PM, "... it sees the posted message in its 64-bit QMSG, mp1 whole"),
    made("HK_MSGFILTER", ("pm_hook.rs", "CallStep::hook_qmsg"), "hab, a 64-bit QMSG, msgf",
         PM, "... WinCallMsgFilter calls it with the 64-bit QMSG and msgf, and its TRUE comes back"),
    made("HK_JOURNALRECORD", ("pm_hook.rs", "HK_JOURNALRECORD"), "hab, a 64-bit QMSG",
         PM, "... it sees the input message in its 64-bit QMSG"),
    made("HK_JOURNALPLAYBACK", ("pm_journal.rs", "CallStep::hook_qmsg"), "hab, fSkip, a 64-bit QMSG to fill",
         CALLIN, "... the message it wrote into its 64-bit QMSG is played to the focus window"),
    made("HK_HELP", ("pm_message.rs", "fn help_hooks_then_manager"), "hab, mode, topic, subtopic, a RECTL below the caller's stack",
         CALLIN, "... called with its five arguments, the window's RECTL the fifth"),
    made("HK_FINDWORD", ("pm_drawtext.rs", "FIND_WORD_TEXT_ARG"), "code page, the text, its length and place, three places for its answer",
         PM, "HK_FINDWORD gets the program's text above 4 GB whole"),
    made("HK_CODEPAGECHANGED", ("pm_codepage.rs", "HK_CODEPAGECHANGED"), "the queue, the old and new code pages",
         PM, "... called with the old and new code pages"),
    made("HK_DESTROYWINDOW", ("pm_destroy.rs", "HK_DESTROYWINDOW"), "hab, the window, 0", PM, "... called with the window destroyed"),
    made("HK_MSGCONTROL", ("pm_interest.rs", "HK_MSGCONTROL"),
         "seven arguments, the seventh on the stack: hab, context, window, class name, message class, control, the place of its answer",
         CALLIN, "WinSetMsgInterest asks it: seven arguments, the seventh the place of its answer"),
    made("HK_CHECKMSGFILTER", ("pm_checkfilter.rs", "fn check_filter_chain"), "hab, a 64-bit QMSG, msgFirst, msgLast, the flags",
         CALLIN, "WinSetHook HK_CHECKMSGFILTER: its 64-bit QMSG, the range and PM_REMOVE"),
    made("HK_MSGINPUT", ("pm_msginput.rs", "fn message_input_chain_then"), "hab, a 64-bit QMSG to fill in, fSkip, the no-record flag's place",
         CALLIN, "WinSetHook HK_MSGINPUT: the key it writes into its 64-bit QMSG is input"),
    made("HK_WINDOWDC", ("pm_hook.rs", "fn window_dc_opened"), "hab, the device context, the window, TRUE or FALSE",
         CALLIN, "WinSetHook HK_WINDOWDC: a window's device context made and freed"),
    refused_hook("HK_LOADER"),
    refused_hook("HK_REGISTERUSERMSG"),
    refused_hook("HK_PLIST_ENTRY"),
    refused_hook("HK_PLIST_EXIT"),
    refused_hook("HK_CALLHOOK"),
    refused_hook("HK_LOCKUP"),
    refused_hook("HK_FLUSHBUF"),

    // ── PM: what a control asks its owner (`OwnerCallKind`) ──
    made("WM_MEASUREITEM of a list box", ("pm_owner.rs", "OwnerCallKind::MeasureList"), "the item's index",
         CONTROLS, "WM_MEASUREITEM for the owner-drawn list box"),
    made("WM_DRAWITEM with an OWNERITEM", ("pm_owner.rs", "OwnerCallKind::DrawListItem"), "mp2 an OWNERITEM below the caller's stack",
         CONTROLS, "WM_DRAWITEM with an OWNERITEM"),
    made("WM_DRAWITEM and WM_MEASUREITEM of a menu item", ("pm_owner.rs", "fn menu_item_setup"),
         "an OWNERITEM, its hItem the item's handle whole",
         INPUT, "WM_DRAWITEM for an owner-drawn menu item, its handle of 64 bits whole"),
    made("WM_DRAWITEM of a slider's part", ("pm_owner.rs", "OwnerCallKind::SliderPart"), "an OWNERITEM",
         INPUT, "WM_DRAWITEM for an owner-drawn slider's parts"),
    made("WM_DRAWITEM of a notebook's tab", ("pm_owner.rs", "OwnerCallKind::NotebookTab"), "an OWNERITEM",
         INPUT, "WM_DRAWITEM for a notebook's tab"),
    made("WM_DRAWITEM of a value set's part", ("pm_owner.rs", "OwnerCallKind::ValueSet"), "an OWNERITEM",
         INPUT, "WM_DRAWITEM for a value set's item"),
    shared("the font dialog's preview drawn", ("pm_fontdlg.rs", "OwnerCallKind::FontPreview"), "an OWNERITEM",
           "the OWNERITEM of a list box's WM_DRAWITEM, by the same call"),
    made("WM_INITMENU, WM_MENUSELECT, WM_MENUEND, WM_NEXTMENU and a menu shown", ("pm_menubar.rs", "OwnerCallKind::MenuInit"), "values",
         INPUT, "WM_INITMENU with the pull-down"),
    made("WM_ERASEBACKGROUND and a painted window's WM_PAINT", ("pm_paint_style.rs", "OwnerCallKind::EraseBackground"),
         "a presentation space and a RECTL", INPUT, "WM_ERASEBACKGROUND with a presentation space and a RECTL"),
    made("BN_PAINT of a user button", ("pm_owner.rs", "OwnerCallKind::UserButton"), "mp2 a USERBUTTON below the caller's stack",
         CALLIN, "a user button's BN_PAINT with its USERBUTTON"),
    made("a notebook's BKN_ notifications", ("pm_owner.rs", "OwnerCallKind::NotebookSelected"),
         "mp2 a PAGESELECTNOTIFY or DELETENOTIFY below the caller's stack",
         CALLIN, "a notebook's BKN_PAGESELECTED with its PAGESELECTNOTIFY"),
    made("MLN_OVERFLOW", ("pm_owner.rs", "OwnerCallKind::MleOverflow"), "an MLEOVERFLOW",
         INPUT, "MLN_OVERFLOW with its MLEOVERFLOW"),
    made("WM_CONTROLPOINTER", ("pm_owner.rs", "OwnerCallKind::ControlPointer"), "the control's id and a pointer's handle",
         INPUT, "WM_CONTROLPOINTER with the entry field's I-beam"),
    made("a circular slider's background colour", ("pm_owner.rs", "OwnerCallKind::CircSliderBackground"), "values",
         INPUT, "CSN_QUERYBACKGROUNDCOLOR from a circular slider"),
    made("WM_QUERYFRAMECTLCOUNT and WM_FORMATFRAME to a subclassed frame", ("pm_frame.rs", "fn frame_format_setup"),
         "an array of SWPs and the client's RECTL below the caller's stack",
         CALLIN, "... and WM_FORMATFRAME with its array of SWPs, the client's among them"),
    made("WM_UPDATEFRAME and WM_FORMATFRAME to a frame's client", ("pm_defproc.rs", "ChainThen::FrameAsked"), "the frame's MPARAMs, whole",
         "pm_newwin_test/pm_newwin_test.c", "the client did it"),
    made("a container's notifications with a structure", ("pm_owner.rs", "OwnerCallKind::ContainerNotify"),
         "mp2 a NOTIFYRECORDEMPHASIS, NOTIFYRECORDENTER or NOTIFYSCROLL at the program's layout",
         CNR, "CN_EMPHASIS's NOTIFYRECORDEMPHASIS"),
    made("a container's edit notifications", ("pm_owner.rs", "OwnerCallKind::ContainerEdit"), "mp2 a 64-bit CNREDITDATA",
         CNR, "CN_BEGINEDIT's CNREDITDATA"),
    made("a container's WM_DRAWITEM", ("pm_owner.rs", "OwnerCallKind::ContainerDrawItem"),
         "an OWNERITEM whose hItem names a 64-bit CNRDRAWITEMINFO", CNR, "WM_DRAWITEM's CNRDRAWITEMINFO"),
    made("a container's notifications with a record in mp2", ("pm_owner.rs", "OwnerCallKind::ContainerValue"),
         "mp2 a record of Warpine's own memory below 4 GB", INPUT, "CN_CONTEXTMENU with the record in mp2"),
    made("a container's background", ("pm_container.rs", "OwnerCallKind::ContainerBackground"), "mp1 an OWNERBACKGROUND",
         INPUT, "CM_PAINTBACKGROUND with its OWNERBACKGROUND"),
    made("a container's and a value set's drags begun and drop help", ("pm_owner.rs", "OwnerCallKind::InitDrag"),
         "mp2 a CNRDRAGINIT, VSDRAGINIT, CNRDRAGINFO or VSDRAGINFO at the program's layout",
         INPUT, "CN_INITDRAG with its CNRDRAGINIT, the record whole"),
    made("a drag over a container or a value set, and its drop", ("pm_drag.rs", "fn drag_owner_step"),
         "mp2 a CNRDRAGINFO, CNRLAZYDRAGINFO or VSDRAGINFO at the program's layout",
         INPUT, "CN_DROP with its CNRDRAGINFO"),

    // ── SOM: the kernel calls a class's code (8-byte words, ADR-0189) ──
    made("SOM initializers, somInit and somUninit", ("som.rs", "fn som_root_walk"), "the object whole, a control block of Warpine's",
         "c_som_test/c_som_test.c", "... its class's initializer sees it there"),
    made("somDispatch and somApply of a root method", ("som_dispatch.rs", "fn som_apply_chain"),
         "the method's arguments as 8-byte words, its pointers whole",
         "c_som_test/c_som_test.c", "somDispatch of a root method: its result's place anywhere"),
    made("a class's construction", ("som.rs", "fn som_construct_class"), "the parent class and the metaclass, whole",
         "c_som_test/c_som_test.c", "somConstructClass: the init routine with the parent class and the metaclass"),
    made("somDispatch and somApply through an apply stub", ("som_dispatch.rs", "RAISED_APPLY_STUB"),
         "the result's place, the method's data and a System V va_list, each whole",
         "som_idl_test/main.c", "somApply: its result's place, method data and arguments anywhere"),
    made("a class library's SOMInitModule", ("som.rs", "fn som_module_steps"), "the versions and the class's name",
         DLL, "its SOMInitModule got the version and the class name"),
    made("SOM's output routine", ("som.rs", "fn som_output"), "a character",
         "c_som_test/c_som_test.c", "SOMOutCharRoutine: the program's gets somDumpSelf's text"),
    made("somDumpSelfInt", ("som.rs", "TOKEN_SOM_DUMP_SELF_INT"), "the object whole, a level",
         "c_som_test/c_som_test.c", "somDumpSelfInt: a class's own, with the object and the level"),
    made("a replaced SOMError", ("som.rs", "fn som_raise"), "the error's code, the file name whole, the line",
         "c_som_test/c_som_test.c", "SOMError: the program's, with the code, the file and the line"),
    made("replaced memory routines", ("som.rs", "SOM_VAR_MALLOC"), "a size, the block whole back; a block whole",
         "c_som_test/c_som_test.c", "SOMMalloc: the program's, its block whole from somAllocate"),
    made("a class's init-function name", ("som.rs", "SOM_VAR_CLASS_INIT_FUNC_NAME"), "nothing; the result a string",
         "c_som_test/c_som_test.c", "SOMClassInitFuncName: the program's name"),
    made("a replaced SOMLoadModule", ("som.rs", "fn som_load_class"),
         "three strings, the versions, the place of a somToken (8 bytes)",
         "c_som_test/c_som_test.c", "SOMLoadModule: the program's, with the names and versions beside its handle"),
    made("a replaced SOMDeleteModule", ("som.rs", "SOM_VAR_DELETE_MODULE"), "the module's token whole",
         "c_som_test/c_som_test.c", "SOMDeleteModule: the program's, with the module's handle whole"),
    made("the class manager's methods a program overrides", ("som.rs", "fn som_find_via_methods"),
         "the manager and the id whole, the versions; the result a string",
         "c_som_test/c_som_test.c", "somLocateClassFile: a class manager's own is asked for the file"),
    shared("the Interface Repository's classes", ("som.rs", "lookup_modifier"), "the repository, an environment, an id and a modifier, whole",
           "guest classes built by somidl, called as any SOM method; som_ir_test's WE build runs them"),
];

/// The row of hook kind `kind` (`pm_hook`'s constants).
pub(crate) fn hook_row(kind: i32) -> Option<&'static str> {
    Some(match kind {
        HK_SENDMSG => "HK_SENDMSG",
        HK_INPUT => "HK_INPUT",
        HK_MSGFILTER => "HK_MSGFILTER",
        HK_JOURNALRECORD => "HK_JOURNALRECORD",
        HK_JOURNALPLAYBACK => "HK_JOURNALPLAYBACK",
        HK_HELP => "HK_HELP",
        HK_LOADER => "HK_LOADER",
        HK_REGISTERUSERMSG => "HK_REGISTERUSERMSG",
        HK_MSGCONTROL => "HK_MSGCONTROL",
        HK_PLIST_ENTRY => "HK_PLIST_ENTRY",
        HK_PLIST_EXIT => "HK_PLIST_EXIT",
        HK_FINDWORD => "HK_FINDWORD",
        HK_CODEPAGECHANGED => "HK_CODEPAGECHANGED",
        HK_CALLHOOK => "HK_CALLHOOK",
        HK_WINDOWDC => "HK_WINDOWDC",
        HK_DESTROYWINDOW => "HK_DESTROYWINDOW",
        HK_CHECKMSGFILTER => "HK_CHECKMSGFILTER",
        HK_MSGINPUT => "HK_MSGINPUT",
        HK_LOCKUP => "HK_LOCKUP",
        HK_FLUSHBUF => "HK_FLUSHBUF",
        _ => return None,
    })
}

/// The row of an owner call: a match without a wildcard, so a new kind
/// does not compile until it has one.
pub(crate) fn owner_row(kind: &OwnerCallKind) -> &'static str {
    use OwnerCallKind::*;
    match kind {
        MeasureList { .. } => "WM_MEASUREITEM of a list box",
        DrawListItem { .. } => "WM_DRAWITEM with an OWNERITEM",
        UserButton => "BN_PAINT of a user button",
        DrawMenuItem { .. } | MeasureMenuItem { .. } => "WM_DRAWITEM and WM_MEASUREITEM of a menu item",
        SliderPart { .. } => "WM_DRAWITEM of a slider's part",
        ValueSet { .. } => "WM_DRAWITEM of a value set's part",
        NotebookTab { .. } => "WM_DRAWITEM of a notebook's tab",
        FontPreview => "the font dialog's preview drawn",
        MenuInit { .. } | MenuSelect { .. } | MenuEnd { .. } | NextMenu { .. } | ShowPopup | RefreshPopup =>
            "WM_INITMENU, WM_MENUSELECT, WM_MENUEND, WM_NEXTMENU and a menu shown",
        EraseBackground | SyncPaint => "WM_ERASEBACKGROUND and a painted window's WM_PAINT",
        NotebookPending { .. } | NotebookSelected { .. } | NotebookDeleted { .. } => "a notebook's BKN_ notifications",
        ContainerNotify { .. } => "a container's notifications with a structure",
        MleOverflow { .. } => "MLN_OVERFLOW",
        ControlPointer { .. } => "WM_CONTROLPOINTER",
        CircSliderBackground => "a circular slider's background colour",
        DropHelp { .. } | InitDrag { .. } => "a container's and a value set's drags begun and drop help",
        ContainerValue { .. } => "a container's notifications with a record in mp2",
        ContainerBackground => "a container's background",
        ContainerEdit { .. } => "a container's edit notifications",
        ContainerDrawItem { .. } => "a container's WM_DRAWITEM",
        DialogItem => "WM_CREATE for a notebook page dialog's item of the program's class",
        FrameFormat { .. } => "WM_QUERYFRAMECTLCOUNT and WM_FORMATFRAME to a subclassed frame",
    }
}

/// The row of a call's result that enters the program, None for one that
/// does not: a match without a wildcard, as [`owner_row`]'s.
pub(crate) fn result_row(result: &ApiResult) -> Option<&'static str> {
    match result {
        ApiResult::Normal(_) | ApiResult::ExitThread(_) | ApiResult::ExitProcess(_) | ApiResult::Unhandled(_) | ApiResult::CallbackFrames(_) => None,
        ApiResult::ExitListNext => Some("exit-list routine"),
        ApiResult::Callback { .. } => Some("sent message"),
        ApiResult::WmCreateCallback { .. } => Some("WM_CREATE"),
        ApiResult::MinMaxFrame { .. } => Some("WM_MINMAXFRAME"),
        ApiResult::DlgRunLoop { .. } => Some("dialog procedure in a modal loop"),
        ApiResult::DestroyWindows { .. } => Some("WM_DESTROY"),
        // A chain's steps are the rows of the modules that build them
        // (the test of the modules that make a call step).
        ApiResult::CallChain(_) => None,
        ApiResult::Unwind(_) | ApiResult::ExceptionDispatch { .. } => Some("32-bit exception dispatch and unwind"),
    }
}

/// The row named `name`.
pub(crate) fn row(name: &str) -> Option<&'static CallIn> {
    CALLS_IN.iter().find(|r| r.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A source file's code before its first module of tests (a
    /// `#[cfg(test)]` on a single item earlier is code's).
    fn before_tests(text: &str) -> &str {
        let mut from = 0;
        while let Some(at) = text[from..].find("#[cfg(test)]\n") {
            let at = from + at;
            let next = text[at + "#[cfg(test)]\n".len()..].trim_start();
            if next.starts_with("mod ") || next.starts_with("pub(super) mod ") || next.starts_with("pub(crate) mod ") {
                return &text[..at];
            }
            from = at + 1;
        }
        text
    }

    fn source(file: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/loader").join(file);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// Each row's code is where it says, and each check's text is in its
    /// sample: a row cannot outlive what it names.
    #[test]
    fn every_row_names_code_and_a_check_that_exist() {
        let mut names = std::collections::HashSet::new();
        for r in CALLS_IN {
            assert!(names.insert(r.name), "{}: named twice", r.name);
            assert!(source(r.made_in.0).contains(r.made_in.1), "{}: {} has no {:?}", r.name, r.made_in.0, r.made_in.1);
            assert!(!r.given.is_empty(), "{}", r.name);
            match r.we {
                We::Made(Check::Sample(file, text)) => {
                    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(file);
                    let sample = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    assert!(sample.contains(&format!("\"{text}\"")), "{}: {file} has no check {text:?}", r.name);
                }
                We::Made(Check::Shared(why)) | We::Refused(why) | We::NotReached(why) => assert!(!why.is_empty(), "{}", r.name),
            }
        }
    }

    /// Every hook kind `WinSetHook` knows has its row, made for a WE
    /// program exactly when `called_hook_kind` lets it be set.
    #[test]
    fn every_hook_kind_is_made_or_refused_by_name() {
        for kind in KNOWN_HOOKS {
            let name = hook_row(kind).unwrap_or_else(|| panic!("hook kind {kind} has no row"));
            let r = row(name).unwrap_or_else(|| panic!("{name}: no row"));
            assert_eq!(matches!(r.we, We::Made(_)), called_hook_kind(kind), "{name}");
            assert_eq!(matches!(r.we, We::Refused(_)), !called_hook_kind(kind), "{name}");
        }
        let hooks = CALLS_IN.iter().filter(|r| r.name.starts_with("HK_")).count();
        assert_eq!(hooks, KNOWN_HOOKS.len(), "a row for a hook kind WinSetHook does not know");
        assert_eq!(hook_row(99), None);
    }

    /// A hook kind refused to WE programs is one no module calls: its
    /// name is in no source but the hooks' own module and this one. A
    /// module that comes to call it fails here, and the kind is then
    /// made for WE programs or its refusal given another reason.
    #[test]
    fn a_refused_hook_kind_is_called_by_no_module() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/loader");
        let refused: Vec<&str> = CALLS_IN.iter().filter(|r| r.we == We::Refused(NEVER_CALLED)).map(|r| r.name).collect();
        assert_eq!(refused.len(), 7);
        let sample = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("samples").join(REFUSED_CHECK.0)).unwrap();
        assert!(sample.contains(REFUSED_CHECK.1), "the refusals' check");
        for name in &refused { assert!(sample.contains(name), "{name}: not in the refusals' check"); }
        let mut used = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(file) = path.file_name().and_then(|n| n.to_str()).filter(|n| n.ends_with(".rs")) else { continue };
            if file == "we_calls_in.rs" { continue; }
            let text = std::fs::read_to_string(&path).unwrap();
            // A whole name: HK_MSGINPUT, not HK_MSGINTEREST's start.
            let names = |text: &str, name: &str| text.match_indices(name).any(|(at, _)| {
                !text[at + name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            });
            // The hooks' own module names every kind; there a refused one
            // may not be asked for (code review: the module that calls
            // most hooks was skipped).
            let read: String = if file == "pm_hook.rs" {
                before_tests(&text).lines().filter(|l| l.contains("hooks_to_call(") || l.contains(".procs(")).collect::<Vec<_>>().join("\n")
            } else { text };
            used.extend(refused.iter().filter(|n| names(&read, n)).map(|n| format!("{file}: {n}")));
        }
        assert!(used.is_empty(), "hook kinds refused to WE programs as never called, yet named by a module: {used:?}");
    }

    /// Every owner call and every result that enters the program names a
    /// row (their matches have no wildcard).
    #[test]
    fn every_owner_call_and_entering_result_has_its_row() {
        use OwnerCallKind::*;
        let kinds = [
            MeasureList { index: 0 }, DrawListItem { index: 0 }, UserButton, DrawMenuItem { id: 0, hilite: None },
            MeasureMenuItem { id: 0 }, MenuInit { id: 0 }, MenuSelect { id: 0, post: None }, MenuEnd { id: 0 }, NextMenu { previous: false }, ShowPopup,
            RefreshPopup, EraseBackground, SyncPaint, SliderPart { part: 0 }, NotebookPending { cur: 0, new: 0 },
            NotebookSelected { cur: 0, new: 0 }, NotebookDeleted { page: 0, data: 0, bitmap: 0 },
            ContainerNotify { code: 0, block: [0; 3] }, MleOverflow { block: [0; 4] }, FontPreview,
            DropHelp { code: 0, block: [0; 2] }, ContainerValue { code: 0, mp2: 0 }, InitDrag { code: 0, block: [0; 6] },
            ContainerEdit { code: 0, block: [0; 7] }, ContainerDrawItem { rec: 0, fi: 0, part: 0 }, ContainerBackground,
            CircSliderBackground, FrameFormat { count: None }, ControlPointer { hptr: 0 }, DialogItem,
        ];
        for k in &kinds {
            let name = owner_row(k);
            assert!(matches!(row(name).map(|r| r.we), Some(We::Made(_))), "{k:?}: {name}");
        }
        let results = [
            ApiResult::ExitListNext, ApiResult::Callback { wnd_proc: 0, hwnd: 0, msg: 0, mp1: 0, mp2: 0 },
            ApiResult::DlgRunLoop { dlg_proc: 0, hwnd_dlg: 0, hmq: 0 },
        ];
        for r in &results {
            let name = result_row(r).expect("it enters the program");
            assert!(row(name).is_some(), "{name}");
        }
        for name in ["WM_CREATE", "WM_MINMAXFRAME", "WM_DESTROY", "32-bit exception dispatch and unwind"] {
            assert!(row(name).is_some(), "{name}");
        }
        assert_eq!(result_row(&ApiResult::Normal(0)), None);
    }

    /// Every module that builds a call step is a row's: a module that
    /// comes to call the program is decided here first. (The part of
    /// each file before its tests is read.)
    #[test]
    fn every_module_that_builds_a_call_step_has_a_row() {
        const BUILDERS: &[&str] = &["CallStep::send(", "CallStep::send_whole(", "CallStep::send_block(", "CallStep::hook(",
                                    "CallStep::hook_qmsg(", "CallStep::hook_raised(", "CallStep::hook_whole(",
                                    "CallStep::hook_with_block(", "CallStep::Guest {"];
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/loader");
        let (mut missing, mut seen) = (Vec::new(), 0);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(file) = path.file_name().and_then(|n| n.to_str()).filter(|n| n.ends_with(".rs")) else { continue };
            // The steps' own module, and this one.
            if matches!(file, "pm_hook.rs" | "we_calls_in.rs") { continue; }
            let text = std::fs::read_to_string(&path).unwrap();
            let code = before_tests(&text);
            if BUILDERS.iter().any(|b| code.contains(b)) {
                seen += 1;
                if !CALLS_IN.iter().any(|r| r.made_in.0 == file) { missing.push(file.to_string()); }
            }
        }
        missing.sort();
        assert!(missing.is_empty(), "modules that build a call step and have no row in CALLS_IN: {missing:?}");
        // The cut reads the code: the modules known to build steps are seen
        // (code review: cutting at the first test-only item saw none in
        // six of them).
        assert!(seen >= 20, "{seen} modules seen building a call step");
        for file in ["vcpu.rs", "module_load.rs", "pm_frame.rs", "pm_ctlcolor.rs", "pm_controls.rs"] {
            let text = source(file);
            assert!(BUILDERS.iter().any(|b| before_tests(&text).contains(b)), "{file}: its call steps are not seen");
        }
    }

    /// How the kinds stand, pinned: a kind made without a check of its
    /// own, refused or left to the 32-bit world changes this by decision.
    #[test]
    fn the_kinds_stand_as_counted() {
        let count = |f: fn(&We) -> bool| CALLS_IN.iter().filter(|r| f(&r.we)).count();
        assert_eq!(count(|w| matches!(w, We::Made(Check::Sample(..)))), 90);
        assert_eq!(count(|w| matches!(w, We::Made(Check::Shared(_)))), 14);
        assert_eq!(count(|w| matches!(w, We::Refused(_))), 7);
        assert_eq!(count(|w| matches!(w, We::NotReached(_))), 2);
    }
}
