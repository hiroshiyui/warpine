/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Generated from WE_CALLS by src/loader/we_places.rs: do not edit.
   WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places rewrites it.
   Each call a WE program can make with its memory anywhere, as
   we_places.c makes it at three places. */
    { "DosGetInfoSeg", F(DosGetInfoSeg), 2, 0, B_NONE, R_SAME, { DATA(2, 0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFileMode", F(DosSetFileMode), 3, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosForceDelete", F(DosForceDelete), 1, 0, B_NONE, R_SAME, { STRING("FD%c.TMP", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosErrClass", F(DosErrClass), 4, 0, B_NONE, R_SAME, { VALUE(0x2), DATA(4, 0), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFileInfo", F(DosSetFileInfo), 4, 0, B_NONE, R_SAME, { SETUP(S_FILE), VALUE(0x1), DATA(24, 0), VALUE(24) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetPathInfo", F(DosSetPathInfo), 5, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), VALUE(0x1), DATA(24, 0), VALUE(24), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFSInfo", F(DosSetFSInfo), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), DATA(256, 0), VALUE(256) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryPathInfo", F(DosQueryPathInfo), 4, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), VALUE(0x1), DATA(24, 0), VALUE(24) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryHType", F(DosQueryHType), 3, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryVerify", F(DosQueryVerify), 1, 0, B_NONE, R_SAME, { DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosDeleteDir", F(DosDeleteDir), 1, 0, B_NONE, R_SAME, { STRING("DD%c.TMP", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosScanEnv", F(DosScanEnv), 2, 0, B_NONE, R_SAME, { STRING("PATH", 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSearchPath", F(DosSearchPath), 5, 0, B_NONE, R_SAME, { VALUE(0), STRING(".", 0), STRING("PLACES.DAT", 0), DATA(256, 0), VALUE(256) }, 0, { { 0, 0, 0, 0 } } },
    { "DosGetDateTime", F(DosGetDateTime), 1, 0, B_NONE, R_SAME, { DATA(12, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosDevConfig", F(DosDevConfig), 2, 0, B_NONE, R_SAME, { DATA(1, 0), VALUE(0x3) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreatePipe", F(DosCreatePipe), 3, 0, B_NONE, R_SAME, { DATA(4, AF_VOLATILE), DATA(4, AF_VOLATILE), VALUE(0x100) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCallNPipe", F(DosCallNPipe), 7, 0, B_NONE, R_SAME, { STRING("\\PIPE\\NOSUCH", 0), DATA(16, 0), VALUE(0x10), DATA(16, 0), VALUE(0x10), DATA(4, 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreateNPipe", F(DosCreateNPipe), 7, 0, B_NONE, R_SAME, { STRING("\\PIPE\\PLACE%c", AF_PER_PLACE), DATA(4, AF_VOLATILE), VALUE(0x2), VALUE(0x1), VALUE(0x100), VALUE(0x100), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosPeekNPipe", F(DosPeekNPipe), 6, 0, B_NONE, R_SAME, { SETUP(S_NPIPE), DATA(16, 0), VALUE(16), DATA(4, 0), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryNPHState", F(DosQueryNPHState), 2, 0, B_NONE, R_SAME, { SETUP(S_NPIPE), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryNPipeInfo", F(DosQueryNPipeInfo), 4, 0, B_NONE, R_SAME, { SETUP(S_NPIPE), VALUE(0x1), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryNPipeSemState", F(DosQueryNPipeSemState), 3, 0, B_NONE, R_SAME, { SETUP(S_EVENT), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "DosTransactNPipe", F(DosTransactNPipe), 6, 0, B_NONE, R_SAME, { VALUE(0xFFF0), DATA(16, 0), VALUE(0x10), DATA(16, 0), VALUE(0x10), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosWaitNPipe", F(DosWaitNPipe), 2, 0, B_NONE, R_SAME, { STRING("\\PIPE\\NOSUCH", 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetCurrentDir", F(DosSetCurrentDir), 1, 0, B_NONE, R_SAME, { STRING(".", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFilePtr", F(DosSetFilePtr), 4, 0, B_NONE, R_SAME, { SETUP(S_FILE), VALUE(0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCopy", F(DosCopy), 3, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), STRING("CP%c.TMP", AF_PER_PLACE), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosDelete", F(DosDelete), 1, 0, B_NONE, R_SAME, { STRING("DL%c.TMP", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosDupHandle", F(DosDupHandle), 2, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(4, AF_VOLATILE) }, 1, { { 1, 0, 0, 0xFFFFFFFF } } },
    { "DosEditName", F(DosEditName), 5, 0, B_NONE, R_SAME, { VALUE(0x1), STRING("PLACES.DAT", 0), STRING("*.BAK", 0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "DosFindFirst", F(DosFindFirst), 7, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), DATA(4, AF_VOLATILE), VALUE(0), DATA(512, 0), VALUE(0x200), DATA(4, 0), VALUE(0x1) }, 2, { { 1, 0, 0, 0xFFFFFFFF }, { 5, 0, 0, 0x1 } } },
    { "DosFindNext", F(DosFindNext), 4, 0, B_FIND, R_SAME, { SETUP(S_HDIR), DATA(512, 0), VALUE(0x200), DATA(4, 0) }, 1, { { 3, 0, 0, 0x1 } } },
    { "DosCreateDir", F(DosCreateDir), 2, 0, B_NONE, R_SAME, { STRING("CD%c.TMP", AF_PER_PLACE), VALUE(0x0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosMove", F(DosMove), 2, 0, B_NONE, R_SAME, { STRING("MV%c.TMP", AF_PER_PLACE), STRING("MW%c.TMP", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosOpen", F(DosOpen), 8, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), DATA(4, AF_VOLATILE), DATA(4, 0), VALUE(0), VALUE(0), VALUE(0x1), VALUE(0x40), VALUE(0x0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryCurrentDir", F(DosQueryCurrentDir), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(260, 0), DATA(4, 0) }, 1, { { 2, 0, 0, 0x104 } } },
    { "DosQueryCurrentDisk", F(DosQueryCurrentDisk), 2, 0, B_NONE, R_SAME, { DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryFHState", F(DosQueryFHState), 2, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryFSAttach", F(DosQueryFSAttach), 5, 0, B_NONE, R_SAME, { STRING("C:", 0), VALUE(0), VALUE(0x1), DATA(256, 0), DATA(4, 0) }, 1, { { 4, 0, 0, 0x100 } } },
    { "DosQueryFSInfo", F(DosQueryFSInfo), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0x2), DATA(64, 0), VALUE(64) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryFileInfo", F(DosQueryFileInfo), 4, 0, B_NONE, R_SAME, { SETUP(S_FILE), VALUE(0x1), DATA(24, 0), VALUE(0x18) }, 0, { { 0, 0, 0, 0 } } },
    { "DosWaitChild", F(DosWaitChild), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0x1), DATA(8, 0), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosRead", F(DosRead), 4, 0, B_REWIND, R_SAME, { SETUP(S_FILE), DATA(32, 0), VALUE(0x20), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosWrite", F(DosWrite), 4, 0, B_REWIND, R_SAME, { SETUP(S_FILE), DATA(16, 0), VALUE(0x10), DATA(4, 0) }, 2, { { 1, 0, 0, 0x63616C70 }, { 1, 4, 0, 0x2E2E7365 } } },
    { "DosExecPgm", F(DosExecPgm), 7, 0, B_NONE, R_SAME, { DATA(64, 0), VALUE(64), VALUE(0), STRING("NOSUCH", 0), STRING("", 0), DATA(8, 0), STRING("NOSUCH.EXE", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosDevIOCtl", F(DosDevIOCtl), 9, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(16, 0), VALUE(0), DATA(4, 0), DATA(16, 0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosFSCtl", F(DosFSCtl), 10, 0, B_NONE, R_SAME, { DATA(16, 0), VALUE(0), DATA(4, 0), DATA(16, 0), VALUE(0), DATA(4, 0), VALUE(0), STRING("NOSUCH.TMP", 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryCp", F(DosQueryCp), 3, 0, B_NONE, R_SAME, { VALUE(0xC), DATA(64, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetDateTime", F(DosSetDateTime), 1, 0, B_NONE, R_SAME, { DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosAllocMem", F(DosAllocMem), 3, 0, B_NONE, R_SAME, { DATA(8, AF_VOLATILE), VALUE(0x1000), VALUE(0x13) }, 0, { { 0, 0, 0, 0 } } },
    { "DosAllocSharedMem", F(DosAllocSharedMem), 4, 0, B_NONE, R_SAME, { DATA(8, AF_VOLATILE), STRING("\\SHAREMEM\\PLACE%c", AF_PER_PLACE), VALUE(0x1000), VALUE(0x13) }, 0, { { 0, 0, 0, 0 } } },
    { "DosGetNamedSharedMem", F(DosGetNamedSharedMem), 3, 0, B_NONE, R_SAME, { DATA(8, 0), STRING("\\SHAREMEM\\NOSUCH", 0), VALUE(0x3) }, 0, { { 0, 0, 0, 0 } } },
    { "DosGetSharedMem", F(DosGetSharedMem), 2, 0, B_NONE, R_SAME, { DATA(16, 0), VALUE(0x3) }, 0, { { 0, 0, 0, 0 } } },
    { "DosGiveSharedMem", F(DosGiveSharedMem), 3, 0, B_NONE, R_SAME, { DATA(16, 0), VALUE(0), VALUE(0x3) }, 0, { { 0, 0, 0, 0 } } },
    /* DosFreeMem: not made, its pointer is a block's address: it would free the place's own memory. */
    { "DosSetMem", F(DosSetMem), 3, 0, B_NONE, R_SAME, { DATA(4096, 0), VALUE(0x1000), VALUE(0x3) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryMem", F(DosQueryMem), 3, 0, B_NONE, R_SAME, { DATA(4096, 0), DATA(4, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x1000 } } },
    { "DosQueryMemState", F(DosQueryMemState), 3, 0, B_NONE, R_SAME, { DATA(4096, 0), DATA(4, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x1000 } } },
    { "DosDebug", F(DosDebug), 1, 0, B_NONE, R_SAME, { DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosLoadModule", F(DosLoadModule), 4, 0, B_NONE, R_SAME, { DATA(32, 0), VALUE(0x20), STRING("NOSUCHDL", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryModuleHandle", F(DosQueryModuleHandle), 2, 0, B_NONE, R_SAME, { STRING("DOSCALLS", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryModuleName", F(DosQueryModuleName), 3, 0, B_NONE, R_SAME, { SETUP(S_HMTE), VALUE(0x104), DATA(260, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryProcAddr", F(DosQueryProcAddr), 4, 0, B_NONE, R_SAME, { SETUP(S_HMTE), VALUE(0), STRING("NoSuchEntry", 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryAppType", F(DosQueryAppType), 2, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreateEventSem", F(DosCreateEventSem), 4, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACE%c\\EV", AF_PER_PLACE), DATA(4, AF_VOLATILE), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosOpenEventSem", F(DosOpenEventSem), 2, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACES\\EV", 0), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosResetEventSem", F(DosResetEventSem), 2, 0, B_POST, R_SAME, { SETUP(S_EVENT), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryEventSem", F(DosQueryEventSem), 2, 0, B_NONE, R_SAME, { SETUP(S_EVENT), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreateMutexSem", F(DosCreateMutexSem), 4, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACE%c\\MTX", AF_PER_PLACE), DATA(4, AF_VOLATILE), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosOpenMutexSem", F(DosOpenMutexSem), 2, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACES\\MTX", 0), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryMutexSem", F(DosQueryMutexSem), 4, 0, B_NONE, R_SAME, { SETUP(S_MUTEX), DATA(4, 0), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreateMuxWaitSem", F(DosCreateMuxWaitSem), 5, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACE%c\\MUX", AF_PER_PLACE), DATA(4, AF_VOLATILE), VALUE(0x1), DATA(8, 0), VALUE(0x2) }, 1, { { 3, 0, 1, S_EVENT2 } } },
    { "DosOpenMuxWaitSem", F(DosOpenMuxWaitSem), 2, 0, B_NONE, R_SAME, { STRING("\\SEM32\\PLACES\\MUX", 0), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosWaitMuxWaitSem", F(DosWaitMuxWaitSem), 3, 0, B_NONE, R_SAME, { SETUP(S_MUX), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosAddMuxWaitSem", F(DosAddMuxWaitSem), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryMuxWaitSem", F(DosQueryMuxWaitSem), 4, 0, B_NONE, R_SAME, { SETUP(S_MUX), DATA(4, 0), DATA(32, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x4 } } },
    { "DosSubSetMem", F(DosSubSetMem), 3, 0, B_NONE, R_SAME, { DATA(1024, 0), VALUE(0x1), VALUE(0x400) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSubAllocMem", F(DosSubAllocMem), 3, 0, B_NONE, R_SAME, { DATA(1024, 0), DATA(8, AF_VOLATILE), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSubFreeMem", F(DosSubFreeMem), 3, 0, B_NONE, R_SAME, { DATA(1024, 0), INSIDE(0, 64), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSubUnsetMem", F(DosSubUnsetMem), 1, 0, B_NONE, R_SAME, { DATA(1024, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQuerySysInfo", F(DosQuerySysInfo), 4, 0, B_NONE, R_SAME, { VALUE(0x1), VALUE(0x4), DATA(16, 0), VALUE(16) }, 0, { { 0, 0, 0, 0 } } },
    { "DosWaitThread", F(DosWaitThread), 2, 0, B_NONE, R_SAME, { DATA(4, 0), VALUE(0x1) }, 1, { { 0, 0, 0, 0x63 } } },
    { "DosAsyncTimer", F(DosAsyncTimer), 3, 0, B_NONE, R_SAME, { VALUE(0xEA60), SETUP(S_EVENT2), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosStartTimer", F(DosStartTimer), 3, 0, B_NONE, R_SAME, { VALUE(0xEA60), SETUP(S_EVENT2), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosGetResource", F(DosGetResource), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosFreeResource", F(DosFreeResource), 1, 0, B_NONE, R_SAME, { DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* DosSetExceptionHandler: not made, it links the thread's chain: we_xcpt_test has records in the area. */
    /* DosUnsetExceptionHandler: not made, it links the thread's chain: we_xcpt_test has records in the area. */
    /* DosUnwindException: not made, it unwinds the thread's stack. */
    { "DosQueryModFromEIP", F(DosQueryModFromEIP), 6, 0, B_NONE, R_SAME, { DATA(4, 0), DATA(4, 0), VALUE(0x104), DATA(260, 0), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosTmrQueryFreq", F(DosTmrQueryFreq), 1, 0, B_NONE, R_SAME, { DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosTmrQueryTime", F(DosTmrQueryTime), 1, 0, B_NONE, R_SAME, { DATA(8, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQuerySysState", F(DosQuerySysState), 6, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0), DATA(16, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosEnumAttribute", F(DosEnumAttribute), 7, 0, B_NONE, R_SAME, { VALUE(0x1), STRING("PLACES.DAT", 0), VALUE(0), DATA(256, 0), VALUE(256), DATA(4, 0), VALUE(0x1) }, 1, { { 5, 0, 0, 0x1 } } },
    { "DosSetSignalExceptionFocus", F(DosSetSignalExceptionFocus), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosEnterMustComplete", F(DosEnterMustComplete), 1, 0, B_NONE, R_SAME, { DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosExitMustComplete", F(DosExitMustComplete), 1, 0, B_NONE, R_SAME, { DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetRelMaxFH", F(DosSetRelMaxFH), 2, 0, B_NONE, R_SAME, { DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFileLocks", F(DosSetFileLocks), 5, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(8, 0), DATA(8, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCancelLockRequest", F(DosCancelLockRequest), 2, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosAllocThreadLocalMemory", F(DosAllocThreadLocalMemory), 2, 0, B_NONE, R_SAME, { VALUE(0x1), DATA(8, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosFreeThreadLocalMemory", F(DosFreeThreadLocalMemory), 1, 0, B_NONE, R_SAME, { DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryResourceSize", F(DosQueryResourceSize), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryProcType", F(DosQueryProcType), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), STRING("NOSUCH.TMP", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectSetFilePtr", F(DosProtectSetFilePtr), 5, 0, B_NONE, R_SAME, { SETUP(S_PFILE), VALUE(0), VALUE(0), DATA(4, 0), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectEnumAttribute", F(DosProtectEnumAttribute), 8, 0, B_NONE, R_SAME, { VALUE(0x1), STRING("PLACES.DAT", 0), VALUE(0), DATA(256, 0), VALUE(256), DATA(4, 0), VALUE(0x1), VALUE(0) }, 1, { { 5, 0, 0, 0x1 } } },
    { "DosProtectOpen", F(DosProtectOpen), 9, 0, B_NONE, R_SAME, { STRING("PLACES.DAT", 0), DATA(4, AF_VOLATILE), DATA(4, 0), VALUE(0), VALUE(0), VALUE(0x1), VALUE(0x40), VALUE(0x0), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectSetFileLocks", F(DosProtectSetFileLocks), 6, 0, B_NONE, R_SAME, { SETUP(S_PFILE), DATA(8, 0), DATA(8, 0), VALUE(0), VALUE(0), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectRead", F(DosProtectRead), 5, 0, B_REWIND, R_SAME, { SETUP(S_PFILE), DATA(32, 0), VALUE(0x20), DATA(4, 0), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectWrite", F(DosProtectWrite), 5, 0, B_REWIND, R_SAME, { SETUP(S_PFILE), DATA(16, 0), VALUE(0x10), DATA(4, 0), SETUP(S_LOCK) }, 2, { { 1, 0, 0, 0x63616C70 }, { 1, 4, 0, 0x2E2E7365 } } },
    { "DosProtectSetFileInfo", F(DosProtectSetFileInfo), 5, 0, B_NONE, R_SAME, { SETUP(S_PFILE), VALUE(0x1), DATA(24, 0), VALUE(24), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectQueryFHState", F(DosProtectQueryFHState), 3, 0, B_NONE, R_SAME, { SETUP(S_PFILE), DATA(4, 0), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectQueryFileInfo", F(DosProtectQueryFileInfo), 5, 0, B_NONE, R_SAME, { SETUP(S_PFILE), VALUE(0x1), DATA(24, 0), VALUE(0x18), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetExtLIBPATH", F(DosSetExtLIBPATH), 2, 0, B_NONE, R_SAME, { STRING("C:\\PLACES", 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryExtLIBPATH", F(DosQueryExtLIBPATH), 2, 0, B_NONE, R_SAME, { DATA(1024, 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSysCtl", F(DosSysCtl), 2, 0, B_NONE, R_SAME, { VALUE(0x2), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosProtectSetFileLocksL", F(DosProtectSetFileLocksL), 6, 0, B_NONE, R_SAME, { SETUP(S_PFILE), DATA(16, 0), DATA(16, 0), VALUE(0), VALUE(0), SETUP(S_LOCK) }, 0, { { 0, 0, 0, 0 } } },
    { "DosSetFileLocksL", F(DosSetFileLocksL), 5, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(16, 0), DATA(16, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCancelLockRequestL", F(DosCancelLockRequestL), 2, 0, B_NONE, R_SAME, { SETUP(S_FILE), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosListIOL", F(DosListIOL), 3, 0, B_NONE, R_SAME, { VALUE(0x1), VALUE(0), DATA(60, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosListIO", F(DosListIO), 3, 0, B_NONE, R_SAME, { VALUE(0x1), VALUE(0), DATA(56, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosReadQueue", F(DosReadQueue), 8, 0, B_ELEMENT, R_SAME, { SETUP(S_QUEUE), DATA(8, AF_VOLATILE), DATA(4, 0), DATA(8, 0), VALUE(0), VALUE(0x1), DATA(1, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryQueue", F(DosQueryQueue), 2, 0, B_ELEMENT, R_SAME, { SETUP(S_QUEUE), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosPeekQueue", F(DosPeekQueue), 8, 0, B_ELEMENT, R_SAME, { SETUP(S_QUEUE), DATA(8, AF_VOLATILE), DATA(4, 0), DATA(8, 0), DATA(4, AF_VOLATILE), VALUE(0x1), DATA(1, 0), VALUE(0) }, 1, { { 4, 0, 0, 0x0 } } },
    { "DosWriteQueue", F(DosWriteQueue), 5, 0, B_NONE, R_SAME, { SETUP(S_QUEUE), VALUE(0x3), VALUE(0x8), DATA(8, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosOpenQueue", F(DosOpenQueue), 3, 0, B_NONE, R_SAME, { DATA(4, AF_VOLATILE), DATA(4, AF_VOLATILE), STRING("\\QUEUES\\PLACES.QUE", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosCreateQueue", F(DosCreateQueue), 3, 0, B_NONE, R_SAME, { DATA(4, AF_VOLATILE), VALUE(0), STRING("\\QUEUES\\PL%c.QUE", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "WinAddAtom", F(WinAddAtom), 2, 1, B_NONE, R_SAME, { SETUP(S_ATOMS), STRING("PlacesAtom", 0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinBeginPaint: not made, it needs WinEndPaint after it. */
    { "WinCalcFrameRect", F(WinCalcFrameRect), 3, 1, B_NONE, R_SAME, { SETUP(S_FRAME), DATA(16, 0), VALUE(0) }, 2, { { 1, 8, 0, 0xC8 }, { 1, 12, 0, 0x64 } } },
    { "WinCompareStrings", F(WinCompareStrings), 6, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), VALUE(0), STRING("abc", 0), STRING("abd", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCopyAccelTable", F(WinCopyAccelTable), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(10, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCopyRect", F(WinCopyRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(16, 0) }, 4, { { 2, 0, 0, 0x1 }, { 2, 4, 0, 0x2 }, { 2, 8, 0, 0x1E }, { 2, 12, 0, 0x28 } } },
    { "WinCpTranslateString", F(WinCpTranslateString), 6, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0x1B5), STRING("abc", 0), VALUE(0x352), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCreateAccelTable", F(WinCreateAccelTable), 2, 1, B_NONE, R_VOLATILE, { SETUP(S_HAB), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCreateCursor", F(WinCreateCursor), 7, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0), VALUE(0), VALUE(0x2), VALUE(0xA), VALUE(0), DATA(16, 0) }, 2, { { 6, 8, 0, 0xA }, { 6, 12, 0, 0xA } } },
    { "WinDdeInitiate", F(WinDdeInitiate), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), STRING("PlacesApp", 0), STRING("Topic", 0), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinDdePostMsg", F(WinDdePostMsg), 5, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(12, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinDdeRespond: not made, its result is the client's answer to a message. */
    { "WinDrawBitmap", F(WinDrawBitmap), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(16, 0), DATA(8, 0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinDrawBorder", F(WinDrawBorder), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0), VALUE(0x1), VALUE(0x1), VALUE(0), VALUE(0), VALUE(0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinEqualRect", F(WinEqualRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(16, 0) }, 4, { { 1, 8, 0, 0x5 }, { 1, 12, 0, 0x5 }, { 2, 8, 0, 0x5 }, { 2, 12, 0, 0x5 } } },
    { "WinFillRect", F(WinFillRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0), VALUE(0x2) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinFindAtom", F(WinFindAtom), 2, 1, B_NONE, R_SAME, { SETUP(S_ATOMS), STRING("PlacesAtom", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinFreeErrorInfo", F(WinFreeErrorInfo), 1, 1, B_NONE, R_SAME, { DATA(20, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinGetMaxPosition", F(WinGetMaxPosition), 2, 1, B_NONE, R_SAME, { SETUP(S_FRAME), DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinGetMinPosition", F(WinGetMinPosition), 3, 1, B_NONE, R_SAME, { SETUP(S_FRAME), DATA(36, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinInflateRect", F(WinInflateRect), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), VALUE(0x3), VALUE(0x4) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinIntersectRect", F(WinIntersectRect), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(16, 0), DATA(16, 0) }, 4, { { 2, 8, 0, 0xA }, { 2, 12, 0, 0xA }, { 3, 8, 0, 0x5 }, { 3, 12, 0, 0x14 } } },
    { "WinInvalidateRect", F(WinInvalidateRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(16, 0), VALUE(0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinInvertRect", F(WinInvertRect), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinIsRectEmpty", F(WinIsRectEmpty), 2, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinLoadLibrary", F(WinLoadLibrary), 2, 1, B_NONE, R_SAME, { SETUP(S_HAB), STRING("NOSUCH", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinLoadMessage", F(WinLoadMessage), 5, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), VALUE(0), VALUE(0x40), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinLoadString", F(WinLoadString), 5, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), VALUE(0), VALUE(0x40), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinMakePoints", F(WinMakePoints), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(8, 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "WinMakeRect", F(WinMakeRect), 2, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinMapDlgPoints", F(WinMapDlgPoints), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(8, 0), VALUE(0x1), VALUE(0x1) }, 2, { { 1, 0, 0, 0x4 }, { 1, 4, 0, 0x8 } } },
    { "WinMapWindowPoints", F(WinMapWindowPoints), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x1), DATA(8, 0), VALUE(0x1) }, 2, { { 2, 0, 0, 0x4 }, { 2, 4, 0, 0x8 } } },
    /* WinMessageBox: not made, it waits for the user. */
    { "WinNextChar", F(WinNextChar), 4, 1, B_NONE, R_INTO + 3, { SETUP(S_HAB), VALUE(0), VALUE(0), STRING("abc", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinOffsetRect", F(WinOffsetRect), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), VALUE(0x3), VALUE(0x4) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinPrevChar", F(WinPrevChar), 5, 1, B_NONE, R_INTO + 3, { SETUP(S_HAB), VALUE(0), VALUE(0), STRING("abc", 0), INSIDE(3, 2) }, 0, { { 0, 0, 0, 0 } } },
    { "WinPtInRect", F(WinPtInRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(8, 0) }, 4, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA }, { 2, 0, 0, 0x3 }, { 2, 4, 0, 0x4 } } },
    { "WinQueryAtomName", F(WinQueryAtomName), 4, 1, B_NONE, R_SAME, { SETUP(S_ATOMS), VALUE(0x64), DATA(32, 0), VALUE(0x20) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryClassName", F(WinQueryClassName), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x20), DATA(32, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryClipbrdFmtInfo", F(WinQueryClipbrdFmtInfo), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0x1), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryCpList", F(WinQueryCpList), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0x2), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryCursorInfo", F(WinQueryCursorInfo), 2, 1, B_NONE, R_SAME, { VALUE(0x1), DATA(40, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryDlgItemShort", F(WinQueryDlgItemShort), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x63), DATA(2, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryDlgItemText", F(WinQueryDlgItemText), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x63), VALUE(0x20), DATA(32, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryMsgPos", F(WinQueryMsgPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryPointerInfo", F(WinQueryPointerInfo), 2, 1, B_NONE, R_SAME, { VALUE(0), DATA(28, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryPointerPos", F(WinQueryPointerPos), 2, 1, B_NONE, R_SAME, { VALUE(0x1), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryUpdateRect", F(WinQueryUpdateRect), 2, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryWindowPos", F(WinQueryWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_FRAME), DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryWindowProcess", F(WinQueryWindowProcess), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryWindowRect", F(WinQueryWindowRect), 2, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryWindowText", F(WinQueryWindowText), 3, 1, B_NONE, R_SAME, { SETUP(S_FRAME), VALUE(0x20), DATA(32, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinRegisterUserDatatype", F(WinRegisterUserDatatype), 4, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinScrollWindow", F(WinScrollWindow), 8, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x1), VALUE(0x1), DATA(16, 0), DATA(16, 0), VALUE(0), DATA(16, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetClassMsgInterest", F(WinSetClassMsgInterest), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), STRING("PlacesClass", 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetDlgItemText", F(WinSetDlgItemText), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x63), STRING("text", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetMultWindowPos", F(WinSetMultWindowPos), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(36, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetRect", F(WinSetRect), 6, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), VALUE(0x1), VALUE(0x2), VALUE(0x1E), VALUE(0x28) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetRectEmpty", F(WinSetRectEmpty), 2, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinSetSysColors", F(WinSetSysColors), 6, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetWindowPtr", F(WinSetWindowPtr), 3, 1, B_NONE, R_SAME, { SETUP(S_FRAME), VALUE(0x0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetWindowText", F(WinSetWindowText), 2, 1, B_NONE, R_SAME, { SETUP(S_FRAME), STRING("three places", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSubtractRect", F(WinSubtractRect), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(16, 0), DATA(16, 0) }, 4, { { 2, 8, 0, 0xA }, { 2, 12, 0, 0xA }, { 3, 8, 0, 0x5 }, { 3, 12, 0, 0x14 } } },
    /* WinTrackRect: not made, it waits for the user. */
    { "WinUnionRect", F(WinUnionRect), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), DATA(16, 0), DATA(16, 0), DATA(16, 0) }, 4, { { 2, 8, 0, 0xA }, { 2, 12, 0, 0xA }, { 3, 8, 0, 0x5 }, { 3, 12, 0, 0x14 } } },
    { "WinUpper", F(WinUpper), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), VALUE(0), STRING("abc", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinValidateRect", F(WinValidateRect), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(16, 0), VALUE(0) }, 2, { { 1, 8, 0, 0xA }, { 1, 12, 0, 0xA } } },
    { "WinWindowFromPoint", F(WinWindowFromPoint), 3, 1, B_NONE, R_SAME, { VALUE(0x1), DATA(8, 0), VALUE(0) }, 2, { { 1, 0, 0, 0x5 }, { 1, 4, 0, 0x5 } } },
    /* WinBroadcastMsg: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinPostQueueMsg: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinSendDlgItemMsg: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinTranslateAccel: not made, its QMSG is converted as WinPeekMsg's, which we_pm_test makes past 4 GB. */
    /* WinCallMsgFilter: not made, its QMSG is converted as WinDispatchMsg's, which we_pm_test makes past 4 GB. */
    { "WinCreateFrameControls", F(WinCreateFrameControls), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(10, 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCreateMenu", F(WinCreateMenu), 2, 1, B_NONE, R_VOLATILE, { SETUP(S_HWND), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCreateStdWindow", F(WinCreateStdWindow), 9, 1, B_NONE, R_VOLATILE, { VALUE(0x1), VALUE(0), DATA(4, 0), STRING("PlacesClass", 0), STRING("a window", 0), VALUE(0), VALUE(0), VALUE(0), DATA(4, AF_VOLATILE) }, 1, { { 2, 0, 0, 0x1 } } },
    /* WinCreateWindow: not made, 13 arguments: we_pm_test makes it with its control data and presentation parameters past 4 GB. */
    /* WinDefDlgProc: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinDefWindowProc: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinDispatchMsg: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    { "WinDrawText", F(WinDrawText), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), STRING("abc", 0), DATA(16, 0), VALUE(0), VALUE(0), VALUE(0) }, 2, { { 3, 8, 0, 0x64 }, { 3, 12, 0, 0x14 } } },
    /* WinGetDlgMsg: not made, it waits for a message. */
    /* WinGetMsg: not made, it waits for a message. */
    { "WinMultWindowFromIDs", F(WinMultWindowFromIDs), 4, 1, B_NONE, R_SAME, { VALUE(0), DATA(4, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinPeekMsg: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* WinPostMsg: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinSendMsg: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinDlgBox: not made, it waits for the user. */
    /* WinLoadDlg: not made, it needs a dialog template of the program's. */
    /* WinQueryClassInfo: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    { "WinRegisterClass", F(WinRegisterClass), 5, 1, B_NONE, R_SAME, { SETUP(S_HAB), STRING("Places%c", AF_PER_PLACE), SETUP(S_PROC), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinSetPresParam", F(WinSetPresParam), 4, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x1), VALUE(0x4), DATA(4, 0) }, 1, { { 3, 0, 0, 0xFF0000 } } },
    { "WinQueryPresParam", F(WinQueryPresParam), 7, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0x1), VALUE(0), DATA(4, 0), VALUE(0x4), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinRealizePalette", F(WinRealizePalette), 3, 1, B_NONE, R_SAME, { SETUP(S_HWND), SETUP(S_HPS), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinCreatePointerIndirect", F(WinCreatePointerIndirect), 2, 1, B_NONE, R_SAME, { VALUE(0), DATA(28, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinWaitMuxWaitSem", F(WinWaitMuxWaitSem), 3, 1, B_NONE, R_SAME, { SETUP(S_MUX), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinLoadProcedure", F(WinLoadProcedure), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), STRING("NoSuchEntry", 0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinMessageBox2: not made, it waits for the user. */
    { "GpiBitBlt", F(GpiBitBlt), 6, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0x3), DATA(24, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiBox", F(GpiBox), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(8, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiCharString", F(GpiCharString), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiCharStringAt", F(GpiCharStringAt), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiConvert", F(GpiConvert), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), VALUE(0x3), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiCreateLogFont: not made, it makes a font each time. */
    /* GpiCreatePS: not made, it makes a presentation space each time. */
    /* GpiCreateRegion: not made, it makes a region each time. */
    { "GpiExcludeClipRectangle", F(GpiExcludeClipRectangle), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiIntersectClipRectangle", F(GpiIntersectClipRectangle), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiLine", F(GpiLine), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiLoadFonts: not made, it changes the fonts. */
    /* GpiLoadMetaFile: not made, it makes a metafile from a file. */
    { "GpiMove", F(GpiMove), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiOffsetClipRegion", F(GpiOffsetClipRegion), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiOffsetRegion", F(GpiOffsetRegion), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiPlayMetaFile: not made, it needs a metafile. */
    { "GpiPointArc", F(GpiPointArc), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiPolyFillet", F(GpiPolyFillet), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiPolyFilletSharp", F(GpiPolyFilletSharp), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x4), DATA(32, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiPolyLine", F(GpiPolyLine), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiPolySpline", F(GpiPolySpline), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiPtInRegion", F(GpiPtInRegion), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryArcParams", F(GpiQueryArcParams), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharAngle", F(GpiQueryCharAngle), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharBox", F(GpiQueryCharBox), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharShear", F(GpiQueryCharShear), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryClipBox", F(GpiQueryClipBox), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCurrentPosition", F(GpiQueryCurrentPosition), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryDefaultViewMatrix", F(GpiQueryDefaultViewMatrix), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryDeviceBitmapFormats", F(GpiQueryDeviceBitmapFormats), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryFontMetrics", F(GpiQueryFontMetrics), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryGraphicsField", F(GpiQueryGraphicsField), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryMetaFileBits", F(GpiQueryMetaFileBits), 4, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryModelTransformMatrix", F(GpiQueryModelTransformMatrix), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryPS", F(GpiQueryPS), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryPageViewport", F(GpiQueryPageViewport), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryPatternRefPoint", F(GpiQueryPatternRefPoint), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryPel", F(GpiQueryPel), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryRegionBox", F(GpiQueryRegionBox), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQuerySegmentNames", F(GpiQuerySegmentNames), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryTextBox", F(GpiQueryTextBox), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x10), DATA(16, 0), VALUE(0x3), DATA(24, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryViewingLimits", F(GpiQueryViewingLimits), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryViewingTransformMatrix", F(GpiQueryViewingTransformMatrix), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryWidthTable", F(GpiQueryWidthTable), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiRectInRegion", F(GpiRectInRegion), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiSaveMetaFile: not made, it needs a metafile. */
    { "GpiSetArcParams", F(GpiSetArcParams), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetCharAngle", F(GpiSetCharAngle), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetCharBox", F(GpiSetCharBox), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetCharShear", F(GpiSetCharShear), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiSetClipRegion: not made, it needs a region. */
    { "GpiSetDefaultViewMatrix", F(GpiSetDefaultViewMatrix), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetGraphicsField", F(GpiSetGraphicsField), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetMetaFileBits", F(GpiSetMetaFileBits), 4, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetModelTransformMatrix", F(GpiSetModelTransformMatrix), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiSetPS: not made, it resets the presentation space. */
    { "GpiSetPageViewport", F(GpiSetPageViewport), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetPatternRefPoint", F(GpiSetPatternRefPoint), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetPel", F(GpiSetPel), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetRegion", F(GpiSetRegion), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0x3), DATA(48, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetViewingLimits", F(GpiSetViewingLimits), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetViewingTransformMatrix", F(GpiSetViewingTransformMatrix), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(12, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiWCBitBlt", F(GpiWCBitBlt), 6, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0x3), DATA(24, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiTranslate", F(GpiTranslate), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(36, 0), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiScale", F(GpiScale), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(36, 0), VALUE(0), DATA(8, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiRotate", F(GpiRotate), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(36, 0), VALUE(0), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryDefArcParams", F(GpiQueryDefArcParams), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryDefViewingLimits", F(GpiQueryDefViewingLimits), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetDefArcParams", F(GpiSetDefArcParams), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetDefViewingLimits", F(GpiSetDefViewingLimits), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryBitmapParameters", F(GpiQueryBitmapParameters), 2, 1, B_NONE, R_SAME, { VALUE(0), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiCharStringPos", F(GpiCharStringPos), 6, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(16, 0), VALUE(0), VALUE(0x10), DATA(16, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiCharStringPosAt", F(GpiCharStringPosAt), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0), DATA(16, 0), VALUE(0), VALUE(0x10), DATA(16, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryAttrs", F(GpiQueryAttrs), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharStringPos", F(GpiQueryCharStringPos), 6, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0x10), DATA(16, 0), DATA(64, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharStringPosAt", F(GpiQueryCharStringPosAt), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0), VALUE(0), VALUE(0x10), DATA(16, 0), DATA(64, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryFonts", F(GpiQueryFonts), 6, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), STRING("NOSUCH.TMP", 0), DATA(4, 0), VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryRegionRects", F(GpiQueryRegionRects), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(16, 0), DATA(16, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetAttrs", F(GpiSetAttrs), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryDefAttrs", F(GpiQueryDefAttrs), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetDefAttrs", F(GpiSetDefAttrs), 4, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiCreateLogColorTable: not made, it changes the colours. */
    { "GpiQueryLogColorTable", F(GpiQueryLogColorTable), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiCreatePalette: not made, it makes a palette each time. */
    { "GpiAnimatePalette", F(GpiAnimatePalette), 5, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetPaletteEntries", F(GpiSetPaletteEntries), 5, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryPaletteInfo", F(GpiQueryPaletteInfo), 6, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiCreateBitmap: not made, it makes a bitmap each time. */
    { "GpiQueryBitmapBits", F(GpiQueryBitmapBits), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), DATA(256, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryBitmapInfoHeader", F(GpiQueryBitmapInfoHeader), 2, 1, B_NONE, R_SAME, { VALUE(0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiSetBitmapBits", F(GpiSetBitmapBits), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), VALUE(0), DATA(256, 0), DATA(64, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiDrawBits", F(GpiDrawBits), 7, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(256, 0), DATA(64, 0), VALUE(0x3), DATA(24, 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* DevEscape: not made, no device to escape to. */
    { "DevQueryCaps", F(DevQueryCaps), 4, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DevPostDeviceModes", F(DevPostDeviceModes), 6, 1, B_NONE, R_SAME, { VALUE(0), DATA(8, 0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* DevOpenDC: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    { "GpiPartialArc", F(GpiPartialArc), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(8, 0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharExtra", F(GpiQueryCharExtra), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiQueryCharBreakExtra", F(GpiQueryCharBreakExtra), 2, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiFrameRegion", F(GpiFrameRegion), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "GpiConvertWithMatrix", F(GpiConvertWithMatrix), 5, 1, B_NONE, R_SAME, { SETUP(S_HPS), VALUE(0x3), DATA(24, 0), VALUE(0x3), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiLoadPublicFonts: not made, it changes the fonts. */
    /* GpiUnloadPublicFonts: not made, it changes the fonts. */
    { "GpiQueryTextAlignment", F(GpiQueryTextAlignment), 3, 1, B_NONE, R_SAME, { SETUP(S_HPS), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* GpiPolygons: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* GpiCreateRoundRectRegion: not made, it makes a region each time. */
    /* GpiCreateEllipticRegion: not made, it makes a region each time. */
    /* GpiCreatePolygonRegion: not made, it makes a region each time. */
    { "KbdSetCustXt", F(_os2p_KbdSetCustXt), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdGetCp", F(_os2p_KbdGetCp), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdCharIn", F(_os2p_KbdCharIn), 3, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0x1), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdStringIn", F(_os2p_KbdStringIn), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0x1), DATA(4, 0), DATA(16, 0) }, 1, { { 2, 0, 0, 0x10 } } },
    { "KbdGetStatus", F(_os2p_KbdGetStatus), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdSetStatus", F(_os2p_KbdSetStatus), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdXlate", F(_os2p_KbdXlate), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(18, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdPeek", F(_os2p_KbdPeek), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdOpen", F(_os2p_KbdOpen), 1, 0, B_NONE, R_SAME, { DATA(2, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdGetHWID", F(_os2p_KbdGetHWID), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "KbdSetHWID", F(_os2p_KbdSetHWID), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetPhysBuf", F(_os2p_VioGetPhysBuf), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetAnsi", F(_os2p_VioGetAnsi), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioScrollUp", F(_os2p_VioScrollUp), 7, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetCurPos", F(_os2p_VioGetCurPos), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioWrtCellStr", F(_os2p_VioWrtCellStr), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x8), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* VioPopUp: not made, a pop-up takes the screen. */
    { "VioScrollRt", F(_os2p_VioScrollRt), 7, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioWrtCharStr", F(_os2p_VioWrtCharStr), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x8), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* VioWrtTTY: not made, its text goes where the sample's lines go; we_vio_test makes it. */
    { "VioGetMode", F(_os2p_VioGetMode), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(38, 0) }, 1, { { 1, 0, 0, 0x26 } } },
    /* VioSetMode: not made, it changes the screen the sample writes to. */
    { "VioScrLock", F(_os2p_VioScrLock), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(1, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioReadCellStr", F(_os2p_VioReadCellStr), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(4, 0), DATA(16, 0) }, 1, { { 3, 0, 0, 0x10 } } },
    /* VioSavRedrawWait: not made, it waits for a session switch. */
    { "VioWrtNAttr", F(_os2p_VioWrtNAttr), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x2), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetCurType", F(_os2p_VioGetCurType), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetFont", F(_os2p_VioGetFont), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(14, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioReadCharStr", F(_os2p_VioReadCharStr), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(4, 0), DATA(16, 0) }, 1, { { 3, 0, 0, 0x10 } } },
    { "VioGetBuf", F(_os2p_VioGetBuf), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioSetCurType", F(_os2p_VioSetCurType), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioSetFont", F(_os2p_VioSetFont), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(14, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* VioModeWait: not made, it waits for a mode change. */
    { "VioGetCp", F(_os2p_VioGetCp), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioScrollLf", F(_os2p_VioScrollLf), 7, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetConfig", F(_os2p_VioGetConfig), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(32, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioScrollDn", F(_os2p_VioScrollDn), 7, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioWrtCharStrAtt", F(_os2p_VioWrtCharStrAtt), 6, 0, B_NONE, R_SAME, { VALUE(0), DATA(1, 0), VALUE(0), VALUE(0), VALUE(0x8), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetState", F(_os2p_VioGetState), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(38, 0) }, 1, { { 1, 0, 0, 0x10006 } } },
    { "VioSetState", F(_os2p_VioSetState), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(38, 0) }, 1, { { 1, 0, 0, 0x10006 } } },
    { "VioWrtNCell", F(_os2p_VioWrtNCell), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x2), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioWrtNChar", F(_os2p_VioWrtNChar), 5, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0x2), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioCreatePS", F(_os2p_VioCreatePS), 6, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), VALUE(0), VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetDeviceCellSize", F(_os2p_VioGetDeviceCellSize), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioGetOrg", F(_os2p_VioGetOrg), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "VioCheckCharType", F(_os2p_VioCheckCharType), 4, 0, B_NONE, R_SAME, { VALUE(0), VALUE(0), VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryCtryInfo", F(DosQueryCtryInfo), 4, 0, B_NONE, R_SAME, { VALUE(0x2C), DATA(8, 0), DATA(44, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryDBCSEnv", F(DosQueryDBCSEnv), 3, 0, B_NONE, R_SAME, { VALUE(0xC), DATA(8, 0), DATA(12, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosMapCase", F(DosMapCase), 3, 0, B_NONE, R_SAME, { VALUE(0x5), DATA(8, 0), STRING("abcde", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryCollate", F(DosQueryCollate), 4, 0, B_NONE, R_SAME, { VALUE(0x100), DATA(8, 0), DATA(256, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosInsertMessage", F(DosInsertMessage), 7, 0, B_NONE, R_SAME, { DATA(8, 0), VALUE(0), STRING("plain text", 0), VALUE(0xA), DATA(256, 0), VALUE(256), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosPutMessage", F(DosPutMessage), 3, 0, B_NONE, R_SAME, { SETUP(S_FILE), VALUE(0x4), STRING("note", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DosQueryMessageCP", F(DosQueryMessageCP), 4, 0, B_NONE, R_SAME, { DATA(16, 0), VALUE(0x10), STRING("PLACES.DAT", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "UniCreateUconvObject", F(UniCreateUconvObject), 2, 0, B_NONE, R_SAME, { DATA(2, 0), DATA(8, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "UniUconvToUcs", F(UniUconvToUcs), 6, 0, B_NONE, R_SAME, { DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "UniUconvFromUcs", F(UniUconvFromUcs), 6, 0, B_NONE, R_SAME, { DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "UniFreeUconvObject", F(UniFreeUconvObject), 1, 0, B_NONE, R_SAME, { DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetPtrShape", F(_os2p_MouGetPtrShape), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x4 } } },
    { "MouSetPtrShape", F(_os2p_MouSetPtrShape), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x4 } } },
    { "MouGetNumMickeys", F(_os2p_MouGetNumMickeys), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetHotKey", F(_os2p_MouGetHotKey), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetScaleFact", F(_os2p_MouGetScaleFact), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetNumButtons", F(_os2p_MouGetNumButtons), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetHotKey", F(_os2p_MouSetHotKey), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetScaleFact", F(_os2p_MouSetScaleFact), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetNumQueEl", F(_os2p_MouGetNumQueEl), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetEventMask", F(_os2p_MouGetEventMask), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetEventMask", F(_os2p_MouSetEventMask), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouOpen", F(_os2p_MouOpen), 2, 0, B_NONE, R_SAME, { DATA(2, 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouRemovePtr", F(_os2p_MouRemovePtr), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetPtrPos", F(_os2p_MouGetPtrPos), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouReadEventQue", F(_os2p_MouReadEventQue), 3, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetPtrPos", F(_os2p_MouSetPtrPos), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetDevStatus", F(_os2p_MouGetDevStatus), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouRegister", F(_os2p_MouRegister), 3, 0, B_NONE, R_SAME, { VALUE(0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetDevStatus", F(_os2p_MouSetDevStatus), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(2, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouInitReal", F(_os2p_MouInitReal), 1, 0, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouGetThreshold", F(_os2p_MouGetThreshold), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "MouSetThreshold", F(_os2p_MouSetThreshold), 2, 0, B_NONE, R_SAME, { VALUE(0), DATA(10, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "PrfQueryProfileSize", F(PrfQueryProfileSize), 4, 1, B_NONE, R_SAME, { VALUE(0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* PrfOpenProfile: not made, it opens a profile file. */
    /* PrfQueryProfile: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* PrfReset: not made, it changes the session's profiles; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area). */
    /* PrfAddProgram: not made, it changes the program list; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area). */
    /* PrfChangeProgram: not made, it changes the program list; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area). */
    /* PrfQueryDefinition: not made, its buffer holds its own addresses, which differ by place. */
    /* PrfQueryProgramTitles: not made, its buffer holds its own addresses, which differ by place. */
    { "PrfQueryProfileInt", F(PrfQueryProfileInt), 4, 1, B_NONE, R_SAME, { VALUE(0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "PrfQueryProfileString", F(PrfQueryProfileString), 6, 1, B_NONE, R_SAME, { VALUE(0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), DATA(16, 0), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    /* PrfWriteProfileString: not made, it writes the user profile. */
    { "PrfQueryProfileData", F(PrfQueryProfileData), 5, 1, B_NONE, R_SAME, { VALUE(0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), DATA(64, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* PrfWriteProfileData: not made, it writes the user profile. */
    /* WinStartApp: not made, it starts a program. */
    /* WinAddSwitchEntry: not made, it adds a Window List entry. */
    /* WinCreateSwitchEntry: not made, it adds a Window List entry. */
    { "WinQuerySessionTitle", F(WinQuerySessionTitle), 4, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), DATA(16, 0), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    /* WinChangeSwitchEntry: not made, it changes a Window List entry. */
    { "WinQuerySwitchEntry", F(WinQuerySwitchEntry), 2, 1, B_NONE, R_VOLATILE, { VALUE(0), DATA(96, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQuerySwitchList", F(WinQuerySwitchList), 3, 1, B_NONE, R_VOLATILE, { SETUP(S_HAB), DATA(16, 0), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryTaskSizePos", F(WinQueryTaskSizePos), 3, 1, B_NONE, R_SAME, { SETUP(S_HAB), VALUE(0), DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WinQueryTaskTitle", F(WinQueryTaskTitle), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(16, 0), VALUE(0x10) }, 0, { { 0, 0, 0, 0 } } },
    /* WinCreateHelpInstance: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* WinCreateHelpTable: not made, it needs a help instance; a unit test reads a table past 4 GB (a_help_table_past_4_gb_is_read_where_it_is). */
    /* SplQmOpen: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* SplQmStartDoc: not made, no spooler handle. */
    /* SplQmWrite: not made, no spooler handle. */
    { "SplQueryDevice", F(SplQueryDevice), 6, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), VALUE(0), DATA(256, 0), VALUE(256), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumDevice", F(SplEnumDevice), 8, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplQueryQueue", F(SplQueryQueue), 6, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), VALUE(0), DATA(256, 0), VALUE(256), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumQueue", F(SplEnumQueue), 8, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumDriver", F(SplEnumDriver), 8, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumQueueProcessor", F(SplEnumQueueProcessor), 8, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumPort", F(SplEnumPort), 8, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "SplEnumPrinter", F(SplEnumPrinter), 9, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), VALUE(0), VALUE(0), DATA(16, 0), VALUE(0x10), DATA(4, 0), DATA(4, 0), DATA(4, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinFontDlg: not made, a dialog runs, its structure laid out by the program: we_pm_test makes it past 4 GB. */
    /* WinDefFontDlgProc: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinFileDlg: not made, a dialog runs, its structure laid out by the program: we_pm_test makes it past 4 GB. */
    /* WinDefFileDlgProc: not made, its message parameters are pointers only by the message: we_pm_controls holds them. */
    /* WinFreeFileDlgList: not made, its structure is memory Warpine gives, at one place. */
    /* WrpBuiltinWindowProc: not made, its parameters are a message's: we_pm_controls sends them. */
    { "WrpRegisterUnwindTables", F(WrpRegisterUnwindTables), 1, 1, B_NONE, R_SAME, { DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpDeregisterUnwindTables", F(WrpDeregisterUnwindTables), 1, 1, B_NONE, R_SAME, { DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryUnwindTables", F(WrpQueryUnwindTables), 2, 1, B_NONE, R_SAME, { DATA(8, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryRuntimeBlock", F(WrpQueryRuntimeBlock), 1, 1, B_NONE, R_SAME, { DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpLoadIcon", F(WrpLoadIcon), 2, 1, B_NONE, R_VOLATILE, { STRING("folder", 0), VALUE(0x20) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryPackageInfo", F(WrpQueryPackageInfo), 2, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), DATA(1381, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpLoadPackageIcon", F(WrpLoadPackageIcon), 2, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), VALUE(0x20) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryPackageSigner", F(WrpQueryPackageSigner), 3, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusOpen", F(WrpBusOpen), 1, 1, B_NONE, R_SAME, { DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusRequestName", F(WrpBusRequestName), 2, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("org.warpine.Places%c", AF_PER_PLACE) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusReleaseName", F(WrpBusReleaseName), 2, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("org.warpine.Nobody", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusSubscribe", F(WrpBusSubscribe), 4, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("", 0), STRING("org.warpine.Places", 0), STRING("Changed", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusUnsubscribe", F(WrpBusUnsubscribe), 4, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("", 0), STRING("org.warpine.Places", 0), STRING("Changed", 0) }, 0, { { 0, 0, 0, 0 } } },
    /* WrpBusCall: not made, a call to a name nobody owns waits for its provider; bus_test makes calls. */
    { "WrpBusEmit", F(WrpBusEmit), 5, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("/org/warpine/Places", 0), STRING("org.warpine.Places", 0), STRING("Changed", 0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusReceive", F(WrpBusReceive), 4, 1, B_NONE, R_SAME, { SETUP(S_HBUS), DATA(1288, 0), DATA(16, 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusReply", F(WrpBusReply), 3, 1, B_NONE, R_SAME, { SETUP(S_HBUS), VALUE(0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusReplyError", F(WrpBusReplyError), 4, 1, B_NONE, R_SAME, { SETUP(S_HBUS), VALUE(0), STRING("org.warpine.Error", 0), STRING("text", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusFreeAny", F(WrpBusFreeAny), 1, 1, B_NONE, R_SAME, { DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusQueryCallerAccess", F(WrpBusQueryCallerAccess), 4, 1, B_NONE, R_SAME, { SETUP(S_HBUS), VALUE(0), STRING("C:\\NOBODY.TXT", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpShowHostNotification", F(WrpShowHostNotification), 2, 1, B_NONE, R_SAME, { STRING("", 0), STRING("body", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpShowHostNotificationIcon", F(WrpShowHostNotificationIcon), 3, 1, B_NONE, R_SAME, { STRING("", 0), STRING("body", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpShowHostNotificationEx", F(WrpShowHostNotificationEx), 6, 1, B_NONE, R_SAME, { STRING("", 0), STRING("body", 0), VALUE(0), STRING("", 0), VALUE(0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpIoOpenQueue", F(WrpIoOpenQueue), 3, 1, B_NONE, R_SAME, { DATA(4, AF_VOLATILE), VALUE(0x4), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpIoSubmit", F(WrpIoSubmit), 4, 1, B_NONE, R_SAME, { VALUE(0), DATA(24, 0), VALUE(0x1), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpIoWait", F(WrpIoWait), 5, 1, B_NONE, R_SAME, { VALUE(0), DATA(12, 0), VALUE(0x1), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpWpsReserveHandle", F(WrpWpsReserveHandle), 2, 1, B_NONE, R_SAME, { STRING("WPObject", 0), DATA(4, AF_VOLATILE) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryPipeClient", F(WrpQueryPipeClient), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpLoadModuleIcon", F(WrpLoadModuleIcon), 2, 1, B_NONE, R_SAME, { STRING("NOBODY", 0), VALUE(0x1) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpBusEmitTo", F(WrpBusEmitTo), 6, 1, B_NONE, R_SAME, { SETUP(S_HBUS), STRING("org.warpine.Nobody", 0), STRING("/org/warpine/Places", 0), STRING("org.warpine.Places", 0), STRING("Changed", 0), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryCallbackCaller", F(WrpQueryCallbackCaller), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpIoSubmit2", F(WrpIoSubmit2), 4, 1, B_NONE, R_SAME, { VALUE(0), DATA(32, 0), VALUE(0x1), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpGrantFile", F(WrpGrantFile), 3, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), STRING("C:\\NOBODY.TXT", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryPackageGrants", F(WrpQueryPackageGrants), 3, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpAllocMem", F(WrpAllocMem), 3, 1, B_NONE, R_SAME, { DATA(8, AF_VOLATILE), DATA(8, 0), VALUE(0x13) }, 1, { { 1, 0, 0, 0x1000 } } },
    { "WrpSetMem", F(WrpSetMem), 3, 1, B_NONE, R_SAME, { DATA(4096, 0), DATA(8, 0), VALUE(0x3) }, 1, { { 1, 0, 0, 0x1000 } } },
    { "WrpQueryMem", F(WrpQueryMem), 3, 1, B_NONE, R_SAME, { DATA(4096, 0), DATA(8, 0), DATA(4, 0) }, 1, { { 1, 0, 0, 0x1000 } } },
    { "WrpSetTaskbarButtonRect", F(WrpSetTaskbarButtonRect), 2, 1, B_NONE, R_SAME, { VALUE(0x1), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpClearEngineData", F(WrpClearEngineData), 1, 1, B_NONE, R_SAME, { STRING("no ID", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryEngineLanguages", F(WrpQueryEngineLanguages), 3, 1, B_NONE, R_SAME, { STRING("org.warpine.nobody", 0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpSetSessionLocale", F(WrpSetSessionLocale), 1, 1, B_NONE, R_SAME, { STRING("no locale", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryLocale", F(WrpQueryLocale), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryLocaleInfo", F(WrpQueryLocaleInfo), 4, 1, B_NONE, R_SAME, { STRING("LANG=ja_JP", 0), VALUE(0), DATA(44, 0), VALUE(0x2C) }, 0, { { 0, 0, 0, 0 } } },
    { "WrpQueryLanguages", F(WrpQueryLanguages), 3, 1, B_NONE, R_SAME, { STRING("ja:en", 0), DATA(64, 0), VALUE(0x40) }, 0, { { 0, 0, 0, 0 } } },
    /* DrgAccessDraginfo: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgAddStrHandle: not made, a handle made anew each time. */
    /* DrgDeleteDraginfoStrHandles: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgDrag: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgFreeDraginfo: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgFreeDragtransfer: not made, its structure is memory Warpine gives, at one place. */
    /* DrgPostTransferMsg: not made, its structure is memory Warpine gives, at one place. */
    /* DrgPushDraginfo: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgQueryDragitem: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgQueryDragitemCount: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgQueryDragitemPtr: not made, a DRAGINFO is memory Warpine gives, at one place. */
    { "DrgQueryNativeRMF", F(DrgQueryNativeRMF), 3, 1, B_NONE, R_SAME, { DATA(36, 0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgQueryNativeRMFLen", F(DrgQueryNativeRMFLen), 1, 1, B_NONE, R_SAME, { DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgQueryStrName", F(DrgQueryStrName), 3, 1, B_NONE, R_SAME, { VALUE(0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgQueryTrueType", F(DrgQueryTrueType), 3, 1, B_NONE, R_SAME, { DATA(36, 0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgQueryTrueTypeLen", F(DrgQueryTrueTypeLen), 1, 1, B_NONE, R_SAME, { DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* DrgSendTransferMsg: not made, its message parameters are a DRAGTRANSFER of Warpine's and flags, values by decision. */
    /* DrgSetDragPointer: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgSetDragImage: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgSetDragitem: not made, a DRAGINFO is memory Warpine gives, at one place. */
    { "DrgVerifyNativeRMF", F(DrgVerifyNativeRMF), 2, 1, B_NONE, R_SAME, { DATA(36, 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgVerifyRMF", F(DrgVerifyRMF), 3, 1, B_NONE, R_SAME, { DATA(36, 0), STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgVerifyTrueType", F(DrgVerifyTrueType), 2, 1, B_NONE, R_SAME, { DATA(36, 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgVerifyType", F(DrgVerifyType), 2, 1, B_NONE, R_SAME, { DATA(36, 0), STRING("NOSUCH.TMP", 0) }, 0, { { 0, 0, 0, 0 } } },
    { "DrgVerifyTypeSet", F(DrgVerifyTypeSet), 4, 1, B_NONE, R_SAME, { DATA(36, 0), STRING("NOSUCH.TMP", 0), VALUE(0x10), DATA(16, 0) }, 0, { { 0, 0, 0, 0 } } },
    /* DrgDragFiles: not made, it starts a drag, which waits for the user. */
    /* DrgAcceptDroppedFiles: not made, it changes the window. */
    /* DrgLazyDrag: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgLazyDrop: not made, no lazy drag is on. */
    /* DrgQueryDraginfoPtr: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgQueryDraginfoPtrFromDragitem: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* DrgReallocDraginfo: not made, a DRAGINFO is memory Warpine gives, at one place. */
    /* WinRegisterObjectClass: not made, it changes the Workplace classes. */
    /* WinDeregisterObjectClass: not made, it changes the Workplace classes. */
    /* WinEnumObjectClasses: not made, its chain holds the buffer's own addresses, which differ by place. */
    /* WinStoreWindowPos: not made, it writes the user profile. */
    { "WinRestoreWindowPos", F(WinRestoreWindowPos), 3, 1, B_NONE, R_SAME, { STRING("NOSUCH.TMP", 0), STRING("NOSUCH.TMP", 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    /* WinLoadFileIcon: not made, it makes a pointer each time. */
    /* WinSetFileIcon: not made, its structure is laid out by the program: we_pm_test makes it past 4 GB. */
    /* WinReplaceObjectClass: not made, it changes the Workplace classes. */
    /* WinSetObjectData: not made, it changes a Workplace object. */
    /* WinQueryObject: not made, it asks the Workplace Shell. */
    /* WinQueryObjectPath: not made, it asks the Workplace Shell. */
    /* WinCreateObject: not made, it makes a Workplace object. */
    /* ImAssociateInstance: not made, it changes the window's instance: we_im_test makes it. */
    /* ImCreateInstance: not made, it makes an instance each time: we_im_test makes it. */
    { "ImGetInstance", F(ImGetInstance), 2, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryDefaultIMWindow", F(ImQueryDefaultIMWindow), 2, 1, B_NONE, R_SAME, { SETUP(S_HWND), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryRegisterWordType", F(ImQueryRegisterWordType), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(36, 0), DATA(36, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImRegisterWord", F(ImRegisterWord), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(4, 0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImDeregisterWord", F(ImDeregisterWord), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(4, 0), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImShowIMEDlg", F(ImShowIMEDlg), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0), DATA(20, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImEscape", F(ImEscape), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryCandidateList", F(ImQueryCandidateList), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0xFFFFFFFF), DATA(36, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryCandidateWindowPos", F(ImQueryCandidateWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(32, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetCandidateWindowPos", F(ImSetCandidateWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(32, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryConversionFont", F(ImQueryConversionFont), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(56, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetConversionFont", F(ImSetConversionFont), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(56, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImGetConversionString", F(ImGetConversionString), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0x1), DATA(16, 0), DATA(4, 0) }, 1, { { 3, 0, 0, 0x10 } } },
    { "ImSetConversionString", F(ImSetConversionString), 6, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0), DATA(4, 0), VALUE(0), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryConversionWindowPos", F(ImQueryConversionWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(28, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetConversionWindowPos", F(ImSetConversionWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(28, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImGetResultString", F(ImGetResultString), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0x10000), DATA(16, 0), DATA(4, 0) }, 1, { { 3, 0, 0, 0x10 } } },
    { "ImQueryInfoMsg", F(ImQueryInfoMsg), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0x4), DATA(16, 0), DATA(4, 0) }, 1, { { 3, 0, 0, 0x10 } } },
    { "ImQueryStatusWindowPos", F(ImQueryStatusWindowPos), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetStatusWindowPos", F(ImSetStatusWindowPos), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImConvertString", F(ImConvertString), 5, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(4, 0), DATA(36, 0), DATA(4, 0), VALUE(0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryIMMode", F(ImQueryIMMode), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(4, 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryIMEInfo", F(ImQueryIMEInfo), 3, 1, B_NONE, R_SAME, { VALUE(0x1), DATA(128, 0), DATA(4, 0) }, 1, { { 2, 0, 0, 0x80 } } },
    { "ImQueryIMEProperty", F(ImQueryIMEProperty), 3, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0x1), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImIsIMEMessage", F(ImIsIMEMessage), 5, 1, B_NONE, R_SAME, { SETUP(S_HWND), VALUE(0), VALUE(0x0), VALUE(0x0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryIMEList", F(ImQueryIMEList), 3, 1, B_NONE, R_SAME, { VALUE(0), DATA(4, 0), DATA(4, 0) }, 1, { { 2, 0, 0, 0x1 } } },
    { "ImQueryCurrentIME", F(ImQueryCurrentIME), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryMsgQueueProperty", F(ImQueryMsgQueueProperty), 2, 1, B_NONE, R_SAME, { SETUP(S_HMQ), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryConversionAngle", F(ImQueryConversionAngle), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryConversionFontSize", F(ImQueryConversionFontSize), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetConversionAngle", F(ImSetConversionAngle), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImSetConversionFontSize", F(ImSetConversionFontSize), 2, 1, B_NONE, R_SAME, { SETUP(S_HIMI), DATA(8, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryIMEID", F(ImQueryIMEID), 2, 1, B_NONE, R_SAME, { STRING("WARPINE", 0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImQueryDefaultIME", F(ImQueryDefaultIME), 2, 1, B_NONE, R_SAME, { VALUE(0), DATA(4, 0) }, 0, { { 0, 0, 0, 0 } } },
    { "ImGetStatusString", F(ImGetStatusString), 4, 1, B_NONE, R_SAME, { SETUP(S_HIMI), VALUE(0x20), DATA(16, 0), DATA(4, 0) }, 1, { { 3, 0, 0, 0x10 } } },
