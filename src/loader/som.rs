// SPDX-License-Identifier: GPL-3.0-or-later
//
//! SOM.DLL: the System Object Model runtime kernel (ADR-0059, ADR-0060),
//! from the public SOM documentation (*SOM Programming Guide* and
//! *Reference*, "SOMObject", "SOMClass", "SOMClassMgr", the SOM functions
//! and runtime variables; as on EDM/2).
//!
//! - **Objects.** The first word of every SOM object points to its class's
//!   method table; a class is itself an object (an instance of its
//!   metaclass, `SOMClass` by default) and carries its metaclass's instance
//!   data. The guest sees:
//!   - method tables: IBM's `somMethodTab` header, then the entries;
//!   - class objects (the metaclass's method table, then the metaclass's
//!     instance data);
//!   - the `ClassData` of the root classes (`SOMObjectClassData`,
//!     `SOMClassClassData`, `SOMClassMgrClassData`), `SOMClassMgrObject`
//!     and the runtime variables (`SOMMalloc` … `SOM_AssertLevel`),
//!     exported as data.
//! - **Host records.** Every class is also kept here ([`SomRuntime`]):
//!   name, parents, metaclass, its methods, instance layout. Method and
//!   data lookups (`somResolve`, `somClassResolve`, `somDataResolve`)
//!   answer from these records, so a guest that overwrites a method table
//!   cannot steer them.
//! - **Tokens.** A method token names one method introduced by one class
//!   (its index in the runtime's method list plus one); each class maps
//!   the tokens it supports to its procedures, so a token is valid for the
//!   introducing class and every descendant, however many parents they
//!   have. A data token is the introducing class's object: each class
//!   knows where every ancestor's instance data lies in its instances.
//! - **Multiple inheritance.** A class's methods start with its first
//!   parent's; later parents add the methods it lacks, and an override
//!   from a later parent replaces an implementation the earlier ones left
//!   at the introducer's. Instance data of an ancestor reached twice is
//!   laid out once.
//! - **Metaclasses.** `WrpSomMetaclassFor` gives a binding the metaclass
//!   for a new class: the requested one if it descends from the parent's
//!   metaclass, else the parent's if that descends from the requested one,
//!   else a derived metaclass with both as parents, made once.
//! - **Root classes.** The methods of `SOMObject`, `SOMClass` and
//!   `SOMClassMgr` are API thunks of this module, so their method tables
//!   hold thunk addresses like any guest procedure's. `somNew` calls the
//!   object's `somDefaultInit`, whose root implementation calls its
//!   `somInit`; `somFree` and `somDestruct` call its `somUninit` — guest
//!   overrides included — through call chains (ADR-0026).
//! - **Building classes** uses the documented `SOMClass` methods:
//!   `somNew` on a metaclass, `somInitClass` / `somInitMIClass`,
//!   `somAddStaticMethod`, `somOverrideSMethod`, `somClassReady`.
//! - **Memory.** Objects, method tables and `SOMMalloc` blocks come from a
//!   heap of 64 KB arenas ([`SomHeap`]); `somPrintf` formats as C does.
//!
//! - **Ordinals** (ADR-0070). 1–47 are IBM's SOM 1.0 exports as osFree
//!   lists them (`SOM/som/makefile` in osfree-project/osfree,
//!   BSD-3-Clause): data 1–19, functions 20–47. Warpine's own exports and
//!   the SOM 2.x functions whose IBM numbers are unknown use 3072–4095.
//!
//! - **IBM's layouts** (ADR-0072). The root classes' `ClassData` follow
//!   IBM's release orders, method tables have the `somMethodTab` header and
//!   `CClassData.parentMtab` is a `somParentMtabStruct`, as the OS/2 Warp 4
//!   Toolkit headers give them; root methods Warpine lacks raise
//!   `SOMERROR_NotImplementedYet` with the Ignore severity (20171).
//!
//! Warpine's choices (unverified against IBM's SOM): the token encodings,
//! osFree's ordinals, the Toolkit copy the layouts come from, the fields of
//! `somParentMtabStruct` left 0, the resolution rule of multiple
//! inheritance, the derived metaclass's name, what `somPrintSelf`,
//! `somDumpSelf` and a kept `somAssert` print, the indentation of
//! `somPrefixLevel`, `somCheckArgs`'s levels, `somConstructClass`'s wait
//! for another thread (30 s at most), and `somSaveMetrics` and
//! `somWriteMetrics`, which do nothing.

use std::collections::{HashMap, HashSet};

/// How long `somConstructClass` waits for another thread building the same
/// class before building it itself (Warpine's own).
const CONSTRUCT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

use super::constants::{MAGIC_API_BASE, SOM_BASE, STDOUT_HANDLE};
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::guest_ptr::GuestPtr;
use super::{ApiResult, Loader, MutexExt};

// SOM.DLL's ordinals 1–47 are IBM's SOM 1.0 exports as osFree lists them:
// the `EXPORTS` of `SOM/som/makefile` in osfree-project/osfree
// (https://github.com/osfree-project/osfree, BSD-3-Clause; ADR-0070).
// They are not verified
// against IBM's `som.lib`. Ordinals 48–3071 are left to IBM's later
// exports, which are not known yet; Warpine's own exports use 3072–4095
// (the SOM module is SOM_ORDINALS wide).

/// Data exports 1–19: their addresses, not thunks
/// (`Loader::som_data_address`).
pub const SOM_VAR_CALLOC: u32 = 1;
pub const SOM_CLASS_CCLASS_DATA: u32 = 2;
pub const SOM_CLASS_CLASS_DATA: u32 = 3;
pub const SOM_VAR_CLASS_INIT_FUNC_NAME: u32 = 4;
pub const SOM_CLASS_MGR_CCLASS_DATA: u32 = 5;
pub const SOM_CLASS_MGR_CLASS_DATA: u32 = 6;
pub const SOM_CLASS_MGR_OBJECT: u32 = 7;
pub const SOM_VAR_DELETE_MODULE: u32 = 8;
pub const SOM_VAR_ERROR: u32 = 9;
pub const SOM_VAR_FREE: u32 = 10;
pub const SOM_VAR_LOAD_MODULE: u32 = 11;
pub const SOM_VAR_MALLOC: u32 = 12;
pub const SOM_OBJECT_CCLASS_DATA: u32 = 13;
pub const SOM_OBJECT_CLASS_DATA: u32 = 14;
pub const SOM_VAR_OUT_CHAR: u32 = 15;
pub const SOM_VAR_REALLOC: u32 = 16;
pub const SOM_ASSERT_LEVEL: u32 = 17;
pub const SOM_TRACE_LEVEL: u32 = 18;
pub const SOM_WARN_LEVEL: u32 = 19;
/// The first and last data exports.
pub const SOM_FIRST_DATA: u32 = SOM_VAR_CALLOC;
pub const SOM_LAST_DATA: u32 = SOM_WARN_LEVEL;

/// IBM's SOM 1.0 functions (osFree's numbers).
pub const SOM_CLASS_MGR_NEW_CLASS: u32 = 20;
pub const SOM_CLASS_NEW_CLASS: u32 = 21;
pub const SOM_OBJECT_NEW_CLASS: u32 = 22;
pub const SOM_ASSERT: u32 = 23;
pub const SOM_BEGIN_PERSISTENT_IDS: u32 = 24;
pub const SOM_CHECK_ARGS: u32 = 25;
pub const SOM_CHECK_ID: u32 = 26;
pub const SOM_COMPARE_IDS: u32 = 27;
pub const SOM_CONSTRUCT_CLASS: u32 = 28;
pub const SOM_END_PERSISTENT_IDS: u32 = 29;
pub const SOM_ENVIRONMENT_NEW: u32 = 30;
pub const SOM_ID_FROM_STRING: u32 = 31;
pub const SOM_L_PRINTF: u32 = 32;
pub const SOM_PARENT_RESOLVE: u32 = 33;
pub const SOM_PREFIX_LEVEL: u32 = 34;
pub const SOM_PRINTF: u32 = 35;
pub const SOM_REGISTER_ID: u32 = 36;
pub const SOM_RESOLVE: u32 = 37;
pub const SOM_SAVE_METRICS: u32 = 38;
pub const SOM_SET_EXPECTED_IDS: u32 = 39;
pub const SOM_STRING_FROM_ID: u32 = 40;
pub const SOM_TEST: u32 = 41;
pub const SOM_TEST_CLS: u32 = 42;
pub const SOM_TOTAL_REG_IDS: u32 = 43;
pub const SOM_UNIQUE_KEY: u32 = 44;
pub const SOM_VPRINTF: u32 = 45;
pub const SOM_WRITE_METRICS: u32 = 46;
pub const SOM_DATA_RESOLVE: u32 = 47;
/// The last of IBM's ordinals Warpine knows.
pub const SOM_LAST_IBM: u32 = SOM_DATA_RESOLVE;

/// The first ordinal of Warpine's own exports: below it, IBM's.
pub const SOM_FIRST_PRIVATE: u32 = 3072;
/// SOM 2.x functions whose IBM ordinals are not known: imported by name.
pub const SOM_RESOLVE_BY_NAME: u32 = 3072;
pub const SOM_CLASS_RESOLVE: u32 = 3073;
pub const SOM_GET_GLOBAL_ENVIRONMENT: u32 = 3074;
pub const SOM_IS_OBJ: u32 = 3075;
/// `somSetOutChar(routine)`: the routine `somPrintf` writes through.
pub const SOM_SET_OUT_CHAR: u32 = 3076;
/// `somParentNumResolve(parentMtab, n, token)` (SOM 2.x; ADR-0072).
pub const SOM_PARENT_NUM_RESOLVE: u32 = 3077;
/// `somBuildClass(inheritVars, sci, major, minor)` (SOM 2.x; ADR-0073).
pub const SOM_BUILD_CLASS: u32 = 3078;
/// `somDataResolveChk(obj, dToken)`: `somDataResolve` that returns NULL
/// instead of raising an error.
pub const SOM_DATA_RESOLVE_CHK: u32 = 3079;
/// The procedures the runtime variables `SOMMalloc` … `SOMFree` hold.
pub const SOM_MALLOC: u32 = 3080;
pub const SOM_CALLOC: u32 = 3081;
pub const SOM_REALLOC: u32 = 3082;
pub const SOM_FREE_MEM: u32 = 3083;
/// `WrpSomMetaclassFor(requested, parent)`: the metaclass of a new class.
pub const SOM_METACLASS_FOR: u32 = 3084;
/// The procedures the runtime variables `SOMLoadModule`,
/// `SOMDeleteModule`, `SOMError`, `SOMOutCharRoutine` and
/// `SOMClassInitFuncName` hold at first.
pub const SOM_DEFAULT_LOAD_MODULE: u32 = 3085;
pub const SOM_DEFAULT_DELETE_MODULE: u32 = 3086;
pub const SOM_DEFAULT_ERROR: u32 = 3087;
pub const SOM_DEFAULT_OUT_CHAR: u32 = 3088;
pub const SOM_DEFAULT_CLASS_INIT_FUNC_NAME: u32 = 3089;
/// `WrpSomDataExport(ordinal)`: the address of SOM data export
/// `ordinal` (1–19), for programs linked by lx-link, whose imports are
/// call thunks (the SDK's `som.h` reaches `SOMObjectClassData` & co.
/// through it; ADR-0122).
pub const SOM_DATA_EXPORT: u32 = 3090;
/// `WrpSomInitCtrlNew(cls)` / `WrpSomInitCtrlFree(ctrl)`: a control block
/// of Warpine's initializer / destructor protocol for an instance of
/// `cls`, and its release (ADR-0122).
pub const SOM_INIT_CTRL_NEW: u32 = 3091;
pub const SOM_INIT_CTRL_FREE: u32 = 3092;
/// `WrpSomInitWalk(obj)` / `WrpSomDestructWalk(obj, doFree)`: run the
/// protocol for `obj`'s class from the kernel — what an initializer or
/// destructor a class inherited hands over to (ADR-0122). `SOMObject`'s
/// own `somDefaultInit` / `somDestruct` stay as SOM 1.x code expects.
pub const SOM_INIT_WALK: u32 = 3093;
pub const SOM_DESTRUCT_WALK: u32 = 3094;
/// `WrpSomSetDirectInitClasses(cls, n, names)`: the ancestors class `cls`'s
/// initializers visit, in that order, instead of its parents (the
/// `directinitclasses` modifier; somidl's bindings call it after
/// `somBuildClass`, ADR-0122). `names` is an array of `n` somIds.
pub const SOM_SET_DIRECT_INIT_CLASSES: u32 = 3095;
/// Exceptions in an `Environment` (SOM Programming Reference; IBM's
/// ordinals unknown, so Warpine's, imported by name): `somSetException(ev,
/// major, exceptionName, params)`, `somExceptionId(ev)`,
/// `somExceptionValue(ev)`, `somExceptionFree(ev)` (ADR-0122, stage S4).
pub const SOM_SET_EXCEPTION: u32 = 3096;
pub const SOM_EXCEPTION_ID: u32 = 3097;
pub const SOM_EXCEPTION_VALUE: u32 = 3098;
pub const SOM_EXCEPTION_FREE: u32 = 3099;
/// `somMainProgram()` (the runtime, as somEnvironmentNew) and
/// `somEnvironmentEnd()` (nothing to release: the runtime lives as long
/// as the process), by name.
pub const SOM_MAIN_PROGRAM: u32 = 3100;
pub const SOM_ENVIRONMENT_END: u32 = 3101;
/// Dynamic dispatch (ADR-0126; IBM's ordinals unknown, so Warpine's):
/// `somApply`, `somVaBuf_create` / `_add` / `_get_valist` / `_destroy`,
/// `somvalistGetTarget` / `SetTarget`.
pub const SOM_APPLY: u32 = 3102;
pub const SOM_VA_BUF_CREATE: u32 = 3103;
pub const SOM_VA_BUF_ADD: u32 = 3104;
pub const SOM_VA_BUF_GET_VALIST: u32 = 3105;
pub const SOM_VA_BUF_DESTROY: u32 = 3106;
pub const SOM_VALIST_GET_TARGET: u32 = 3107;
pub const SOM_VALIST_SET_TARGET: u32 = 3108;
/// `WrpSomVLPrintf(level, fmt, ap)`: `somLPrintf` with a `va_list`, which
/// the WE SDK's varargs `somLPrintf` calls (ADR-0189; Warpine's own).
pub const SOM_VL_PRINTF: u32 = 3122;
/// A `somMethodData`'s words: id, type, descriptor, token, method,
/// shared data.
const METHOD_DATA_WORDS: u32 = 6;
/// An `Environment`'s words (indices): `_major`, the exception's name,
/// its value.
const ENV_MAJOR: u32 = 0;
const ENV_EXCEPTION_NAME: u32 = 1;
const ENV_EXCEPTION_PARAMS: u32 = 2;
/// The most threads with their own somSetOutChar routine.
const MAX_THREAD_ROUTINES: usize = 4096;
/// The words of a `somInitInfo` entry: class, own `somDefaultInit`, own
/// `somDestruct`, the class's data offset in the instance.
pub const SOM_INIT_INFO_WORDS: u32 = 4;
/// The words of a `somInitCtrl` header: mask, info, info size, count;
/// the mask's bytes follow it.
pub const SOM_INIT_CTRL_WORDS: u32 = 4;
/// What an unknown method token resolves to: a procedure returning 0.
pub const SOM_METHOD_ERROR: u32 = 3199;
/// The procedure of root methods Warpine does not implement yet: it
/// raises `SOMERROR_NotImplementedYet` with the Ignore severity (20171)
/// and returns 0.
pub const SOM_METHOD_NOT_IMPLEMENTED: u32 = 3198;
// The root classes' methods follow: SOMObject's from 3200, SOMClass's
// from 3300, SOMClassMgr's from 3400; the module has SOM_ORDINALS.
const _: () = assert!(SOM_LAST_IBM < SOM_FIRST_PRIVATE && SOM_RESOLVE_BY_NAME >= SOM_FIRST_PRIVATE);
/// The last ordinal of Warpine's own exports (SOMClassMgr's last method).
pub const SOM_LAST_PRIVATE: u32 = 3414;
const _: () = assert!(SOM_LAST_PRIVATE < super::constants::SOM_ORDINALS);
/// A method of a root class Warpine does not implement yet: its token
/// resolves to [`SOM_METHOD_NOT_IMPLEMENTED`].
const NOT_IMPLEMENTED: u32 = 0;
/// The methods of `SOMObject`, `SOMClass` and `SOMClassMgr` in IBM's
/// release order (the `releaseorder` of `somobj.idl`, `somcls.idl` and
/// `somcm.idl` in the OS/2 Warp 4 Toolkit, ADR-0072), with the ordinal of
/// Warpine's procedure. Their `ClassData` hold the tokens in this order,
/// so a program built with IBM's bindings finds each method at IBM's
/// offset.
pub const SOMOBJECT_METHODS: &[(u32, &str)] = &[
    (3200, "somInit"), (3201, "somUninit"), (3202, "somFree"), (3216, "somDefaultVCopyInit"),
    (3204, "somGetClassName"), (3203, "somGetClass"), (3206, "somIsA"), (3208, "somRespondsTo"),
    (3207, "somIsInstanceOf"), (3205, "somGetSize"), (3210, "somDumpSelf"), (3211, "somDumpSelfInt"),
    (3209, "somPrintSelf"), (3217, "somDefaultConstVCopyInit"), (3226, "somDispatchV"),
    (3227, "somDispatchL"), (3228, "somDispatchA"), (NOT_IMPLEMENTED, "somDispatchD"),
    (3224, "somDispatch"), (3225, "somClassDispatch"), (3222, "somCastObj"),
    (3223, "somResetObj"), (3212, "somDefaultInit"), (3213, "somDestruct"),
    (NOT_IMPLEMENTED, "somPrivate1"), (NOT_IMPLEMENTED, "somPrivate2"),
    (3214, "somDefaultCopyInit"), (3215, "somDefaultConstCopyInit"),
    (3218, "somDefaultAssign"), (3219, "somDefaultConstAssign"),
    (3220, "somDefaultVAssign"), (3221, "somDefaultConstVAssign"),
];
/// Whether SOM ordinal `ord` is the procedure of a root class's method
/// (not another export of the module, nor the not-implemented one).
pub fn is_root_method(ord: u32) -> bool {
    ord != NOT_IMPLEMENTED
        && [SOMOBJECT_METHODS, SOMCLASS_METHODS, SOMCLASSMGR_METHODS].iter().any(|t| t.iter().any(|&(o, _)| o == ord))
}

pub const SOMCLASS_METHODS: &[(u32, &str)] = &[
    (3300, "somNew"), (3328, "somRenew"), (3310, "somInitClass"), (3313, "somClassReady"),
    (3302, "somGetName"), (3303, "somGetParent"), (3309, "somDescendedFrom"), (3317, "somCheckVersion"),
    (3321, "somFindMethod"), (3322, "somFindMethodOk"), (3315, "somSupportsMethod"),
    (3307, "somGetNumMethods"), (3304, "somGetInstanceSize"), (3320, "somGetInstanceOffset"),
    (3305, "somGetInstancePartSize"), (3333, "somGetMethodIndex"),
    (3308, "somGetNumStaticMethods"), (NOT_IMPLEMENTED, "somGetPClsMtab"), (3319, "somGetClassMtab"),
    (3311, "somAddStaticMethod"), (3312, "somOverrideSMethod"), (3340, "somAddDynamicMethod"),
    (NOT_IMPLEMENTED, "somcPrivate0"), (NOT_IMPLEMENTED, "somGetApplyStub"), (3323, "somFindSMethod"),
    (3324, "somFindSMethodOk"), (3337, "somGetMethodDescriptor"),
    (3334, "somGetNthMethodInfo"), (3341, "somSetClassData"),
    (3342, "somGetClassData"), (3301, "somNewNoInit"), (3329, "somRenewNoInit"),
    (3306, "somGetInstanceToken"), (3332, "somGetMemberToken"), (NOT_IMPLEMENTED, "somcPrivate1"),
    (3335, "somGetMethodData"), (NOT_IMPLEMENTED, "somOverrideMtab"), (3314, "somGetMethodToken"),
    (3338, "somGetParents"), (NOT_IMPLEMENTED, "somGetPClsMtabs"), (3316, "somInitMIClass"),
    (3318, "somGetVersionNumbers"), (3325, "somLookupMethod"),
    (3339, "_get_somInstanceDataOffsets"), (3330, "somRenewNoZero"),
    (3331, "somRenewNoInitNoZero"), (3326, "somAllocate"), (3327, "somDeallocate"),
    (NOT_IMPLEMENTED, "somGetRdStub"), (3336, "somGetNthMethodData"),
    (NOT_IMPLEMENTED, "somcPrivate2"), (NOT_IMPLEMENTED, "somcPrivate3"),
    (NOT_IMPLEMENTED, "_get_somDirectInitClasses"), (NOT_IMPLEMENTED, "somcPrivate5"),
    (NOT_IMPLEMENTED, "somcPrivate6"), (NOT_IMPLEMENTED, "somcPrivate7"), (NOT_IMPLEMENTED, "somcPrivate8"),
    (NOT_IMPLEMENTED, "somcPrivate9"), (NOT_IMPLEMENTED, "somcPrivate10"), (NOT_IMPLEMENTED, "somcPrivate11"),
    (NOT_IMPLEMENTED, "somcPrivate12"), (NOT_IMPLEMENTED, "somDefinedMethod"),
    (NOT_IMPLEMENTED, "somcPrivate13"), (NOT_IMPLEMENTED, "somcPrivate14"),
    (NOT_IMPLEMENTED, "somcPrivate15"), (NOT_IMPLEMENTED, "somcPrivate16"),
    (NOT_IMPLEMENTED, "somcPrivate17"), (NOT_IMPLEMENTED, "somcPrivate18"),
    (NOT_IMPLEMENTED, "somcPrivate19"), (NOT_IMPLEMENTED, "somcPrivate20"),
    (NOT_IMPLEMENTED, "_get_somDataAlignment"), (NOT_IMPLEMENTED, "somcPrivate21"),
    (NOT_IMPLEMENTED, "somcPrivate22"), (NOT_IMPLEMENTED, "somcPrivate23"),
    (NOT_IMPLEMENTED, "somcPrivate24"), (NOT_IMPLEMENTED, "somcPrivate25"),
];
pub const SOMCLASSMGR_METHODS: &[(u32, &str)] = &[
    (3403, "somFindClsInFile"), (3400, "somFindClass"), (3401, "somClassFromId"), (3402, "somRegisterClass"),
    (3406, "somUnregisterClass"), (3404, "somLocateClassFile"), (3405, "somLoadClassFile"),
    (3407, "somUnloadClassFile"), (3408, "somGetInitFunction"), (3411, "somMergeInto"),
    (3409, "somGetRelatedClasses"), (3410, "somSubstituteClass"),
    (3413, "_get_somInterfaceRepository"), (3414, "_set_somInterfaceRepository"),
    (3412, "_get_somRegisteredClasses"), (NOT_IMPLEMENTED, "somBeginPersistentClasses"),
    (NOT_IMPLEMENTED, "somEndPersistentClasses"), (NOT_IMPLEMENTED, "somcmPrivate1"),
    (NOT_IMPLEMENTED, "somcmPrivate2"), (NOT_IMPLEMENTED, "somRegisterClassLibrary"),
    (NOT_IMPLEMENTED, "somJoinAffinityGroup"), (NOT_IMPLEMENTED, "somUnregisterClassLibrary"),
];

/// The token of `SOMObject` method `name`: its place in the release
/// order plus one (the runtime makes SOMObject's tokens first).
/// The token of `SOMClass` method `name`: SOMObject's come first.
const fn class_token(name: &str) -> u32 {
    let mut i = 0;
    while i < SOMCLASS_METHODS.len() {
        if str_eq(SOMCLASS_METHODS[i].1, name) { return (SOMOBJECT_METHODS.len() + i) as u32 + 1; }
        i += 1;
    }
    panic!("not a SOMClass method")
}

/// The token of `SOMClassMgr` method `name`: SOMObject's and SOMClass's
/// come first.
const fn mgr_token(name: &str) -> u32 {
    let mut i = 0;
    while i < SOMCLASSMGR_METHODS.len() {
        if str_eq(SOMCLASSMGR_METHODS[i].1, name) {
            return (SOMOBJECT_METHODS.len() + SOMCLASS_METHODS.len() + i) as u32 + 1;
        }
        i += 1;
    }
    panic!("not a SOMClassMgr method")
}

const fn root_token(name: &str) -> u32 {
    let mut i = 0;
    while i < SOMOBJECT_METHODS.len() {
        if str_eq(SOMOBJECT_METHODS[i].1, name) { return i as u32 + 1; }
        i += 1;
    }
    panic!("not a SOMObject method")
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() { return false; }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] { return false; }
        i += 1;
    }
    true
}

/// Most classes a process defines (Warpine's bound).
pub const MAX_CLASSES: usize = 4096;
/// Most methods of one class, and most methods of all classes.
pub const MAX_METHODS: usize = 4096;
pub const MAX_TOKENS: usize = 65536;
/// Most parents of one class.
pub const MAX_PARENTS: usize = 16;
/// Most objects alive at once.
pub const MAX_INSTANCES: usize = 1 << 20;
/// Most distinct `somId`s.
pub const MAX_IDS: usize = 65536;
/// Largest instance data of one class, in bytes.
pub const MAX_INSTANCE_DATA: u32 = 16 << 20;
/// Longest class or method name, in bytes.
pub const MAX_NAME: usize = 255;
/// Largest `SOMMalloc` block, and most live blocks.
pub const MAX_ALLOC: u32 = 64 << 20;
pub const MAX_BLOCKS: usize = 1 << 20;
/// Longest `somPrintf` output, in bytes.
pub const MAX_PRINT: usize = 65536;
/// Why the kernel asks the Interface Repository for a class's `dllname`
/// modifier (ADR-0145 addendum): for `somLocateClassFile`, or to load the
/// class in `somFindClass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DllNameFor {
    Locate,
    Find { major: u32, minor: u32 },
}

/// The modifier naming a class's library (SOM Programming Reference,
/// `somLocateClassFile`).
const DLLNAME_MODIFIER: &str = "dllname";
/// The Interface Repository method the kernel calls for it.
const LOOKUP_MODIFIER: &str = "lookup_modifier";

/// How a class's file was loaded, and so how to read the calls' results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SomLoad {
    /// The default `SOMLoadModule`: module `hmod`'s `_DLL_InitTerm`s
    /// first, then its entry point.
    Default { hmod: u32 },
    /// A program's own `SOMLoadModule`: its result last, 0 for success.
    Program,
}

/// What the default `SOMLoadModule` calls in a module it loaded.
struct SomModuleCalls {
    /// The `_DLL_InitTerm`s of it and the modules loaded with it.
    inits: Vec<(u32, u32)>,
    /// Its initialization function, or `<Class>NewClass`.
    entry: CallStep,
}

/// The initialization function `somFindClass` asks `SOMLoadModule` to
/// call in a class's DLL (else `<Class>NewClass`).
pub const SOM_INIT_MODULE: &str = "SOMInitModule";
/// The file name errors the kernel raises give `SOMError` (Warpine's).
pub const SOM_KERNEL_FILE: &str = "som.dll";
/// Most arguments `somCheckArgs` looks at.
const MAX_ARGS: u32 = 1024;
/// A SOM error code's last digit: its severity; 9 is fatal.
const SOM_FATAL: u32 = 9;
/// Words of an `Environment` (`_major`, exception id, its parameters,
/// a reserved word).
const ENVIRONMENT_WORDS: u32 = 4;
/// Size of the heap's arenas; larger blocks get pages of their own.
const ARENA_SIZE: u32 = 64 << 10;
const SMALL_MAX: u32 = ARENA_SIZE / 2;
/// Tokens of the root methods the runtime calls itself.
const TOKEN_SOM_INIT: u32 = root_token("somInit");
const TOKEN_SOM_UNINIT: u32 = root_token("somUninit");
const TOKEN_SOM_DUMP_SELF_INT: u32 = root_token("somDumpSelfInt");
const TOKEN_SOM_DEFAULT_INIT: u32 = root_token("somDefaultInit");
const TOKEN_SOM_DESTRUCT: u32 = root_token("somDestruct");
const TOKEN_SOM_GET_NAME: u32 = class_token("somGetName");
const TOKEN_SOM_CLASS_READY: u32 = class_token("somClassReady");
const TOKEN_SOM_NEW: u32 = class_token("somNew");
/// The Interface Repository's class (ADR-0145): `somInterfaceRepository`
/// makes one when the program has made the class.
const REPOSITORY_CLASS: &str = "Repository";
/// The SDK's library of the Interface Repository classes (ADR-0145
/// addendum), loaded for `somInterfaceRepository` when the program has not
/// made the `Repository` class itself.
const REPOSITORY_FILE: &str = "SOMIR";
const TOKEN_SOM_LOCATE_CLASS_FILE: u32 = mgr_token("somLocateClassFile");
const TOKEN_SOM_FIND_CLS_IN_FILE: u32 = mgr_token("somFindClsInFile");
const TOKEN_SOM_LOAD_CLASS_FILE: u32 = mgr_token("somLoadClassFile");

/// One method a class supports: its token and procedure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub token: u32,
    pub proc: u32,
}

/// A class: its object, name, place in the hierarchy, methods and instance
/// layout.
#[derive(Debug, Clone, Default)]
pub struct SomClass {
    pub name: String,
    /// Guest copy of the name (`somGetName`).
    pub name_addr: u32,
    /// Parent class objects, left to right (none: `SOMObject` itself).
    pub parents: Vec<u32>,
    /// Metaclass object.
    pub meta: u32,
    /// The methods it supports, inherited ones first.
    pub slots: Vec<Slot>,
    /// Methods this class introduced.
    pub own_methods: usize,
    /// Where each class's instance data lies in an instance: (class
    /// object, offset), this class's last.
    pub parts: Vec<(u32, u32)>,
    /// Size of the class's own instance data.
    pub data_size: u32,
    /// Size of an instance.
    pub instance_size: u32,
    /// Guest method table (0 until `somClassReady`).
    pub mtab: u32,
    pub ready: bool,
    /// Major and minor version (`somInitClass`; 0.0: none given).
    pub version: (u32, u32),
    /// The ancestors its initializers visit instead of its parents
    /// (`directinitclasses`; empty: the parents).
    pub direct_init: Vec<u32>,
    /// Its `ClassData` structure (`somBuildClass`'s; 0: none known).
    pub class_data: u32,
}

impl SomClass {
    fn slot(&self, token: u32) -> Option<&Slot> {
        self.slots.iter().find(|s| s.token == token)
    }

    fn offset_of(&self, cls: u32) -> Option<u32> {
        self.parts.iter().find(|p| p.0 == cls).map(|p| p.1)
    }
}

/// The runtime's heap: 64 KB arenas carved into 16-byte-rounded blocks,
/// freed blocks kept by size; large blocks are pages of their own.
#[derive(Debug, Default)]
pub struct SomHeap {
    /// Live blocks and their rounded sizes.
    pub blocks: HashMap<u32, u32>,
    /// Live blocks with pages of their own.
    big: HashSet<u32>,
    /// Freed blocks by rounded size.
    free: HashMap<u32, Vec<u32>>,
    cursor: u32,
    end: u32,
}

impl SomHeap {
    /// The rounded size of a request (`None`: too large).
    pub fn rounded(size: u32) -> Option<u32> {
        let r = size.max(1).checked_add(15)? & !15;
        (r <= MAX_ALLOC).then_some(r)
    }

    /// A small block from the free lists or the current arena.
    fn take(&mut self, rounded: u32) -> Option<u32> {
        if let Some(at) = self.free.get_mut(&rounded).and_then(Vec::pop) { return Some(at); }
        if self.end - self.cursor < rounded { return None; }
        let at = self.cursor;
        self.cursor += rounded;
        Some(at)
    }

    /// A new arena; the rest of the old one becomes a free block.
    fn add_arena(&mut self, at: u32) {
        if self.end > self.cursor { self.free.entry(self.end - self.cursor).or_default().push(self.cursor); }
        (self.cursor, self.end) = (at, at + ARENA_SIZE);
    }
}

/// The process's SOM runtime.
/// A dynamic method: its name, procedure and apply stub, the procedure
/// the SOM Programming Reference describes for `somAddDynamicMethod`:
/// `stub(receiver, retValue, methodPtr, ap)`, which takes the receiver and
/// the arguments from the caller's `va_list` (0: none, so it is found but
/// not dispatched).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicMethod {
    pub name: String,
    pub proc: u32,
    pub stub: u32,
}

#[derive(Debug, Default)]
pub struct SomRuntime {
    pub initialized: bool,
    /// Bytes of a SOM word in this process (ADR-0189), set by `som_init`.
    pub word: u32,
    /// Classes by class object.
    pub classes: HashMap<u32, SomClass>,
    /// Ready classes by name.
    pub by_name: HashMap<String, u32>,
    /// Method tables → their class.
    pub mtabs: HashMap<u32, u32>,
    /// Every method: its introducing class and name (token = index + 1).
    pub methods: Vec<(u32, String)>,
    /// Derived metaclasses by (requested, parent's metaclass).
    pub derived: HashMap<(u32, u32), u32>,
    /// Objects `somNew` made and `somFree` has not freed.
    pub instances: HashSet<u32>,
    /// `somId`s by string.
    pub ids: HashMap<String, u32>,
    /// The root classes and the class manager.
    pub som_object: u32,
    pub som_class: u32,
    pub som_class_mgr: u32,
    pub mgr: u32,
    /// The global `Environment` and the exported data block.
    pub env: u32,
    pub data: u32,
    pub heap: SomHeap,
    /// Classes in the order they became ready (to tell which a module's
    /// loading made).
    pub ready_order: Vec<u32>,
    /// Each class's table of `somInitInfo` entries, made when first asked
    /// for: its address and number of entries (ADR-0122).
    pub init_tables: HashMap<u32, (u32, u32)>,
    /// The output routine each thread set with somSetOutChar.
    pub out_char: HashMap<u32, u32>,
    /// Objects somCastObj cast: their own method tables.
    pub casts: HashMap<u32, u32>,
    /// Objects whose memory a `somDestruct(doFree)` is freeing: a second
    /// free of one, on another thread, is refused (ADR-0191 rule 7).
    pub freeing: HashSet<u32>,
    /// Method tokens of unloaded classes that no class still has a slot
    /// for, given to new methods first (ADR-0191 rule 7).
    pub free_tokens: Vec<u32>,
    /// Classes made while the class manager loaded a module: its handle.
    /// (The handle is a `somToken`, whole: a program's own SOMLoadModule
    /// may give any.)
    pub modules: HashMap<u32, u64>,
    /// The class whose lookup loaded each module (the first of its
    /// affinity group, `somGetRelatedClasses`).
    pub module_cause: HashMap<u64, u32>,
    /// The guest copy of "SOMInitModule" the default
    /// `SOMClassInitFuncName` returns.
    pub init_func_name: u32,
    /// The guest copy of [`SOM_KERNEL_FILE`].
    pub kernel_file: u32,
    /// Data tokens of instance data at an offset inside a class's part
    /// (`somBuildClass`'s non-internal data): token → (class, offset).
    pub data_tokens: HashMap<u32, (u32, u32)>,
    /// Apply stubs (ADR-0126): method token → the stub its introducing
    /// class registered in a `somApplyInfo`.
    pub apply: HashMap<u32, u32>,
    /// Dynamic methods (`somAddDynamicMethod`, ADR-0126 addendum): class
    /// object → its own, in the order added. They have no token and no
    /// method-table slot; only lookups by name find them.
    pub dynamic: HashMap<u32, Vec<DynamicMethod>>,
    /// Nonstatic methods (SOM Programming Guide): their tokens. They
    /// cannot be overridden; a descendant adding a method of the same
    /// name reintroduces it, with a token of its own.
    pub nonstatic: HashSet<u32>,
    /// `somConstructClass`: the class data structures whose class is being
    /// built, by the thread building it.
    pub constructing: HashMap<u32, u32>,
    /// `_set_somInterfaceRepository`'s object (ADR-0145); 0 for none.
    pub interface_repository: u32,
    /// The `Repository` the kernel made for itself to read `dllname`
    /// modifiers (never handed out); 0 until then.
    pub own_repository: u32,
    /// The buffers of the live `somVaBuf`s: each one's record
    /// (`som_dispatch.rs`), the kernel's, never the header's words.
    pub va_buffers: HashMap<u32, super::som_dispatch::VaBufRecord>,
    /// `somSubstituteClass`: the class a lookup by an old class's name
    /// gives instead of it.
    pub substitutes: HashMap<String, u32>,
    /// The TypeCodes (ADR-0128).
    pub typecodes: super::som_typecode::TypeCodes,
}

impl SomRuntime {
    /// Whether a table here still holds `word`, a stand-in for a WE
    /// program's address in the reservation area (`we_alias::Keeper::Som`),
    /// after the call that gave it: an object, a class's `ClassData`, one
    /// a class is being built for, the interface repository, the class
    /// manager, or a `somVaBuf` the program placed. Everything else the
    /// tables hold is SOMMalloc's, code, or a copy. A new table that keeps
    /// a pointer the program gave joins this and [`Self::forget_words`].
    pub(crate) fn keeps(&self, word: u32) -> bool {
        self.instances.contains(&word) || self.constructing.contains_key(&word)
            || [self.interface_repository, self.own_repository, self.mgr].contains(&word)
            || self.va_buffers.values().any(|b| b.header == word)
            || self.classes.values().any(|c| c.class_data == word)
    }

    /// The memory `words` name is freed: the tables hold them no longer.
    /// (A class being built is left to the end of its building.)
    pub(crate) fn forget_words(&mut self, words: &HashSet<u32>) {
        for w in words {
            self.instances.remove(w);
            self.casts.remove(w);
            self.freeing.remove(w);
        }
        let kept = [&mut self.interface_repository, &mut self.own_repository, &mut self.mgr].into_iter()
            .chain(self.va_buffers.values_mut().map(|b| &mut b.header))
            .chain(self.classes.values_mut().map(|c| &mut c.class_data));
        for w in kept { if words.contains(w) { *w = 0; } }
    }

    /// The registered class a lookup by `name` gives (`somFindClass`,
    /// `somFindClsInFile`, `somClassFromId`): a substitute when
    /// `somSubstituteClass` made one, else the class of that name.
    pub fn lookup(&self, name: &str) -> Option<u32> {
        self.substitutes.get(name).or_else(|| self.by_name.get(name)).copied()
    }

    /// Whether class `cls` is `ancestor` or descends from it.
    pub fn descends(&self, cls: u32, ancestor: u32) -> bool {
        let mut seen = HashSet::new();
        let mut todo = vec![cls];
        while let Some(c) = todo.pop() {
            if c == ancestor { return true; }
            if seen.len() >= MAX_CLASSES || !seen.insert(c) { continue; }
            if let Some(k) = self.classes.get(&c) { todo.extend(&k.parents); }
        }
        false
    }

    /// The ancestors of `cls` that its initializers visit, each once:
    /// its direct-init classes (`directinitclasses`, else its parents)
    /// left to right, each one's before it, `cls` last (ADR-0122).
    pub fn init_order(&self, cls: u32) -> Vec<u32> {
        let mut order = Vec::new();
        let mut seen = HashSet::new();
        // (class, whether its parents have been pushed)
        let mut todo = vec![(cls, false)];
        while let Some((c, expanded)) = todo.pop() {
            if expanded {
                order.push(c);
                continue;
            }
            if seen.len() >= MAX_CLASSES || !seen.insert(c) { continue; }
            todo.push((c, true));
            if let Some(k) = self.classes.get(&c) {
                let direct = if k.direct_init.is_empty() { &k.parents } else { &k.direct_init };
                todo.extend(direct.iter().rev().map(|&p| (p, false)));
            }
        }
        order
    }

    /// `cls`'s own procedure of method `token`: one none of its parents
    /// has (it introduced or overrode the method), else 0.
    pub fn own_method(&self, cls: u32, token: u32) -> u32 {
        let Some(p) = self.class_method(cls, token) else { return 0 };
        let parents = self.classes.get(&cls).map(|k| k.parents.as_slice()).unwrap_or_default();
        if parents.iter().any(|&q| self.class_method(q, token) == Some(p)) { 0 } else { p }
    }

    /// The procedure of method `token` of class `cls`.
    pub fn class_method(&self, cls: u32, token: u32) -> Option<u32> {
        self.classes.get(&cls)?.slot(token).map(|s| s.proc)
    }

    /// The token of method `name` as class `cls` supports it.
    pub fn token_of(&self, cls: u32, name: &str) -> Option<u32> {
        let c = self.classes.get(&cls)?;
        let named = |t: &u32| t.checked_sub(1).and_then(|i| self.methods.get(i as usize)).is_some_and(|m| m.1 == name);
        // A method the class reintroduced hides the one it inherited.
        let own = |t: &u32| t.checked_sub(1).and_then(|i| self.methods.get(i as usize)).is_some_and(|m| m.0 == cls);
        let mut tokens = c.slots.iter().map(|s| s.token).filter(named);
        let first = tokens.next()?;
        Some(if own(&first) { first } else { tokens.find(own).unwrap_or(first) })
    }

    /// Whether `token` is a nonstatic method another class than `cls`
    /// introduced: `cls` may not override it.
    pub fn inherited_nonstatic(&self, cls: u32, token: u32) -> bool {
        self.nonstatic.contains(&token)
            && token.checked_sub(1).and_then(|i| self.methods.get(i as usize)).is_some_and(|m| m.0 != cls)
    }

    /// The dynamic method `name` class `cls` supports: its own, else the
    /// first a parent supports (parents left to right, depth first; each
    /// class once, at most `MAX_CLASSES`). A static method of that name
    /// comes first in every lookup, so none is looked for here.
    pub fn dynamic_method(&self, cls: u32, name: &str) -> Option<&DynamicMethod> {
        let mut seen = HashSet::new();
        let mut todo = vec![cls];
        while let Some(c) = todo.pop() {
            if seen.len() >= MAX_CLASSES || !seen.insert(c) { continue; }
            if let Some(m) = self.dynamic.get(&c).and_then(|v| v.iter().find(|m| m.name == name)) {
                return Some(m);
            }
            if let Some(k) = self.classes.get(&c) {
                todo.extend(k.parents.iter().rev());
            }
        }
        None
    }

    /// The procedure of method `name` as class `cls` resolves it: its
    /// static method, else a dynamic one.
    pub fn method_by_name(&self, cls: u32, name: &str) -> Option<u32> {
        self.token_of(cls, name).and_then(|t| self.class_method(cls, t))
            .or_else(|| self.dynamic_method(cls, name).map(|m| m.proc))
    }

    /// The tables of `classes`, which are going: derived metaclasses made
    /// of or for them, their dynamic methods and data tokens, and the
    /// tokens of the methods they introduced that no other class still
    /// has a slot for (with their apply stubs and nonstatic marks), which
    /// new methods then take (ADR-0191 rule 7: loading and unloading class
    /// files no longer uses up `MAX_TOKENS`). Returns the data tokens'
    /// blocks, to be freed.
    fn forget_classes(&mut self, classes: &[u32]) -> Vec<u32> {
        let gone = |c: &u32| classes.contains(c);
        self.derived.retain(|&(a, b), d| !gone(&a) && !gone(&b) && !gone(d));
        for c in classes { self.dynamic.remove(c); }
        let mut blocks = Vec::new();
        self.data_tokens.retain(|&t, &mut (c, _)| { let keep = !gone(&c); if !keep { blocks.push(t); } keep });
        let still_slotted: HashSet<u32> = self.classes.iter()
            .filter(|(c, _)| !gone(c))
            .flat_map(|(_, k)| k.slots.iter().map(|s| s.token))
            .collect();
        for i in 0..self.methods.len() {
            let token = i as u32 + 1;
            if gone(&self.methods[i].0) && !still_slotted.contains(&token) {
                self.methods[i] = (0, String::new());
                self.apply.remove(&token);
                self.nonstatic.remove(&token);
                if !self.free_tokens.contains(&token) { self.free_tokens.push(token); }
            }
        }
        blocks
    }

    /// A new token for method `name` introduced by `cls`.
    fn new_token(&mut self, cls: u32, name: &str) -> Option<u32> {
        if let Some(t) = self.free_tokens.pop() {
            self.methods[t as usize - 1] = (cls, name.to_string());
            return Some(t);
        }
        if self.methods.len() >= MAX_TOKENS { return None; }
        self.methods.push((cls, name.to_string()));
        Some(self.methods.len() as u32)
    }

    /// The introducer's own procedure of method `token`.
    fn default_proc(&self, token: u32) -> Option<u32> {
        let intro = self.methods.get(token.checked_sub(1)? as usize)?.0;
        self.class_method(intro, token)
    }

    /// Lay out class `cls` with `parents` (all ready) and `size` bytes of
    /// instance data of its own: methods and data parts inherited.
    fn inherit(&mut self, cls: u32, parents: &[u32], size: u32) -> Option<()> {
        // Instance data aligned to a word (ADR-0189).
        let align = data_alignment(self.word.max(SOM_WORD_32));
        let first = self.classes.get(parents.first()?)?;
        let mut slots = first.slots.clone();
        let mut parts = first.parts.clone();
        let mut end = first.instance_size;
        for p in &parents[1..] {
            let p = self.classes.get(p)?;
            for s in &p.slots {
                match slots.iter().position(|o| o.token == s.token) {
                    None => slots.push(*s),
                    Some(i) => {
                        let default = self.default_proc(s.token);
                        if Some(slots[i].proc) == default && Some(s.proc) != default { slots[i].proc = s.proc; }
                    }
                }
            }
            for &(pc, _) in &p.parts {
                if parts.iter().any(|q| q.0 == pc) { continue; }
                let at = end.checked_add(align - 1)? & !(align - 1);
                parts.push((pc, at));
                end = at.checked_add(self.classes.get(&pc)?.data_size)?;
            }
        }
        if slots.len() > MAX_METHODS { return None; }
        let at = end.checked_add(align - 1)? & !(align - 1);
        parts.push((cls, at));
        let instance_size = at.checked_add(size)?.checked_add(align - 1)? & !(align - 1);
        let c = self.classes.get_mut(&cls)?;
        (c.parents, c.slots, c.parts, c.own_methods, c.data_size, c.instance_size) =
            (parents.to_vec(), slots, parts, 0, size, instance_size);
        Some(())
    }
}

/// The `somStaticClassInfo` layout versions `somBuildClass` reads
/// (`SOM_SCILEVEL`, `somapi.h`).
const SOM_SCI_LEVEL: u32 = 4;
/// Word indices of the `somStaticClassInfo` fields used (`somapi.h`).
const SCI_LAYOUT_VERSION: u32 = 0;
const SCI_NUM_STATIC_METHODS: u32 = 1;
const SCI_NUM_STATIC_OVERRIDES: u32 = 2;
const SCI_NUM_NON_INTERNAL_DATA: u32 = 3;
const SCI_NUM_PROC_METHODS: u32 = 4;
const SCI_NUM_VARARGS_FUNCS: u32 = 5;
const SCI_INSTANCE_DATA_SIZE: u32 = 8;
const SCI_NUM_PARENTS: u32 = 10;
const SCI_CLASS_ID: u32 = 11;
const SCI_EXPLICIT_META_ID: u32 = 12;
const SCI_PARENTS: u32 = 14;
const SCI_CDS: u32 = 15;
const SCI_CCDS: u32 = 16;
const SCI_SMT: u32 = 17;
const SCI_OMT: u32 = 18;
const SCI_NIT_REFERENCE_BASE: u32 = 19;
const SCI_NIT: u32 = 20;
const SCI_PMT: u32 = 21;
const SCI_VFT: u32 = 22;
const SCI_CIF: u32 = 23;
/// Layout 3 extensions.
const SCI_NUM_METHODS: u32 = 27;
const SCI_MT: u32 = 28;
const SCI_NUM_INHERITED_METHODS: u32 = 31;
const SCI_IMT: u32 = 32;
/// `somMethods_t` actions (`type & 0xFF`).
const SCI_MT_STATIC: u32 = 0;
const SCI_MT_DYNAMIC: u32 = 1;
const SCI_MT_NONSTATIC: u32 = 2;
const SCI_MT_TOKEN_OVERRIDE: u32 = 6;

/// What `somBuildClass` takes from a `somStaticClassInfo`, its counts
/// bounded.
#[derive(Debug, Clone, Copy)]
struct SciInfo {
    num_static_methods: u32,
    num_overrides: u32,
    num_non_internal_data: u32,
    num_proc_methods: u32,
    num_varargs_funcs: u32,
    instance_data_size: u32,
    num_parents: u32,
    class_id: u32,
    explicit_meta_id: u32,
    parents: u32,
    cds: u32,
    ccds: u32,
    smt: u32,
    omt: u32,
    nit_reference_base: u32,
    nit: u32,
    pmt: u32,
    vft: u32,
    cif: u32,
    num_methods: u32,
    mt: u32,
    num_inherited_methods: u32,
    imt: u32,
}

/// The procedure of a root method: its thunk, or the not-implemented
/// procedure's.
fn root_proc(ord: u32) -> u32 {
    thunk(if ord == NOT_IMPLEMENTED { SOM_METHOD_NOT_IMPLEMENTED } else { ord })
}

/// The thunk address of SOM ordinal `ord`.
pub fn thunk(ord: u32) -> u32 {
    (MAGIC_API_BASE + (SOM_BASE + ord) as u64) as u32
}

/// Blanks `somPrefixLevel` writes for each level (Warpine's choice, ADR-0070).
pub const SOM_PREFIX_WIDTH: u32 = 2;
/// The deepest level `somPrefixLevel` indents to.
pub const SOM_MAX_PREFIX_LEVEL: u32 = 64;

/// The blanks before a line at `level` (`somPrefixLevel`, `somLPrintf`).
fn som_prefix(level: u32) -> Vec<u8> {
    let level = (level as i32).clamp(0, SOM_MAX_PREFIX_LEVEL as i32) as u32;
    vec![b' '; (level * SOM_PREFIX_WIDTH) as usize]
}

/// Words of a `somMethodTabList` entry: a method table, then the next entry.
const SOM_METHOD_TAB_LIST_WORDS: u32 = 2;

/// Words of a `<Class>CClassData`: `parentMtab`, then the class's
/// instance-data token (`somapi.h`, ADR-0072); `SOMObjectCClassData`
/// adds six `somDispatch*` procedures.
const CCLASS_DATA_WORDS: u32 = 2;
const SOMOBJECT_CCLASS_DATA_WORDS: u32 = CCLASS_DATA_WORDS + 6;
/// Words of a `somParentMtabStruct` (`somapi.h`): the class's own method
/// table, then `next` (the parents' tables), the class object, the renew
/// thunk, the instance size, the initializers, the resolved tokens, three
/// four-word control blocks and three counts. Warpine fills the first
/// five words and leaves the rest 0.
const PARENT_MTAB_STRUCT_WORDS: u32 = 22;
/// Words before the first entry of a `somMethodTab` (`somapi.h`):
/// `classObject`, `classInfo`, `className`, `instanceSize`,
/// `dataAlignment`, `mtabSize`, `protectedDataOffset`,
/// `protectedDataToken`, `embeddedObjs`.
pub const MTAB_HEADER_WORDS: u32 = 9;
/// Bytes of a SOM word in a 32-bit program, and in a WE one (ADR-0189:
/// SOM's structures carried to LP64, every field the headers declare a
/// pointer, `long` or `unsigned long` a word of the pointer's width).
pub const SOM_WORD_32: u32 = 4;
pub const SOM_WORD_64: u32 = 8;
/// The version of the root classes (`SOMObject_MajorVersion` … in the
/// Toolkit's `somobj.h`, `somcls.h`; `somcm.idl`).
const ROOT_VERSION: (u32, u32) = (1, 5);
/// The alignment of instance data Warpine lays out: a word (ADR-0189).
fn data_alignment(w: u32) -> u32 { w }
/// The SOM error codes the kernel raises (SOM Programming Guide, "SOM
/// Kernel Error Codes": 20000 + 10 × number + severity).
pub const SOMERROR_METHOD_NOT_FOUND: u32 = 20039;
/// `SOMERROR_BadVersion`: a class's version does not meet the one asked
/// for (*SOMobjects Messages, Codes and Diagnosis*).
pub const SOMERROR_BAD_VERSION: u32 = 20079;
pub const SOMERROR_TEST_OBJECT_FAILURE: u32 = 20109;
/// `SOMERROR_NotImplementedYet` (20179) with the Ignore severity: Warpine's choice,
/// so a program calling a method Warpine lacks goes on.
pub const SOMERROR_NOT_IMPLEMENTED_YET_IGNORE: u32 = 20171;
pub const SOMERROR_OUT_OF_MEMORY: u32 = 20099;
pub const SOMERROR_BAD_ARGUMENT: u32 = 20199;
/// `SOMERROR_NotRegistered`: a class that is not registered.
pub const SOMERROR_NOT_REGISTERED: u32 = 20159;
pub const SOMERROR_NO_PARENT_CLASS: u32 = 20219;
pub const SOMERROR_NO_META_CLASS: u32 = 20229;
/// `somTest`'s failure: `SOMERROR_FailedTest` with the given severity.
const SOMERROR_FAILED_TEST_BASE: u32 = 20110;

/// Words of data export `ord`: a root class's `ClassData` (class object,
/// then a token per method of its own), a `CClassData`, else one word (a
/// runtime variable, `SOMClassMgrObject`).
fn data_export_words(ord: u32) -> u32 {
    match ord {
        SOM_OBJECT_CLASS_DATA => 1 + SOMOBJECT_METHODS.len() as u32,
        SOM_CLASS_CLASS_DATA => 1 + SOMCLASS_METHODS.len() as u32,
        SOM_CLASS_MGR_CLASS_DATA => 1 + SOMCLASSMGR_METHODS.len() as u32,
        SOM_OBJECT_CCLASS_DATA => SOMOBJECT_CCLASS_DATA_WORDS,
        SOM_CLASS_CCLASS_DATA | SOM_CLASS_MGR_CCLASS_DATA => CCLASS_DATA_WORDS,
        _ => 1,
    }
}

/// Bytes of data export `ord` with words of `w` bytes.
fn data_export_size(ord: u32, w: u32) -> u32 {
    data_export_words(ord) * w
}

/// The offset of data export `ord` in the data block, with words of `w`
/// bytes (the exports in ordinal order, each after the one before).
fn data_offset(ord: u32, w: u32) -> u32 {
    (SOM_FIRST_DATA..ord).map(data_export_words).sum::<u32>() * w
}

/// Bytes of the exported data block.
fn data_size(w: u32) -> u32 {
    data_offset(SOM_LAST_DATA, w) + data_export_size(SOM_LAST_DATA, w)
}

/// The size of an integer `printf` argument: `int` (also `char`, `short`
/// and pointers), `long` (`l`), `long long` (`ll`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntArg { Int, Long, LongLong }

/// Where `c_format` takes its arguments from: a 32-bit program's stack
/// words ([`Words`]), or a WE program's System V `va_list`
/// (`som_dispatch::SysVArgs`, ADR-0189).
pub trait FormatArgs {
    /// The next integer argument of `size`, and its width in bits.
    fn int(&mut self, size: IntArg) -> (u64, u32);
    /// The next `double`.
    fn double(&mut self) -> f64;
}

/// A 32-bit program's arguments: words, a `long long` or `double` two of
/// them; missing ones 0.
pub struct Words<'a>(pub &'a mut dyn Iterator<Item = u32>);

impl FormatArgs for Words<'_> {
    fn int(&mut self, size: IntArg) -> (u64, u32) {
        let lo = u64::from(self.0.next().unwrap_or(0));
        match size {
            IntArg::LongLong => (lo | u64::from(self.0.next().unwrap_or(0)) << 32, 64),
            _ => (lo, 32),
        }
    }
    fn double(&mut self) -> f64 {
        let lo = u64::from(self.0.next().unwrap_or(0));
        f64::from_bits(lo | u64::from(self.0.next().unwrap_or(0)) << 32)
    }
}

/// Format `fmt` as C's `printf` does, taking the arguments from `args`
/// and strings through `string_at`. Conversions `d i u o x X c s p f F e
/// E g G %`, flags, width, precision and `h` / `l` / `ll` / `L` lengths;
/// output at most [`MAX_PRINT`] bytes.
pub fn c_format(fmt: &[u8], args: &mut dyn FormatArgs, string_at: &dyn Fn(u64) -> Vec<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() && out.len() < MAX_PRINT {
        let b = fmt[i];
        i += 1;
        if b != b'%' { out.push(b); continue; }
        let (mut left, mut zero, mut plus, mut space, mut alt) = (false, false, false, false, false);
        while let Some(&f) = fmt.get(i) {
            match f {
                b'-' => left = true,
                b'0' => zero = true,
                b'+' => plus = true,
                b' ' => space = true,
                b'#' => alt = true,
                _ => break,
            }
            i += 1;
        }
        let number = |i: &mut usize, args: &mut dyn FormatArgs| -> Option<i64> {
            if fmt.get(*i) == Some(&b'*') { *i += 1; return Some(args.int(IntArg::Int).0 as i32 as i64); }
            let start = *i;
            let mut v = 0i64;
            while let Some(d) = fmt.get(*i).filter(|d| d.is_ascii_digit()) {
                v = (v * 10 + (d - b'0') as i64).min(4096);
                *i += 1;
            }
            (*i > start).then_some(v)
        };
        let mut width = number(&mut i, args).unwrap_or(0);
        if width < 0 { left = true; width = -width; }
        let width = width.min(4096) as usize;
        let precision = if fmt.get(i) == Some(&b'.') {
            i += 1;
            let p = number(&mut i, args).unwrap_or(0);
            (p >= 0).then_some(p.min(4096) as usize)
        } else { None };
        let (mut half, mut long1, mut long2) = (false, false, false);
        while let Some(&l) = fmt.get(i) {
            match l {
                b'h' => half = true,
                b'l' if fmt.get(i + 1) == Some(&b'l') => { long2 = true; i += 1; }
                b'l' => long1 = true,
                b'L' => long2 = true,
                _ => break,
            }
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else { out.push(b'%'); break };
        i += 1;
        let size = if long2 { IntArg::LongLong } else if long1 { IntArg::Long } else { IntArg::Int };
        let (prefix, body): (Vec<u8>, Vec<u8>) = match conv {
            b'd' | b'i' => {
                let (w, bits) = args.int(size);
                let v = if half { w as i16 as i64 } else if bits == 64 { w as i64 } else { w as i32 as i64 };
                let sign = if v < 0 { "-" } else if plus { "+" } else if space { " " } else { "" };
                (sign.into(), digits(v.unsigned_abs().to_string(), precision))
            }
            b'u' | b'o' | b'x' | b'X' => {
                let (w, bits) = args.int(size);
                let v = if half { w as u16 as u64 } else if bits == 64 { w } else { w as u32 as u64 };
                let (s, pre) = match conv {
                    b'o' => (format!("{v:o}"), if alt { "0" } else { "" }),
                    b'x' => (format!("{v:x}"), if alt && v != 0 { "0x" } else { "" }),
                    b'X' => (format!("{v:X}"), if alt && v != 0 { "0X" } else { "" }),
                    _ => (v.to_string(), ""),
                };
                (pre.into(), digits(s, precision))
            }
            b'p' => (Vec::new(), format!("{:08X}", args.int(IntArg::Long).0).into_bytes()),
            b'c' => (Vec::new(), vec![args.int(IntArg::Int).0 as u8]),
            b's' => {
                let p = args.int(IntArg::Long).0;
                let mut s = if p == 0 { b"(null)".to_vec() } else { string_at(p) };
                if let Some(n) = precision { s.truncate(n); }
                (Vec::new(), s)
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' => {
                let v = args.double();
                let sign = if v.is_sign_negative() { "-" } else if plus { "+" } else if space { " " } else { "" };
                (sign.into(), float(v.abs(), conv, precision.unwrap_or(6), alt).into_bytes())
            }
            b'%' => { out.push(b'%'); continue; }
            b'n' => { args.int(IntArg::Long); continue; }
            other => { out.extend([b'%', other]); continue; }
        };
        let pad = width.saturating_sub(prefix.len() + body.len());
        let numeric = !matches!(conv, b's' | b'c' | b'p');
        let floating = matches!(conv, b'f' | b'F' | b'e' | b'E' | b'g' | b'G');
        if left {
            out.extend(&prefix);
            out.extend(&body);
            out.extend(std::iter::repeat_n(b' ', pad));
        } else if zero && numeric && (precision.is_none() || floating) {
            out.extend(&prefix);
            out.extend(std::iter::repeat_n(b'0', pad));
            out.extend(&body);
        } else {
            out.extend(std::iter::repeat_n(b' ', pad));
            out.extend(&prefix);
            out.extend(&body);
        }
    }
    out.truncate(MAX_PRINT);
    out
}

/// Integer digits with at least `precision` of them (`.0` of 0: none).
fn digits(s: String, precision: Option<usize>) -> Vec<u8> {
    match precision {
        Some(0) if s == "0" => Vec::new(),
        Some(p) if p > s.len() => format!("{}{s}", "0".repeat(p - s.len())).into_bytes(),
        _ => s.into_bytes(),
    }
}

/// A non-negative double as `%f`, `%e` or `%g` (upper case for `F E G`).
fn float(v: f64, conv: u8, precision: usize, alt: bool) -> String {
    if !v.is_finite() {
        let s = if v.is_nan() { "nan" } else { "inf" };
        return if conv.is_ascii_uppercase() { s.to_uppercase() } else { s.into() };
    }
    let exp = |v: f64, p: usize| -> String {
        let s = format!("{v:.p$e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.unsigned_abs())
    };
    let s = match conv.to_ascii_lowercase() {
        b'f' => format!("{v:.precision$}"),
        b'e' => exp(v, precision),
        _ => {
            let p = precision.max(1);
            let x: i64 = format!("{v:.*e}", p - 1).split_once('e').and_then(|(_, e)| e.parse().ok()).unwrap_or(0);
            let s = if x < p as i64 && x >= -4 {
                format!("{v:.*}", (p as i64 - 1 - x).max(0) as usize)
            } else {
                exp(v, p - 1)
            };
            if alt { s } else {
                let (m, e) = s.split_at(s.find('e').unwrap_or(s.len()));
                let m = if m.contains('.') { m.trim_end_matches('0').trim_end_matches('.') } else { m };
                format!("{m}{e}")
            }
        }
    };
    if conv.is_ascii_uppercase() { s.to_uppercase() } else { s }
}

/// `CallStep::hook_raised`'s bit of a call's first argument: an object,
/// a class or a block of a WE program, raised back to it (round nine W1;
/// `we_raise` leaves an address outside the high-memory pool as it is).
const RAISED_FIRST: u8 = 0b1;

impl Loader {
    /// Bytes of a SOM word in this process: a pointer's (ADR-0189), 8 in
    /// a WE program, 4 in a 32-bit one.
    pub(super) fn som_w(&self) -> u32 {
        if self.is_we() { SOM_WORD_64 } else { SOM_WORD_32 }
    }

    /// The SOM word at `at` (a pointer, a token, a count). A WE program's
    /// word past 32 bits is a pointer into the high-memory window, lowered
    /// to the pool's address (ADR-0187), or else a sign-extended integer,
    /// whose low half is kept.
    /// One into the reservation area becomes its stand-in (`we_alias.rs`,
    /// ADR-0213 stage 5d), as the call boundary makes of an argument.
    pub(super) fn som_word(&self, at: u32) -> Option<u32> {
        self.som_word_in(self.som_at(at))
    }

    /// [`Self::som_word`] where the program has it.
    pub(super) fn som_word_in(&self, p: GuestPtr) -> Option<u32> {
        if !self.is_we() { return self.read_at::<u32>(p); }
        Some(self.som_lower(self.read_at::<u64>(p)?))
    }

    /// A WE program's 8-byte word as the kernel keeps it: 32 bits as they
    /// are, a pointer into the window lowered, one into the reservation
    /// area its stand-in, any other (a sign-extended integer) its low half.
    /// A pointer into the area that no stand-in is left for is no memory,
    /// never its low half, which may be an address of the program's.
    pub(super) fn som_lower(&self, v: u64) -> u32 {
        let none = || if self.ext_offset(v).is_some() { super::guest_ptr::NO_MEMORY } else { v as u32 };
        u32::try_from(v).ok().or_else(|| self.alias_lower(v)).unwrap_or_else(none)
    }

    /// What the program's routine a chain called last returned, as the
    /// kernel keeps a pointer: a string or an object a WE program has in
    /// the reservation area is its stand-in (`CallChain::last` has its
    /// low half, which is another address or none).
    fn som_last(&self, chain: &CallChain) -> u32 {
        if self.is_we() && chain.last_wide > u64::from(u32::MAX) { self.som_lower(chain.last_wide) } else { chain.last }
    }

    /// Where the kernel's address `at` is in the program's memory: the
    /// program's own address for a stand-in, `at` itself for any other.
    /// Every access to memory a program may have named goes through it;
    /// a stand-in is no memory to `guest_read` and `guest_write`.
    pub(super) fn som_at(&self, at: u32) -> GuestPtr {
        self.alias_ptr(at)
    }

    /// `off` bytes past `at`, counted at the program's address: a stand-in
    /// stands for a few bytes only (`we_alias::ALIAS_STEP`).
    pub(super) fn som_off(&self, at: u32, off: u32) -> Option<GuestPtr> {
        self.som_at(at).checked_add(u64::from(off))
    }

    /// Write SOM word `v` at `at`: in a WE program 8 bytes, a pool address
    /// raised to the window's, a stand-in to the address it stands for.
    pub(super) fn set_som_word(&self, at: u32, v: u32) -> Option<()> {
        self.set_som_word_in(self.som_at(at), v)
    }

    fn set_som_word_in(&self, p: GuestPtr, v: u32) -> Option<()> {
        if !self.is_we() { return self.write_at::<u32>(p, v); }
        self.write_at::<u64>(p, self.we_raise(v))
    }

    /// Word `i` of the structure at `base`.
    pub(super) fn som_word_at(&self, base: u32, i: u32) -> Option<u32> {
        self.som_word_in(self.som_off(base, i.checked_mul(self.som_w())?)?)
    }

    /// Set word `i` of the structure at `base`.
    pub(super) fn set_som_word_at(&self, base: u32, i: u32, v: u32) -> Option<()> {
        self.set_som_word_in(self.som_off(base, i.checked_mul(self.som_w())?)?, v)
    }

    /// `SOMMalloc`: a zeroed block from the runtime's heap.
    pub(super) fn som_malloc(&self, size: u32) -> Option<u32> {
        let rounded = SomHeap::rounded(size)?;
        let at = {
            let mut rt = self.shared.som.lock_or_recover();
            if rt.heap.blocks.len() >= MAX_BLOCKS { return None; }
            let at = if rounded > SMALL_MAX {
                let at = self.shared.mem_mgr.lock_or_recover().alloc_kept(rounded)?;
                rt.heap.big.insert(at);
                at
            } else if let Some(at) = rt.heap.take(rounded) {
                at
            } else {
                let arena = self.shared.mem_mgr.lock_or_recover().alloc_kept(ARENA_SIZE)?;
                rt.heap.add_arena(arena);
                rt.heap.take(rounded)?
            };
            rt.heap.blocks.insert(at, rounded);
            at
        };
        if let Some(mut m) = self.guest_slice_mut(at, rounded as usize) { m.fill(0); }
        Some(at)
    }

    /// `SOMFree`: a block back to the heap (others are ignored).
    pub(super) fn som_free_mem(&self, at: u32) -> bool {
        let mut rt = self.shared.som.lock_or_recover();
        let Some(size) = rt.heap.blocks.remove(&at) else { return false };
        if rt.heap.big.remove(&at) {
            self.shared.mem_mgr.lock_or_recover().free(at);
        } else {
            rt.heap.free.entry(size).or_default().push(at);
        }
        true
    }

    /// `SOMRealloc`: a block of `size` bytes holding what `at` held.
    fn som_realloc(&self, at: u32, size: u32) -> u32 {
        if at == 0 { return self.som_malloc(size).unwrap_or(0); }
        let Some(old) = self.shared.som.lock_or_recover().heap.blocks.get(&at).copied() else { return 0 };
        if size == 0 { self.som_free_mem(at); return 0; }
        let Some(new) = self.som_malloc(size) else { return 0 };
        if let Some(bytes) = self.guest_read_bytes(at, old.min(size) as usize) {
            self.write_out_bytes(new, &bytes);
        }
        self.som_free_mem(at);
        new
    }

    /// A NUL-terminated guest copy of `s`.
    fn som_string(&self, s: &str) -> u32 {
        let Some(at) = self.som_malloc(s.len() as u32 + 1) else { return 0 };
        self.write_out_bytes(at, s.as_bytes());
        at
    }

    /// The NUL-terminated bytes at `ptr` (at most `max`); `None` where
    /// they reach Warpine's protected memory, which the kernel never
    /// copies or prints.
    pub(super) fn som_bytes(&self, ptr: u32, max: usize) -> Option<Vec<u8>> {
        if ptr == 0 { return None; }
        // In the reservation area, where nothing of Warpine's is.
        if let p @ GuestPtr::Wide(_) = self.som_at(ptr) { return self.cstr_at(p, max); }
        let mut out = Vec::new();
        for i in 0..=max as u32 {
            let at = ptr.checked_add(i)?;
            if super::guest_mem::protected(at, 1) { return None; }
            match self.guest_read::<u8>(at)? {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// The name at `ptr` (at most [`MAX_NAME`] bytes).
    fn som_name(&self, ptr: u32) -> Option<String> {
        self.som_bytes(ptr, MAX_NAME).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// The string of `somId` `id` (a pointer to the string's pointer).
    fn som_id_name(&self, id: u32) -> Option<String> {
        if id == 0 { return None; }
        self.som_name(self.som_word(id)?)
    }

    /// Write class `cls`'s method table into guest memory.
    /// IBM's layout (`somMethodTab`, ADR-0072): the header, then the
    /// entries; `classInfo`, the protected data and embedded objects are 0.
    fn som_write_mtab(&self, cls: u32) -> Option<u32> {
        let (procs, name_addr, instance_size) = {
            let rt = self.shared.som.lock_or_recover();
            let c = rt.classes.get(&cls)?;
            (c.slots.iter().map(|s| s.proc).collect::<Vec<u32>>(), c.name_addr, c.instance_size)
        };
        let w = self.som_w();
        let size = MTAB_HEADER_WORDS.checked_add(procs.len() as u32)?.checked_mul(w)?;
        let at = self.som_malloc(size)?;
        for (i, v) in [cls, 0, name_addr, instance_size, data_alignment(w), size].into_iter().enumerate() {
            self.set_som_word_at(at, i as u32, v)?;
        }
        for (i, p) in procs.iter().enumerate() {
            self.set_som_word_at(at, MTAB_HEADER_WORDS + i as u32, *p)?;
        }
        let mut rt = self.shared.som.lock_or_recover();
        if let Some(c) = rt.classes.get_mut(&cls) { (c.mtab, c.ready) = (at, true); }
        rt.mtabs.insert(at, cls);
        Some(at)
    }

    /// Start the runtime once: the root classes, their method tables and
    /// class objects, the class manager, the global environment and the
    /// exported data.
    pub(crate) fn som_init(&self) {
        {
            let mut rt = self.shared.som.lock_or_recover();
            if rt.initialized { return; }
            rt.initialized = true;
        }
        let w = self.som_w();
        let (Some(o), Some(c), Some(m), Some(mgr), Some(env), Some(data), Some(parent_list), Some(pmtabs)) = (
            self.som_malloc(w), self.som_malloc(w), self.som_malloc(w),
            self.som_malloc(w), self.som_malloc(ENVIRONMENT_WORDS * w), self.som_malloc(data_size(w)),
            self.som_malloc(SOM_METHOD_TAB_LIST_WORDS * w), self.som_malloc(3 * PARENT_MTAB_STRUCT_WORDS * w),
        ) else {
            log::warn!("SOM: no memory for the runtime");
            return;
        };
        let names: Vec<u32> = ["SOMObject", "SOMClass", "SOMClassMgr"].iter().map(|n| self.som_string(n)).collect();
        {
            let mut rt = self.shared.som.lock_or_recover();
            let mut root = Vec::new();
            for &(ord, n) in SOMOBJECT_METHODS {
                let token = rt.new_token(o, n).unwrap_or(0);
                root.push(Slot { token, proc: root_proc(ord) });
            }
            let mut with = |cls: u32, own: &[(u32, &str)]| -> Vec<Slot> {
                let mut slots = root.clone();
                for &(ord, n) in own { slots.push(Slot { token: rt.new_token(cls, n).unwrap_or(0), proc: root_proc(ord) }); }
                slots
            };
            let cls_slots = with(c, SOMCLASS_METHODS);
            let mgr_slots = with(m, SOMCLASSMGR_METHODS);
            for (obj, name, name_addr, parents, slots, own) in [
                (o, "SOMObject", names[0], vec![], root.clone(), SOMOBJECT_METHODS.len()),
                (c, "SOMClass", names[1], vec![o], cls_slots, SOMCLASS_METHODS.len()),
                (m, "SOMClassMgr", names[2], vec![o], mgr_slots, SOMCLASSMGR_METHODS.len()),
            ] {
                // SOMObject's "data" is the method-table word.
                let parts = if obj == o { vec![(o, 0)] } else { vec![(o, 0), (obj, w)] };
                rt.classes.insert(obj, SomClass {
                    name: name.to_string(), name_addr, parents, meta: c, slots, own_methods: own, parts,
                    data_size: if obj == o { w } else { 0 }, instance_size: w, mtab: 0, ready: false,
                    version: ROOT_VERSION, direct_init: Vec::new(), class_data: 0,
                });
                rt.by_name.insert(name.to_string(), obj);
            }
            (rt.som_object, rt.som_class, rt.som_class_mgr, rt.mgr, rt.env, rt.data) = (o, c, m, mgr, env, data);
            rt.word = w;
        }
        let mtabs: Vec<Option<u32>> = [o, c, m].iter().map(|&k| self.som_write_mtab(k)).collect();
        let (Some(obj_mtab), Some(cls_mtab), Some(mgr_mtab)) = (mtabs[0], mtabs[1], mtabs[2]) else { return };
        // Class objects are instances of SOMClass; the manager of SOMClassMgr.
        for k in [o, c, m] { let _ = self.set_som_word(k, cls_mtab); }
        let _ = self.set_som_word(mgr, mgr_mtab);
        self.shared.som.lock_or_recover().instances.extend([o, c, m, mgr]);
        // The exported data: ClassData and CClassData of the root
        // classes, the manager, the runtime variables.
        let tokens = |cls: u32| -> Vec<u32> {
            let rt = self.shared.som.lock_or_recover();
            (1..=rt.methods.len() as u32).filter(|&t| rt.methods[t as usize - 1].0 == cls).collect()
        };
        for (ord, cls) in [(SOM_OBJECT_CLASS_DATA, o), (SOM_CLASS_CLASS_DATA, c), (SOM_CLASS_MGR_CLASS_DATA, m)] {
            let base = data + data_offset(ord, w);
            let _ = self.set_som_word(base, cls);
            // somGetClassData's answer (round nine W5).
            if let Some(k) = self.shared.som.lock_or_recover().classes.get_mut(&cls) { k.class_data = base; }
            for (i, t) in tokens(cls).into_iter().enumerate() {
                let _ = self.set_som_word_at(base, 1 + i as u32, t);
            }
        }
        // Each root class's somParentMtabStruct: its own method table,
        // then the list of its parents' (SOMObject's for SOMClass and
        // SOMClassMgr, none for SOMObject), its class object and instance
        // size (ADR-0072).
        let _ = self.set_som_word_at(parent_list, 0, obj_mtab);
        let _ = self.set_som_word_at(parent_list, 1, 0);
        for (i, (ord, own_mtab, parents, cls)) in [(SOM_OBJECT_CCLASS_DATA, obj_mtab, 0, o),
                                                  (SOM_CLASS_CCLASS_DATA, cls_mtab, parent_list, c),
                                                  (SOM_CLASS_MGR_CCLASS_DATA, mgr_mtab, parent_list, m)]
            .into_iter().enumerate()
        {
            let pm = pmtabs.wrapping_add((i as u32).wrapping_mul(PARENT_MTAB_STRUCT_WORDS * w));
            let (token, size) = self.shared.som.lock_or_recover().classes.get(&cls).map_or((0, 0), |k| {
                (if k.parts.iter().any(|&(p, _)| p == cls) { cls } else { 0 }, k.instance_size)
            });
            for (j, v) in [own_mtab, parents, cls, 0, size].into_iter().enumerate() {
                let _ = self.set_som_word_at(pm, j as u32, v);
            }
            let base = data + data_offset(ord, w);
            let _ = self.set_som_word_at(base, 0, pm);
            let _ = self.set_som_word_at(base, 1, token);
        }
        // SOMObjectCClassData's somDispatch* procedures.
        for k in 0..6u32 {
            let base = data.wrapping_add(data_offset(SOM_OBJECT_CCLASS_DATA, w));
            let _ = self.set_som_word_at(base, CCLASS_DATA_WORDS + k, thunk(SOM_METHOD_NOT_IMPLEMENTED));
        }
        let _ = self.set_som_word(data.wrapping_add(data_offset(SOM_CLASS_MGR_OBJECT, w)), mgr);
        for (var, f) in [
            (SOM_VAR_MALLOC, SOM_MALLOC), (SOM_VAR_CALLOC, SOM_CALLOC), (SOM_VAR_REALLOC, SOM_REALLOC),
            (SOM_VAR_FREE, SOM_FREE_MEM), (SOM_VAR_OUT_CHAR, SOM_DEFAULT_OUT_CHAR),
            (SOM_VAR_LOAD_MODULE, SOM_DEFAULT_LOAD_MODULE), (SOM_VAR_DELETE_MODULE, SOM_DEFAULT_DELETE_MODULE),
            (SOM_VAR_ERROR, SOM_DEFAULT_ERROR), (SOM_VAR_CLASS_INIT_FUNC_NAME, SOM_DEFAULT_CLASS_INIT_FUNC_NAME),
        ] {
            let _ = self.set_som_word(data.wrapping_add(data_offset(var, w)), thunk(f));
        }
    }

    /// The address of SOM data export `ord` (`None`: not a data export).
    pub(crate) fn som_data_address(&self, ord: u32) -> Option<u32> {
        if !(SOM_FIRST_DATA..=SOM_LAST_DATA).contains(&ord) { return None; }
        self.som_init();
        let (data, w) = { let rt = self.shared.som.lock_or_recover(); (rt.data, rt.word) };
        (data != 0).then(|| data + data_offset(ord, w))
    }

    /// The class of object `obj` (from its method table).
    /// The class of `obj`: only for a live object (an instance the kernel
    /// made, or a class), whatever freed memory still holds (ADR-0191 rule
    /// 7, on every path that asks: dispatch, resolution by name, class
    /// tests, the root methods, the init walk).
    fn som_class_of(&self, obj: u32) -> Option<u32> {
        let mtab = self.som_word(obj)?;
        let rt = self.shared.som.lock_or_recover();
        if !rt.instances.contains(&obj) && !rt.classes.contains_key(&obj) { return None; }
        rt.mtabs.get(&mtab).copied()
    }

    /// The procedure of method `token` for object `obj`.
    fn som_resolve(&self, obj: u32, token: u32) -> u32 {
        // A freed object is no object, whatever its memory still holds
        // (ADR-0191 rule 7).
        let found = self.som_class_of(obj).and_then(|c| {
            let rt = self.shared.som.lock_or_recover();
            if rt.instances.contains(&obj) { rt.class_method(c, token) } else { None }
        });
        found.unwrap_or_else(|| {
            log::warn!("SOM: no method {token} for object {obj:#x}");
            thunk(SOM_METHOD_ERROR)
        })
    }

    /// `somDataResolve` / `somDataResolveChk`: where class `token`'s
    /// instance data lies in `obj`; `None` when it has none there.
    fn som_data_resolve(&self, obj: u32, token: u32) -> Option<u32> {
        let cls = self.som_class_of(obj);
        let off = cls.and_then(|c| {
            let rt = self.shared.som.lock_or_recover();
            if !rt.instances.contains(&obj) { return None; }
            let k = rt.classes.get(&c)?;
            // A class (its whole part), or a field inside one (ADR-0073).
            match rt.data_tokens.get(&token) {
                Some(&(part, extra)) => k.offset_of(part)?.checked_add(extra),
                None => k.offset_of(token),
            }
        });
        if off.is_none() { log::warn!("SOM: no instance data {token:#x} in object {obj:#x}"); }
        // In an object in the reservation area the place is counted at
        // the program's address: the object's stand-in may stand for
        // fewer bytes than the object has (no run left for it).
        off.and_then(|off| match self.alias_address(obj) {
            Some(va) => self.alias_lower(va.checked_add(u64::from(off))?),
            None => Some(obj.wrapping_add(off)),
        })
    }

    /// The table of `somInitInfo` entries of ready class `cls` (made once):
    /// its address and number of entries, or `None`.
    fn som_init_table(&self, cls: u32) -> Option<(u32, u32)> {
        let entries: Vec<[u32; 4]> = {
            let rt = self.shared.som.lock_or_recover();
            if let Some(&t) = rt.init_tables.get(&cls) { return Some(t); }
            let k = rt.classes.get(&cls).filter(|k| k.ready)?;
            rt.init_order(cls).into_iter().map(|c| [
                c,
                rt.own_method(c, TOKEN_SOM_DEFAULT_INIT),
                rt.own_method(c, TOKEN_SOM_DESTRUCT),
                k.offset_of(c).unwrap_or(0),
            ]).collect()
        };
        let count = entries.len() as u32;
        let table = self.som_malloc(count.checked_mul(SOM_INIT_INFO_WORDS * self.som_w())?)?;
        for (i, e) in entries.iter().enumerate() {
            for (j, w) in e.iter().enumerate() {
                let _ = self.set_som_word_at(table, i as u32 * SOM_INIT_INFO_WORDS + j as u32, *w);
            }
        }
        // Another thread may have made it meanwhile: keep the first.
        let mut rt = self.shared.som.lock_or_recover();
        if let Some(&t) = rt.init_tables.get(&cls) {
            drop(rt);
            self.som_free_mem(table);
            return Some(t);
        }
        rt.init_tables.insert(cls, (table, count));
        Some((table, count))
    }

    /// `WrpSomInitCtrlNew(cls)`: a `somInitCtrl` for initializing (or
    /// destroying) an instance of `cls`: every ancestor's flag set but
    /// `cls`'s own (it is the one running). 0 for a class not ready.
    fn som_init_ctrl_new(&self, cls: u32) -> u32 {
        let Some((table, count)) = self.som_init_table(cls) else { return 0 };
        let w = self.som_w();
        let Some(ctrl) = self.som_malloc(SOM_INIT_CTRL_WORDS * w + count) else { return 0 };
        let mask = ctrl.wrapping_add(SOM_INIT_CTRL_WORDS * w);
        for (i, v) in [mask, table, SOM_INIT_INFO_WORDS * w, count].into_iter().enumerate() {
            let _ = self.set_som_word_at(ctrl, i as u32, v);
        }
        let mut flags = vec![1u8; count as usize];
        if let Some(last) = flags.last_mut() { *last = 0; }
        self.write_out_bytes(mask, &flags);
        ctrl
    }

    /// `somSetException(ev, major, name, params)` (nothing without an
    /// `Environment`).
    pub(super) fn som_set_exception(&self, ev: u32, major: u32, name: u32, params: u32) {
        if ev == 0 { return; }
        self.som_exception_free(ev);
        for (field, v) in [(ENV_MAJOR, major), (ENV_EXCEPTION_NAME, name), (ENV_EXCEPTION_PARAMS, params)] {
            let _ = self.set_som_word_at(ev, field, v);
        }
    }

    /// Clear the exception in Environment `ev`: free its value (a block of
    /// SOMMalloc's; anything else is left alone) and reset `_major`.
    fn som_exception_free(&self, ev: u32) {
        let params = self.som_word_at(ev, ENV_EXCEPTION_PARAMS).unwrap_or(0);
        if params != 0 { self.som_free_mem(params); }
        for field in [ENV_MAJOR, ENV_EXCEPTION_NAME, ENV_EXCEPTION_PARAMS] {
            let _ = self.set_som_word_at(ev, field, 0);
        }
    }

    /// Copy object `from`'s instance data over object `to`'s: both SOM
    /// objects, `from` of `to`'s class or a descendant; what follows the
    /// method-table pointer, `to`'s instance size. Nothing otherwise.
    fn som_shallow_copy(&self, to: u32, from: u32) {
        // The classes first: som_class_of takes the runtime's lock too.
        let (Some(tc), Some(fc)) = (self.som_class_of(to), self.som_class_of(from)) else { return };
        let size = {
            let rt = self.shared.som.lock_or_recover();
            if to == from || !rt.instances.contains(&to) || !rt.instances.contains(&from) { return; }
            if !rt.descends(fc, tc) { return; }
            rt.classes.get(&tc).map_or(0, |c| c.instance_size)
        };
        let w = self.som_w();
        let Some(len) = size.checked_sub(w).filter(|&n| n > 0 && n <= MAX_INSTANCE_DATA + w) else { return };
        let (Some(from), Some(to)) = (self.som_off(from, w), self.som_off(to, w)) else { return };
        if let Some(bytes) = self.read_bytes_at(from, len as usize)
            && self.write_bytes_at(to, &bytes).is_none() {
            // A live instance, and the copy returns nothing.
            log::debug!("  somDefaultCopyInit: a page was taken from the instance meanwhile");
        }
    }

    /// `WrpSomSetDirectInitClasses`: the classes `names` (`n` somIds),
    /// each an ancestor of `cls`, become its direct-init classes; an
    /// unknown name or a non-ancestor leaves them as they were (0 for
    /// success, 1 otherwise). Its initializer table is made again.
    fn som_set_direct_init(&self, cls: u32, n: u32, names: u32) -> u32 {
        if n as usize > MAX_PARENTS { return 1; }
        let mut found = Vec::new();
        for i in 0..n {
            let Some(id) = self.som_word_at(names, i) else { return 1 };
            match self.som_class_named(id) {
                Some(c) if c != cls && self.shared.som.lock_or_recover().descends(cls, c) => found.push(c),
                _ => { log::warn!("SOM: directinitclasses: entry {i} is not an ancestor"); return 1; }
            }
        }
        let old = {
            let mut rt = self.shared.som.lock_or_recover();
            let Some(k) = rt.classes.get_mut(&cls) else { return 1 };
            k.direct_init = found;
            rt.init_tables.remove(&cls)
        };
        if let Some((table, _)) = old { self.som_free_mem(table); }
        0
    }

    /// The kernel's walk of Warpine's initializer protocol (ADR-0122,
    /// `WrpSomInitWalk` / `WrpSomDestructWalk`): for an object whose class
    /// table has an initializer (destructor) of its own besides
    /// `SOMObject`'s, handed over by one the class inherited. The calls,
    /// in order (destructors last
    /// first), with a new control block whose flags are all cleared (the
    /// root makes every call itself), and that block; `None` when only
    /// `SOMObject`'s would run (its `somInit` / `somUninit`, as before).
    fn som_root_walk(&self, obj: u32, destruct: bool) -> Option<(Vec<CallStep>, u32)> {
        let cls = self.som_class_of(obj)?;
        let (table, count) = self.som_init_table(cls)?;
        let (root, field) = if destruct { (thunk(3213), 2) } else { (thunk(3212), 1) };
        let mut procs: Vec<u32> = (0..count)
            .filter_map(|i| self.som_word_at(table, i * SOM_INIT_INFO_WORDS + field))
            .filter(|&p| p != 0)
            .collect();
        if procs.iter().all(|&p| p == root) { return None; }
        let ctrl = self.som_init_ctrl_new(cls);
        if ctrl == 0 { return None; }
        self.write_out_bytes(ctrl.wrapping_add(SOM_INIT_CTRL_WORDS * self.som_w()), &vec![0u8; count as usize]);
        if destruct { procs.reverse(); }
        let steps = procs.into_iter().map(|p| match (p == root, destruct) {
            // The object raised for a WE program (round nine W1); the
            // control block is Warpine's.
            (true, false) => CallStep::hook_raised(self.som_resolve(obj, TOKEN_SOM_INIT), vec![obj], RAISED_FIRST, false),
            (true, true) => CallStep::hook_raised(self.som_resolve(obj, TOKEN_SOM_UNINIT), vec![obj], RAISED_FIRST, false),
            (false, false) => CallStep::hook_raised(p, vec![obj, ctrl], RAISED_FIRST, false),
            (false, true) => CallStep::hook_raised(p, vec![obj, 0, ctrl], RAISED_FIRST, false),
        }).collect();
        Some((steps, ctrl))
    }

    /// The root's walk is done: free its control block, then `obj` (when
    /// not 0, a destructor's doFree), and return `result`.
    pub(crate) fn som_walk_done(&self, ctrl: u32, obj: u32, result: u32) -> u32 {
        self.som_free_mem(ctrl);
        if obj != 0 { self.som_free_done(obj); }
        result
    }

    /// Whether class `cls` meets version `major`.`minor`: the same major
    /// version and at least the minor one; 0.0 asks for none, and a class
    /// without a version accepts any (ADR-0072).
    fn som_version_ok(&self, cls: u32, (major, minor): (u32, u32)) -> bool {
        let v = self.shared.som.lock_or_recover().classes.get(&cls).map_or((0, 0), |c| c.version);
        (major == 0 && minor == 0) || v == (0, 0) || (v.0 == major && v.1 >= minor)
    }

    /// `somIdFromString`: the one `somId` of `name` (a pointer to a pointer
    /// to the string).
    fn som_id(&self, name: &str) -> u32 {
        if let Some(&id) = self.shared.som.lock_or_recover().ids.get(name) { return id; }
        if self.shared.som.lock_or_recover().ids.len() >= MAX_IDS { return 0; }
        let w = self.som_w();
        let Some(id) = self.som_malloc(w + name.len() as u32 + 1) else { return 0 };
        let _ = self.set_som_word(id, id + w);
        self.write_out_bytes(id.wrapping_add(w), name.as_bytes());
        self.shared.som.lock_or_recover().ids.insert(name.to_string(), id);
        id
    }

    /// `somIdFromString`'s result: an id of its own for the caller, which
    /// owns it and may free it with `SOMFree` (SOM Programming Reference:
    /// "Ownership of the somId returned by this function passes to the
    /// caller"). It points at the registered copy of the string, which
    /// stays when the caller's id is freed; 0 when the registry is full or
    /// memory runs out.
    fn som_caller_id(&self, name: &str) -> u32 {
        let registered = self.som_id(name);
        if registered == 0 { return 0; }
        let w = self.som_w();
        let Some(id) = self.som_malloc(w) else { return 0 };
        let _ = self.set_som_word(id, registered + w);
        id
    }

    /// A new instance of ready class `cls`, zeroed, its method-table word
    /// set (an instance of a metaclass is a new, uninitialized class).
    fn som_new_instance(&self, cls: u32) -> Option<u32> {
        let (size, mtab, is_class) = {
            let rt = self.shared.som.lock_or_recover();
            let c = rt.classes.get(&cls).filter(|c| c.ready)?;
            if rt.instances.len() >= MAX_INSTANCES { return None; }
            (c.instance_size, c.mtab, rt.descends(cls, rt.som_class))
        };
        let obj = self.som_malloc(size)?;
        self.set_som_word(obj, mtab)?;
        let mut rt = self.shared.som.lock_or_recover();
        rt.instances.insert(obj);
        if is_class && rt.classes.len() < MAX_CLASSES {
            rt.classes.insert(obj, SomClass { meta: cls, ..SomClass::default() });
        }
        Some(obj)
    }

    /// `somInitClass` / `somInitMIClass`: class object `cls`, not yet
    /// initialized, gets its name, parents (none: `SOMObject`) and `size`
    /// bytes of instance data.
    fn som_init_class(&self, cls: u32, name: u32, parents: &[u32], size: u32) -> u32 {
        let Some(name) = self.som_name(name) else { return 0 };
        if size > MAX_INSTANCE_DATA || parents.len() > MAX_PARENTS { return 0; }
        let name_addr = self.som_string(&name);
        let mut rt = self.shared.som.lock_or_recover();
        let mut parents: Vec<u32> = parents.iter().copied().filter(|&p| p != 0).collect();
        if parents.is_empty() { parents.push(rt.som_object); }
        if parents.iter().any(|p| !rt.classes.get(p).is_some_and(|p| p.ready)) { return 0; }
        if !rt.classes.get(&cls).is_some_and(|c| !c.ready && c.name.is_empty()) { return 0; }
        if rt.inherit(cls, &parents, size).is_none() { return 0; }
        if let Some(c) = rt.classes.get_mut(&cls) { (c.name, c.name_addr) = (name, name_addr); }
        0
    }

    /// The class of SOM object `obj` (`som_dispatch.rs`).
    pub(crate) fn som_object_class(&self, obj: u32) -> Option<u32> { self.som_class_of(obj) }
    /// The name a somId stands for (`som_dispatch.rs`).
    pub(crate) fn som_method_name(&self, id: u32) -> Option<String> { self.som_id_name(id) }
    /// A zeroed block of the runtime's heap / back to it (`som_dispatch.rs`).
    pub(crate) fn som_scratch(&self, size: u32) -> Option<u32> { self.som_malloc(size) }
    pub(crate) fn som_release(&self, at: u32) { self.som_free_mem(at); }

    /// `somAddStaticMethod(self, methodId, methodDescriptor, method,
    /// redispatchStub, applyStub)` → the method's token (0: failed). An
    /// `applyStub` that is a `somApplyInfo` gives a new method its apply
    /// stub (ADR-0126).
    fn som_add_method(&self, cls: u32, id: u32, method: u32, apply_info: u32) -> u32 {
        let token = self.som_add_method_only(cls, id, method);
        if token != 0 && apply_info != 0
            && self.som_word_at(apply_info, 0) == Some(super::som_dispatch::SOM_APPLY_INFO_MAGIC)
            && let Some(stub) = self.som_word_at(apply_info, 1).filter(|&s| s != 0)
        {
            let mut rt = self.shared.som.lock_or_recover();
            let introduced = rt.methods.get(token as usize - 1).is_some_and(|m| m.0 == cls);
            if introduced { rt.apply.insert(token, stub); }
        }
        token
    }

    fn som_add_method_only(&self, cls: u32, id: u32, method: u32) -> u32 {
        let Some(name) = self.som_id_name(id) else { return 0 };
        let mut rt = self.shared.som.lock_or_recover();
        if !rt.classes.get(&cls).is_some_and(|c| !c.ready && !c.name.is_empty()) { return 0; }
        if let Some(t) = rt.token_of(cls, &name).filter(|&t| !rt.inherited_nonstatic(cls, t)) {
            if let Some(s) = rt.classes.get_mut(&cls).and_then(|c| c.slots.iter_mut().find(|s| s.token == t)) {
                s.proc = method;
            }
            return t;
        }
        // A new method, or one reintroducing an inherited nonstatic one.
        if rt.classes.get(&cls).is_some_and(|c| c.slots.len() >= MAX_METHODS) { return 0; }
        let Some(token) = rt.new_token(cls, &name) else { return 0 };
        if let Some(c) = rt.classes.get_mut(&cls) {
            c.slots.push(Slot { token, proc: method });
            c.own_methods += 1;
        }
        token
    }

    /// `somAddDynamicMethod(self, methodId, methodDescriptor, method,
    /// applyStub)` (SOM Programming Reference): method `methodId` for
    /// `cls` and its subclasses, found only by name (`somDispatch`,
    /// `somFindMethod`, `somRespondsTo`, `somResolveByName`), at any time,
    /// ready or not. Adding it again replaces it. Not added (Warpine's
    /// choices, unverified): a name the class has as a static method, a
    /// NULL procedure, a class unknown or nameless, past `MAX_METHODS`.
    /// `applyStub` is the Reference's procedure (see [`DynamicMethod`]),
    /// not the `somApplyInfo` of Warpine's static methods (ADR-0126),
    /// whose protocol IBM did not publish.
    fn som_add_dynamic(&self, cls: u32, id: u32, method: u32, stub: u32) {
        let Some(name) = self.som_id_name(id) else { return };
        let mut rt = self.shared.som.lock_or_recover();
        if method == 0 || !rt.classes.get(&cls).is_some_and(|c| !c.name.is_empty()) || rt.token_of(cls, &name).is_some() {
            return;
        }
        let own = rt.dynamic.entry(cls).or_default();
        let entry = DynamicMethod { name, proc: method, stub };
        if let Some(i) = own.iter().position(|m| m.name == entry.name) {
            own[i] = entry;
        } else if own.len() < MAX_METHODS {
            own.push(entry);
        }
    }

    /// `somOverrideSMethod(self, methodId, method)`.
    fn som_override(&self, cls: u32, id: u32, method: u32) -> u32 {
        let Some(name) = self.som_id_name(id) else { return 0 };
        let mut rt = self.shared.som.lock_or_recover();
        if !rt.classes.get(&cls).is_some_and(|c| !c.ready && !c.name.is_empty()) { return 0; }
        match rt.token_of(cls, &name) {
            Some(t) if rt.inherited_nonstatic(cls, t) => log::warn!("SOM: {name} is nonstatic: not overridden"),
            Some(t) => {
                if let Some(s) = rt.classes.get_mut(&cls).and_then(|c| c.slots.iter_mut().find(|s| s.token == t)) {
                    s.proc = method;
                }
            }
            None => log::warn!("SOM: no method {name} to override"),
        }
        0
    }

    /// `somClassReady(self)`: the class's method table is written and it
    /// is registered with the class manager.
    fn som_class_ready(&self, cls: u32) -> u32 {
        let name = {
            let rt = self.shared.som.lock_or_recover();
            match rt.classes.get(&cls) {
                Some(c) if !c.ready && !c.name.is_empty() => c.name.clone(),
                _ => return 0,
            }
        };
        if self.som_write_mtab(cls).is_some() {
            let mut rt = self.shared.som.lock_or_recover();
            rt.by_name.insert(name, cls);
            if rt.ready_order.len() < MAX_CLASSES { rt.ready_order.push(cls); }
        }
        0
    }

    /// Initialize new object `obj` as somNew does: its somDefaultInit
    /// (SOMObject's goes straight to somInit); the result is `obj`.
    fn som_initialize(&self, vcpu: u32, obj: u32) -> ApiResult {
        let default_init = self.som_resolve(obj, TOKEN_SOM_DEFAULT_INIT);
        let step = if default_init == thunk(3212) {
            CallStep::hook_raised(self.som_resolve(obj, TOKEN_SOM_INIT), vec![obj], RAISED_FIRST, false)
        } else {
            CallStep::hook_raised(default_init, vec![obj, 0], RAISED_FIRST, false)
        };
        // The object, raised for a WE caller (round nine W1).
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::ReturnRaised(obj)))
    }

    /// An instance of ready class `cls` in the caller's memory at `obj`
    /// (somRenew): its method-table word, the rest zeroed when `zero`.
    fn som_renew(&self, cls: u32, obj: u32, zero: bool) -> Option<u32> {
        let (size, mtab) = {
            let rt = self.shared.som.lock_or_recover();
            let c = rt.classes.get(&cls).filter(|c| c.ready)?;
            if rt.instances.len() >= MAX_INSTANCES { return None; }
            (c.instance_size, c.mtab)
        };
        if obj == 0 { return None; }
        // An object in the reservation area: a stand-in for all of it, so
        // that an address in it (a data token's) is counted in it.
        let given = obj;
        let obj = self.alias_span(obj, size);
        // An object made here before is known by the shorter stand-in: it
        // is this one now.
        if obj != given {
            self.som_forget_object(given);
            self.som_let_go(given);
        }
        if zero { self.write_bytes_at(self.som_at(obj), &vec![0u8; size as usize])?; }
        self.set_som_word(obj, mtab)?;
        self.shared.som.lock_or_recover().instances.insert(obj);
        Some(obj)
    }

    /// The `n`th method of class `cls`'s table: its token, name and
    /// procedure.
    fn som_nth_method(&self, cls: u32, n: u32) -> Option<(u32, String, u32)> {
        let rt = self.shared.som.lock_or_recover();
        let slot = rt.classes.get(&cls)?.slots.get(n as usize)?;
        let name = rt.methods.get(slot.token.checked_sub(1)? as usize)?.1.clone();
        Some((slot.token, name, slot.proc))
    }

    /// Write a somMethodData for method `m` at `md`: id, type 0 (static),
    /// descriptor 0, token, procedure, shared data 0.
    fn som_write_method_data(&self, md: u32, m: (u32, String, u32)) -> bool {
        if md == 0 { return false; }
        let words = [self.som_id(&m.1), 0, 0, m.0, m.2, 0];
        const _: () = assert!(METHOD_DATA_WORDS == 6);
        words.iter().enumerate().all(|(i, w)| self.set_som_word_at(md, i as u32, *w).is_some())
    }

    /// `somInitMIClass(self, inherit_vars, className, parentClasses (a
    /// sequence by value: _maximum, _length, _buffer), dataSize,
    /// dataAlignment, maxStaticMethods, major, minor)`: eleven words, so
    /// the registry's handler reads `minor` from the stack itself.
    pub(crate) fn som_init_mi_class(&self, a: &[u32; 10], minor: u32) -> u32 {
        self.som_init();
        let n = a[4] as usize;
        if n == 0 || n > MAX_PARENTS { return 0; }
        let parents: Option<Vec<u32>> = (0..n as u32).map(|i| self.som_word_at(a[5], i)).collect();
        let Some(parents) = parents else { return 0 };
        let r = self.som_init_class(a[0], a[2], &parents, a[6]);
        if let Some(c) = self.shared.som.lock_or_recover().classes.get_mut(&a[0]) { c.version = (a[9], minor); }
        r
    }

    /// Whether `cls` is a registered class other than the root classes.
    fn som_registered(&self, cls: u32) -> bool {
        let rt = self.shared.som.lock_or_recover();
        if [rt.som_object, rt.som_class, rt.som_class_mgr].contains(&cls) { return false; }
        rt.classes.get(&cls).is_some_and(|c| rt.by_name.get(&c.name) == Some(&cls))
    }

    /// Forget `classes` and free them: their records, method tables,
    /// initializer tables and class objects ("frees the class object",
    /// SOM Programming Reference). Their objects resolve nothing after.
    fn som_free_classes(&self, classes: &[u32]) {
        let mut blocks = Vec::new();
        {
            let mut rt = self.shared.som.lock_or_recover();
            // Their instances are dead (ADR-0191 rule 7): a method table
            // allocated later at the same address must not bring them back.
            let gone: std::collections::HashSet<u32> = classes.iter().filter_map(|c| rt.classes.get(c).map(|k| k.mtab)).collect();
            let dead: Vec<u32> = rt.instances.iter().copied()
                .filter(|&o| !classes.contains(&o) && self.som_word(o).is_some_and(|m| gone.contains(&m))).collect();
            for o in dead { rt.instances.remove(&o); }
            for &c in classes {
                rt.modules.remove(&c);
                blocks.extend(rt.init_tables.remove(&c).map(|t| t.0));
                let Some((name, mtab)) = rt.classes.get(&c).map(|k| (k.name.clone(), k.mtab)) else { continue };
                if rt.by_name.get(&name) == Some(&c) { rt.by_name.remove(&name); }
                // A substitution of or by a class that goes, goes too.
                rt.substitutes.retain(|old, new| *old != name && *new != c);
                if rt.mtabs.remove(&mtab).is_some() { blocks.push(mtab); }
                rt.ready_order.retain(|&k| k != c);
            }
            blocks.extend(rt.forget_classes(classes));
        }
        for b in blocks { self.som_free_mem(b); }
        for &c in classes { self.som_free_done(c); }
        // Their ClassData, and the objects that died with them.
        self.som_let_go_all();
    }

    /// `somUnregisterClass`: the class is unregistered and its object
    /// freed; a class loaded from a file is unloaded with its file's other
    /// classes (somUnloadClassFile). 0, or 1 if it was not registered.
    fn som_unregister(&self, vcpu: u32, cls: u32) -> ApiResult {
        if !self.som_registered(cls) { return ApiResult::Normal(1); }
        if self.shared.som.lock_or_recover().modules.contains_key(&cls) {
            return self.som_unload_class_file(vcpu, cls);
        }
        self.som_free_classes(&[cls]);
        ApiResult::Normal(0)
    }

    /// `somUnloadClassFile`: the classes the module of class `cls` made are
    /// unregistered and freed (their code goes with the module), then
    /// `SOMDeleteModule` frees the module. A class no file of the class
    /// manager's made is freed alone (0); a root class is left (1); an
    /// unregistered one raises SOMERROR_NotRegistered (the code is
    /// Warpine's choice).
    fn som_unload_class_file(&self, vcpu: u32, cls: u32) -> ApiResult {
        let root = {
            let rt = self.shared.som.lock_or_recover();
            [rt.som_object, rt.som_class, rt.som_class_mgr].contains(&cls)
        };
        if root { return ApiResult::Normal(1); }
        if !self.som_registered(cls) { return self.som_raise(vcpu, SOMERROR_NOT_REGISTERED, 0, 0, 1); }
        let module = self.shared.som.lock_or_recover().modules.get(&cls).copied();
        let Some(hmod) = module else {
            self.som_free_classes(&[cls]);
            return ApiResult::Normal(0);
        };
        let made: Vec<u32> = self.shared.som.lock_or_recover().modules.iter()
            .filter(|&(_, &m)| m == hmod).map(|(&c, _)| c).collect();
        self.som_free_classes(&made);
        let deleter = self.som_var(SOM_VAR_DELETE_MODULE);
        if deleter == thunk(SOM_DEFAULT_DELETE_MODULE) || deleter == 0 {
            // A token wider than a handle is no module DosFreeModule knows.
            let Ok(hmod) = u32::try_from(hmod) else { return ApiResult::Normal(super::constants::ERROR_INVALID_HANDLE) };
            return self.dos_free_module(hmod);
        }
        let step = CallStep::hook_whole(deleter, vec![hmod as u32], 0, hmod, false);
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::ReturnLast))
    }

    /// `somBuildClass(inheritVars, sci, major, minor)`: build the class
    /// that the static class information `sci` (`somStaticClassInfo`,
    /// `somapi.h`; ADR-0073) describes, as code from IBM's SOM compiler
    /// asks for it. Its `ClassData` already naming a class: that class.
    /// Parents and an explicit metaclass are found by name; the method,
    /// override, data, procedure and `va_list` tables are applied, writing
    /// the tokens and entries into the guest's `ClassData`; the class is
    /// made ready and its `ClassData` / `CClassData` filled; its class
    /// init function, if any, is called last. Every count and pointer
    /// comes from the guest and is bounded before use.
    fn som_build_class(&self, vcpu: u32, _inherit_vars: u32, sci: u32, version: (u32, u32)) -> ApiResult {
        let ok = ApiResult::Normal;
        let Some(info) = self.som_read_sci(sci) else {
            return self.som_raise(vcpu, SOMERROR_BAD_ARGUMENT, 0, 0, 0);
        };
        let existing = self.som_word(info.cds).unwrap_or(0);
        if existing != 0 { return ok(existing); }
        let Some(name_ptr) = self.som_word(info.class_id).filter(|&p| p != 0) else {
            return self.som_raise(vcpu, SOMERROR_BAD_ARGUMENT, 0, 0, 0);
        };
        // Parents and metaclass, by name.
        let mut parents = Vec::new();
        for i in 0..info.num_parents {
            let id = self.som_word_at(info.parents, i).unwrap_or(0);
            match self.som_class_named(id) {
                Some(p) => parents.push(p),
                None => return self.som_raise(vcpu, SOMERROR_NO_PARENT_CLASS, 0, 0, 0),
            }
        }
        let requested = if info.explicit_meta_id == 0 { 0 } else {
            match self.som_class_named(info.explicit_meta_id) {
                Some(m) => m,
                None => return self.som_raise(vcpu, SOMERROR_NO_META_CLASS, 0, 0, 0),
            }
        };
        let meta = self.som_metaclass_for(requested, parents.first().copied().unwrap_or(0));
        if meta == 0 { return self.som_raise(vcpu, SOMERROR_NO_META_CLASS, 0, 0, 0); }
        let Some(cls) = self.som_new_instance(meta) else {
            return self.som_raise(vcpu, SOMERROR_OUT_OF_MEMORY, 0, 0, 0);
        };
        self.som_init_class(cls, name_ptr, &parents, info.instance_data_size);
        if !self.shared.som.lock_or_recover().classes.get(&cls).is_some_and(|c| !c.name.is_empty()) {
            return self.som_raise(vcpu, SOMERROR_BAD_ARGUMENT, 0, 0, 0);
        }
        self.som_apply_sci(cls, &info, &parents);
        self.som_class_ready(cls);
        let size = {
            let mut rt = self.shared.som.lock_or_recover();
            let Some(c) = rt.classes.get_mut(&cls) else { return ok(0) };
            c.version = version;
            c.instance_size
        };
        // ClassData.classObject, CClassData.parentMtab / instanceDataToken.
        let _ = self.set_som_word(info.cds, cls);
        if let Some(c) = self.shared.som.lock_or_recover().classes.get_mut(&cls) { c.class_data = info.cds; }
        if info.ccds != 0 {
            let pm = self.som_parent_mtab_struct(cls, &parents, size);
            let token = if info.instance_data_size > 0 { cls } else { 0 };
            let _ = self.set_som_word_at(info.ccds, 0, pm);
            let _ = self.set_som_word_at(info.ccds, 1, token);
        }
        // A metaclass's own somDefaultInit initializes the class object
        // (its instance data, M_WPObject's wpclsInitData; the root one,
        // which would only call somInit, is left out), then its own
        // somClassReady runs (the class is ready already; SOMClass's,
        // which an override calls, then does nothing), then the class
        // init function.
        let mut steps = Vec::new();
        let init = self.som_resolve(cls, TOKEN_SOM_DEFAULT_INIT);
        if init != thunk(3212) { steps.push(CallStep::hook_raised(init, vec![cls, 0], RAISED_FIRST, false)); }
        let ready = self.som_resolve(cls, TOKEN_SOM_CLASS_READY);
        if ready != thunk(3313) { steps.push(CallStep::hook_raised(ready, vec![cls], RAISED_FIRST, false)); }
        if info.cif != 0 { steps.push(CallStep::hook_raised(info.cif, vec![cls], RAISED_FIRST, false)); }
        if steps.is_empty() { return ok(cls); }
        self.start_chain(CallChain::new(vcpu, steps, false, ChainThen::ReturnRaised(cls)))
    }

    /// The registered class the somId `id` names.
    fn som_class_named(&self, id: u32) -> Option<u32> {
        let name = self.som_id_name(id)?;
        let rt = self.shared.som.lock_or_recover();
        rt.by_name.get(&name).copied().filter(|c| rt.classes.get(c).is_some_and(|c| c.ready))
    }

    /// The instance data size the static class information at `sci` gives;
    /// `None` past [`MAX_INSTANCE_DATA`], which `somInitClass` refuses too.
    /// A WE program's word is read whole: its low half is another size.
    fn sci_data_size(&self, sci: u32) -> Option<u32> {
        let at = self.som_off(sci, SCI_INSTANCE_DATA_SIZE * self.som_w())?;
        let size = if self.is_we() { self.read_at::<u64>(at)? } else { u64::from(self.read_at::<u32>(at)?) };
        u32::try_from(size).ok().filter(|&n| n <= MAX_INSTANCE_DATA)
    }

    /// The fields of the `somStaticClassInfo` at `sci` this runtime uses,
    /// read and bounded (`None`: unreadable, an unknown layout version, no
    /// `ClassData` or more instance data than a class may have).
    fn som_read_sci(&self, sci: u32) -> Option<SciInfo> {
        let word = |i: u32| self.som_word_at(sci, i);
        let layout = word(SCI_LAYOUT_VERSION)?;
        if !(1..=SOM_SCI_LEVEL).contains(&layout) { return None; }
        let count = |i: u32, max: usize| word(i).map(|n| n.min(max as u32));
        let v3 = layout >= 3;
        let info = SciInfo {
            num_static_methods: count(SCI_NUM_STATIC_METHODS, MAX_METHODS)?,
            num_overrides: count(SCI_NUM_STATIC_OVERRIDES, MAX_METHODS)?,
            num_non_internal_data: count(SCI_NUM_NON_INTERNAL_DATA, MAX_METHODS)?,
            num_proc_methods: count(SCI_NUM_PROC_METHODS, MAX_METHODS)?,
            num_varargs_funcs: count(SCI_NUM_VARARGS_FUNCS, MAX_METHODS)?,
            instance_data_size: self.sci_data_size(sci)?,
            num_parents: count(SCI_NUM_PARENTS, MAX_PARENTS)?,
            class_id: word(SCI_CLASS_ID)?,
            explicit_meta_id: word(SCI_EXPLICIT_META_ID)?,
            parents: word(SCI_PARENTS)?,
            cds: word(SCI_CDS).filter(|&p| p != 0)?,
            ccds: word(SCI_CCDS)?,
            smt: word(SCI_SMT)?,
            omt: word(SCI_OMT)?,
            nit_reference_base: word(SCI_NIT_REFERENCE_BASE)?,
            nit: word(SCI_NIT)?,
            pmt: word(SCI_PMT)?,
            vft: word(SCI_VFT)?,
            cif: word(SCI_CIF)?,
            num_methods: if v3 { count(SCI_NUM_METHODS, MAX_METHODS)? } else { 0 },
            mt: if v3 { word(SCI_MT)? } else { 0 },
            num_inherited_methods: if v3 { count(SCI_NUM_INHERITED_METHODS, MAX_METHODS)? } else { 0 },
            imt: if v3 { word(SCI_IMT)? } else { 0 },
        };
        Some(info)
    }

    /// Apply the tables of `info` to class `cls` (initialized, not ready):
    /// static methods (tokens written into `ClassData`), general methods,
    /// overrides, inherited implementations, non-internal data tokens,
    /// procedure and `va_list` entries.
    fn som_apply_sci(&self, cls: u32, info: &SciInfo, parents: &[u32]) {
        let word = |at: u32| self.som_word(at).unwrap_or(0);
        // Word `field` of entry `i` of a table of `words`-word entries.
        let entry = |table: u32, words: u32, i: u32, field: u32| {
            i.checked_mul(words).and_then(|o| o.checked_add(field)).and_then(|k| self.som_word_at(table, k)).unwrap_or(0)
        };
        // somStaticMethod_t: classData, methodId (somId *), descriptor,
        // method, redispatch stub, apply stub.
        for i in 0..info.num_static_methods {
            let (slot, id_ptr, method) = (entry(info.smt, 6, i, 0), entry(info.smt, 6, i, 1), entry(info.smt, 6, i, 3));
            let token = self.som_add_method(cls, word(id_ptr), method, entry(info.smt, 6, i, 5));
            if slot != 0 && token != 0 { let _ = self.set_som_word(slot, token); }
        }
        // somMethods_t (layout 3): type, classData, methodId, descriptor,
        // method, stubs. Static and nonstatic methods get a slot and a
        // token (a nonstatic one is never overridden, SOM Programming
        // Guide); a dynamic one is added as somAddDynamicMethod adds it,
        // without a token; an override by token replaces that method.
        for i in 0..info.num_methods {
            let kind = entry(info.mt, 7, i, 0) & 0xFF;
            let (slot, id_ptr, method) = (entry(info.mt, 7, i, 1), entry(info.mt, 7, i, 2), entry(info.mt, 7, i, 4));
            match kind {
                SCI_MT_STATIC | SCI_MT_NONSTATIC => {
                    let token = self.som_add_method(cls, word(id_ptr), method, entry(info.mt, 7, i, 6));
                    if slot != 0 && token != 0 { let _ = self.set_som_word(slot, token); }
                    if kind == SCI_MT_NONSTATIC && token != 0 {
                        let mut rt = self.shared.som.lock_or_recover();
                        if rt.nonstatic.len() < MAX_TOKENS { rt.nonstatic.insert(token); }
                    }
                }
                SCI_MT_DYNAMIC => self.som_add_dynamic(cls, word(id_ptr), method, entry(info.mt, 7, i, 6)),
                SCI_MT_TOKEN_OVERRIDE => self.som_override_token(cls, word(id_ptr), method),
                other => log::debug!("SOM: somBuildClass method action {other} not used"),
            }
        }
        // somOverrideMethod_t: methodId (somId *, maybe "Class::method"),
        // method.
        for i in 0..info.num_overrides {
            let (id_ptr, method) = (entry(info.omt, 2, i, 0), entry(info.omt, 2, i, 1));
            if let Some(name) = self.som_id_name(word(id_ptr)) {
                let simple = name.rsplit("::").next().unwrap_or(&name).to_string();
                self.som_override(cls, self.som_id(&simple), method);
            }
        }
        // somInheritedMethod_t: methodId, parentNum (from 1), mToken —
        // that parent's implementation of the method.
        for i in 0..info.num_inherited_methods {
            let (id_ptr, n) = (entry(info.imt, 3, i, 0), entry(info.imt, 3, i, 1));
            let Some(&parent) = n.checked_sub(1).and_then(|k| parents.get(k as usize)) else { continue };
            let Some(name) = self.som_id_name(word(id_ptr)) else { continue };
            let mut rt = self.shared.som.lock_or_recover();
            let (Some(t), Some(pt)) = (rt.token_of(cls, &name), rt.token_of(parent, &name)) else { continue };
            let Some(proc) = rt.class_method(parent, pt) else { continue };
            if let Some(s) = rt.classes.get_mut(&cls).and_then(|c| c.slots.iter_mut().find(|s| s.token == t)) {
                s.proc = proc;
            }
        }
        // somNonInternalData_t: classData (somDToken *), the field's
        // address in a model of the instance data (nitReferenceBase).
        for i in 0..info.num_non_internal_data {
            let (slot, basis) = (entry(info.nit, 2, i, 0), entry(info.nit, 2, i, 1));
            let Some(off) = basis.checked_sub(info.nit_reference_base).filter(|&o| o < info.instance_data_size.max(1)) else { continue };
            let token = self.som_data_token(cls, off);
            if slot != 0 && token != 0 { let _ = self.set_som_word(slot, token); }
        }
        // somProcMethods_t and somVarargsFuncs_t: an entry written into
        // the ClassData member they point to.
        for (table, n) in [(info.pmt, info.num_proc_methods), (info.vft, info.num_varargs_funcs)] {
            for i in 0..n {
                let (slot, value) = (entry(table, 2, i, 0), entry(table, 2, i, 1));
                if slot != 0 { let _ = self.set_som_word(slot, value); }
            }
        }
    }

    /// Override the method that `token` names in class `cls` (not ready).
    fn som_override_token(&self, cls: u32, token: u32, method: u32) {
        let mut rt = self.shared.som.lock_or_recover();
        if rt.inherited_nonstatic(cls, token) {
            log::warn!("SOM: method {token} is nonstatic: not overridden");
            return;
        }
        match rt.classes.get_mut(&cls).and_then(|c| c.slots.iter_mut().find(|s| s.token == token)) {
            Some(s) => s.proc = method,
            None => log::warn!("SOM: no method {token} to override"),
        }
    }

    /// A data token for the field at `offset` in class `cls`'s part.
    fn som_data_token(&self, cls: u32, offset: u32) -> u32 {
        if self.shared.som.lock_or_recover().data_tokens.len() >= MAX_TOKENS { return 0; }
        let Some(token) = self.som_malloc(2 * self.som_w()) else { return 0 };
        let _ = self.set_som_word_at(token, 0, cls);
        let _ = self.set_som_word_at(token, 1, offset);
        self.shared.som.lock_or_recover().data_tokens.insert(token, (cls, offset));
        token
    }

    /// A `somParentMtabStruct` for ready class `cls`: its own method
    /// table, a list of its parents' tables, its class object and
    /// instance size (the rest 0).
    fn som_parent_mtab_struct(&self, cls: u32, parents: &[u32], size: u32) -> u32 {
        let mtabs: Vec<u32> = {
            let rt = self.shared.som.lock_or_recover();
            let parents = if parents.is_empty() { vec![rt.som_object] } else { parents.to_vec() };
            std::iter::once(cls).chain(parents).map(|c| rt.classes.get(&c).map_or(0, |k| k.mtab)).collect()
        };
        let w = self.som_w();
        let Some(pm) = self.som_malloc(PARENT_MTAB_STRUCT_WORDS * w) else { return 0 };
        // The list after the class's own table, last entry first.
        let mut next = 0;
        for &m in mtabs[1..].iter().rev() {
            let Some(node) = self.som_malloc(SOM_METHOD_TAB_LIST_WORDS * w) else { return 0 };
            let _ = self.set_som_word_at(node, 0, m);
            let _ = self.set_som_word_at(node, 1, next);
            next = node;
        }
        for (j, v) in [mtabs[0], next, cls, 0, size].into_iter().enumerate() {
            let _ = self.set_som_word_at(pm, j as u32, v);
        }
        pm
    }

    /// `WrpSomMetaclassFor(requested, parent)`: the metaclass of a new
    /// class with parent `parent` (0: `SOMObject`) that asked for
    /// `requested` (0: none); 0 if `requested` is no metaclass.
    fn som_metaclass_for(&self, requested: u32, parent: u32) -> u32 {
        let (requested, parent_meta, som_class) = {
            let rt = self.shared.som.lock_or_recover();
            let parent = if parent == 0 { rt.som_object } else { parent };
            let parent_meta = rt.classes.get(&parent).map_or(rt.som_class, |p| p.meta);
            (if requested == 0 { parent_meta } else { requested }, parent_meta, rt.som_class)
        };
        let names = {
            let rt = self.shared.som.lock_or_recover();
            let ready = |c: u32| rt.classes.get(&c).is_some_and(|c| c.ready);
            if !ready(requested) || !ready(parent_meta) || !rt.descends(requested, som_class) { return 0; }
            if rt.descends(requested, parent_meta) { return requested; }
            if rt.descends(parent_meta, requested) { return parent_meta; }
            if let Some(&d) = rt.derived.get(&(requested, parent_meta)) { return d; }
            if rt.derived.len() >= MAX_CLASSES { return 0; }
            [requested, parent_meta].map(|c| rt.classes.get(&c).map(|c| c.name.clone()).unwrap_or_default())
        };
        // A derived metaclass: both as parents, no data of its own.
        let Some(d) = self.som_new_instance(som_class) else { return 0 };
        // Of bounded length: a derived metaclass's own parents can be ones.
        let mut name = format!("{}+{}", names[0], names[1]);
        name.truncate(name.floor_char_boundary(MAX_NAME));
        let name_addr = self.som_string(&name);
        {
            let mut rt = self.shared.som.lock_or_recover();
            if rt.inherit(d, &[requested, parent_meta], 0).is_none() { return 0; }
            if let Some(c) = rt.classes.get_mut(&d) { (c.name, c.name_addr) = (name, name_addr); }
            rt.derived.insert((requested, parent_meta), d);
        }
        self.som_class_ready(d);
        d
    }

    /// `somPrintf(fmt, …)`: formatted to standard output; at most 9
    /// argument words.
    fn som_printf(&self, vcpu: u32, a: &[u32; 10]) -> ApiResult {
        if a[0] == 0 { return ApiResult::Normal(0); }
        let out = self.som_format(a[0], &mut Words(&mut a[1..].iter().copied()));
        self.som_output(vcpu, out)
    }

    /// The guest format string at `fmt` formatted with the arguments of
    /// va_list `ap`: a 32-bit program's words from `ap` on, a WE program's
    /// System V `va_list` (ADR-0189).
    fn som_vformat(&self, fmt: u32, ap: u32) -> Vec<u8> {
        if self.is_we() {
            return match super::som_dispatch::SysVArgs::new(self, ap) {
                Some(mut args) => self.som_format(fmt, &mut args),
                None => Vec::new(),
            };
        }
        let mut words = (0u32..).map_while(|i| {
            ap.checked_add(i.checked_mul(4)?).and_then(|at| self.guest_read::<u32>(at))
        });
        self.som_format(fmt, &mut Words(&mut words))
    }

    /// The guest format string at `fmt` formatted with `args`; empty when
    /// it cannot be read.
    fn som_format(&self, fmt: u32, args: &mut dyn FormatArgs) -> Vec<u8> {
        let Some(fmt) = self.som_bytes(fmt, MAX_PRINT) else { return Vec::new() };
        // A string's pointer: a WE program's in the high window lowered,
        // one into the reservation area its stand-in.
        let string_at = |p: u64| self.som_bytes(self.som_lower(p), MAX_PRINT).unwrap_or_default();
        let mut out = c_format(&fmt, args, &string_at);
        out.truncate(MAX_PRINT);
        out
    }

    /// `text` for thread `vcpu`'s output routine: written at once when it
    /// is the default (no steps), else one call per character.
    fn som_text_steps(&self, vcpu: u32, text: &[u8]) -> Vec<CallStep> {
        let routine = self.som_out_routine(vcpu);
        if routine == thunk(SOM_DEFAULT_OUT_CHAR) || routine == 0 {
            let _ = self.write_handle(STDOUT_HANDLE, text);
            return Vec::new();
        }
        text.iter().take(MAX_PRINT).map(|&c| CallStep::hook(routine, vec![c as u32], false)).collect()
    }

    /// A passed test or assertion: "<what> passed: msg" above
    /// SOM_AssertLevel 0 (the text is Warpine's), else nothing.
    fn som_passed(&self, vcpu: u32, what: &str, msg: u32) -> ApiResult {
        if self.som_var(SOM_ASSERT_LEVEL) as i32 <= 0 { return ApiResult::Normal(0); }
        let msg = self.som_name(msg).unwrap_or_default();
        self.som_output(vcpu, format!("{what} passed: {msg}\n").into_bytes())
    }

    /// Write `out` through `SOMOutCharRoutine`; the count of characters.
    pub(super) fn som_output(&self, vcpu: u32, out: Vec<u8>) -> ApiResult {
        // A program's own SOMOutCharRoutine gets every character; the
        // thread's own (somSetOutChar) comes first.
        let routine = self.som_out_routine(vcpu);
        if out.is_empty() { return ApiResult::Normal(0); }
        if routine == thunk(SOM_DEFAULT_OUT_CHAR) || routine == 0 {
            return ApiResult::Normal(self.write_handle(STDOUT_HANDLE, &out).unwrap_or(0));
        }
        let steps = out.iter().map(|&c| CallStep::hook(routine, vec![c as u32], false)).collect();
        self.start_chain(CallChain::new(vcpu, steps, false, ChainThen::Return(out.len() as u32)))
    }

    /// The output routine thread `vcpu` uses: its own (somSetOutChar), else
    /// SOMOutCharRoutine's.
    fn som_out_routine(&self, vcpu: u32) -> u32 {
        let own = self.shared.som.lock_or_recover().out_char.get(&vcpu).copied();
        own.unwrap_or_else(|| self.som_var(SOM_VAR_OUT_CHAR))
    }

    /// `somParentNumResolve(parentMtab, n, token)`: the procedure of
    /// method `token` in the `n`th parent's method table (from 1) of the
    /// list `parentMtab` — a `somParentMtabStruct`, whose head is the
    /// class's own table and whose `next` entries are its parents'
    /// (ADR-0072). `somParentResolve` is `n` = 1. The table's class is
    /// answered from the runtime's records, so a guest's table contents
    /// cannot steer it.
    fn som_parent_resolve(&self, parent_mtab: u32, n: u32, token: u32) -> u32 {
        let mut node = parent_mtab;
        for _ in 0..n.min(MAX_PARENTS as u32 + 1) {
            if node == 0 { break; }
            node = self.som_word_at(node, 1).unwrap_or(0);
        }
        let mtab = if node == 0 || n == 0 || n > MAX_PARENTS as u32 { None } else { self.som_word(node) };
        let rt = self.shared.som.lock_or_recover();
        mtab.and_then(|m| rt.mtabs.get(&m).copied())
            .and_then(|cls| rt.class_method(cls, token))
            .unwrap_or_else(|| thunk(SOM_METHOD_ERROR))
    }

    /// The procedure of the method named by somId `id` that class `cls`
    /// supports: a static method, else a dynamic one.
    fn som_find_method(&self, cls: u32, id: u32) -> Option<u32> {
        let name = self.som_id_name(id)?;
        self.shared.som.lock_or_recover().method_by_name(cls, &name)
    }

    /// [`Self::som_find_method`] for static methods only.
    fn som_find_static_method(&self, cls: u32, id: u32) -> Option<u32> {
        let name = self.som_id_name(id)?;
        let rt = self.shared.som.lock_or_recover();
        rt.token_of(cls, &name).and_then(|t| rt.class_method(cls, t))
    }

    /// Raise SOM error `code` through `SOMError` (a program's own, else
    /// the default: a message, and the end of the process for a fatal
    /// code), then return `result`. `file` 0 names the SOM kernel.
    fn som_raise(&self, vcpu: u32, code: u32, file: u32, line: u32, result: u32) -> ApiResult {
        let routine = self.som_var(SOM_VAR_ERROR);
        if routine == 0 || routine == thunk(SOM_DEFAULT_ERROR) {
            return match self.som_default_error(vcpu, code, file, line) {
                ApiResult::Normal(_) => ApiResult::Normal(result),
                other => other,
            };
        }
        let file = if file == 0 { self.som_kernel_file() } else { file };
        let step = CallStep::hook_raised(routine, vec![code, file, line], 0b10, false);
        // The result may be an object: a WE caller gets its own address.
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::ReturnRaised(result)))
    }

    /// The default `SOMError(code, file, line)`: a message on standard
    /// error; a fatal code (last digit 9) ends the process.
    fn som_default_error(&self, vcpu: u32, code: u32, file: u32, line: u32) -> ApiResult {
        let file = if file == 0 { SOM_KERNEL_FILE.to_string() } else { self.som_name(file).unwrap_or_default() };
        let msg = format!("SOM error {} in file {file}, line {}\n", code as i32, line as i32);
        let _ = self.write_handle(super::constants::STDERR_HANDLE, msg.as_bytes());
        if code % 10 == SOM_FATAL {
            return self.dos_exit(vcpu, super::threads::EXIT_PROCESS, code);
        }
        ApiResult::Normal(0)
    }

    /// The guest copy of the file name kernel errors give `SOMError`.
    fn som_kernel_file(&self) -> u32 {
        let known = self.shared.som.lock_or_recover().kernel_file;
        if known != 0 { return known; }
        let at = self.som_string(SOM_KERNEL_FILE);
        self.shared.som.lock_or_recover().kernel_file = at;
        at
    }

    /// `somCheckArgs(argc, argv)`: `-somt` / `-somtc` set `SOM_TraceLevel`
    /// to 1 / 2, `-soma` / `-somac` `SOM_AssertLevel` to 1 / 2, `-somw`
    /// `SOM_WarnLevel` to 1 (the flags from `somcdev.h`; the values are
    /// Warpine's choice, ADR-0072). `argv` is not changed.
    fn som_check_args(&self, argc: u32, argv: u32) {
        for i in 0..argc.min(MAX_ARGS) {
            let Some(arg) = self.som_word_at(argv, i) else { break };
            let Some(arg) = self.som_name(arg) else { continue };
            let (var, level) = match arg.as_str() {
                "-somt" => (SOM_TRACE_LEVEL, 1),
                "-somtc" => (SOM_TRACE_LEVEL, 2),
                "-soma" => (SOM_ASSERT_LEVEL, 1),
                "-somac" => (SOM_ASSERT_LEVEL, 2),
                "-somw" => (SOM_WARN_LEVEL, 1),
                _ => continue,
            };
            if let Some(at) = self.som_data_address(var) { let _ = self.set_som_word(at, level); }
        }
    }

    /// What the default `SOMClassInitFuncName` returns: "SOMInitModule".
    fn som_init_func_name(&self) -> u32 {
        let known = self.shared.som.lock_or_recover().init_func_name;
        if known != 0 { return known; }
        let at = self.som_string(SOM_INIT_MODULE);
        self.shared.som.lock_or_recover().init_func_name = at;
        at
    }

    /// The value of runtime variable `ord` (`SOMOutCharRoutine` …).
    fn som_var(&self, ord: u32) -> u32 {
        self.som_data_address(ord).and_then(|at| self.som_word(at)).unwrap_or(0)
    }

    /// Load `file` for class `class` as the default `SOMLoadModule` does:
    /// the module, the `_DLL_InitTerm`s of it and the modules loaded with
    /// it, then its initialization function `func(major, minor,
    /// class_ptr)` or, without one, `<class>NewClass(major, minor)`.
    /// Gives the module and those calls; without either entry point the
    /// load fails (SOM Programming Reference) and the module is given back
    /// before anything of it ran. Or an OS/2 error.
    fn som_module_steps(&self, vcpu: u32, file: &str, func: Option<&str>, class: &str, class_ptr: u32,
                        (major, minor): (u32, u32)) -> Result<(u32, SomModuleCalls), (u32, Vec<super::module_table::Unloaded>)> {
        let begun = self.begin_load(vcpu, || self.load_module(file)).map_err(|e| {
            log::warn!("SOM: loading {file} for class {class} failed: {}", e.error);
            let failed = e.error.rc == super::constants::ERROR_INIT_ROUTINE_FAILED;
            (if failed { e.error.rc } else { super::constants::ERROR_MOD_NOT_FOUND }, e.gone)
        })?;
        let hmod = begun.hmod;
        let export = |name: &str| {
            let dlls = self.shared.dll_mgr.lock_or_recover();
            dlls.find_by_handle(hmod)?.export_by_name(name)
        };
        let entry = if let Some(addr) = func.and_then(export) {
            CallStep::hook_raised(addr, vec![major, minor, class_ptr], 0b100, false)
        } else if let Some(addr) = export(&format!("{class}NewClass")) {
            CallStep::hook(addr, vec![major, minor], false)
        } else {
            log::warn!("SOM: {file} has neither {} nor {class}NewClass", func.unwrap_or(SOM_INIT_MODULE));
            return Err((super::constants::ERROR_PROC_NOT_FOUND, self.abandon_load(&begun)));
        };
        Ok((hmod, SomModuleCalls { inits: begun.inits, entry }))
    }

    /// `somFindClass` / `somFindClsInFile` / `somLoadClassFile`: class
    /// `id` if it is registered (unless `load`) and meets version
    /// `major`.`minor`, else loaded from `file` (none: the class's name)
    /// through `SOMLoadModule`. The initialization function is the one
    /// `SOMClassInitFuncName` names: a program's own replacement is asked
    /// first (SOM Programming Reference, `somGetInitFunction`).
    fn som_find_class(&self, vcpu: u32, id: u32, major: u32, minor: u32, file: Option<u32>, load: bool) -> ApiResult {
        let Some(name) = self.som_id_name(id) else { return ApiResult::Normal(0) };
        // The lock is released before the version check takes it again.
        let registered = if load { None } else { self.shared.som.lock_or_recover().lookup(&name) };
        if let Some(cls) = registered {
            return ApiResult::Normal(self.som_version_checked(cls, &name, (major, minor)));
        }
        let file = file.unwrap_or(0);
        let init_name = self.som_var(SOM_VAR_CLASS_INIT_FUNC_NAME);
        if init_name != 0 && init_name != thunk(SOM_DEFAULT_CLASS_INIT_FUNC_NAME) {
            let step = CallStep::hook(init_name, Vec::new(), false);
            return self.start_chain(CallChain::new(vcpu, vec![step], false,
                                                   ChainThen::SomFindClassNamed { id, major, minor, file }));
        }
        if file == 0 && let Some(r) = self.som_ir_dllname(vcpu, id, DllNameFor::Find { major, minor }) {
            return r;
        }
        self.som_load_class(vcpu, id, &name, (major, minor), file, SOM_INIT_MODULE)
    }

    /// Class `id`'s `dllname` from the Interface Repository (SOM
    /// Programming Reference, `somLocateClassFile`; ADR-0145 addendum):
    /// the repository set with `_set_somInterfaceRepository`, else the
    /// kernel's own, made once the program has made the `Repository`
    /// class. `None` when there is none: the class's name is the file.
    fn som_ir_dllname(&self, vcpu: u32, id: u32, why: DllNameFor) -> Option<ApiResult> {
        let (set, own, class) = {
            let rt = self.shared.som.lock_or_recover();
            (rt.interface_repository, rt.own_repository, rt.by_name.get(REPOSITORY_CLASS).copied())
        };
        let repo = if set != 0 { set } else { own };
        if repo != 0 {
            return self.som_dllname_chain(vcpu, repo, id, why).map(|c| self.start_chain(*c));
        }
        let class = class?;
        let step = CallStep::hook_raised(self.som_resolve(class, TOKEN_SOM_NEW), vec![class], RAISED_FIRST, false);
        Some(self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::SomIrRepository { id, why })))
    }

    /// A chain calling `repo`'s `lookup_modifier(id, "dllname")` for class
    /// `id` (its RepositoryId `::Name`); `None` when `repo` has no such
    /// method or the strings cannot be made.
    fn som_dllname_chain(&self, vcpu: u32, repo: u32, id: u32, why: DllNameFor) -> Option<Box<CallChain>> {
        let name = self.som_id_name(id)?;
        let cls = self.som_class_of(repo)?;
        let (method, env) = {
            let rt = self.shared.som.lock_or_recover();
            (rt.method_by_name(cls, LOOKUP_MODIFIER), rt.env)
        };
        let method = method?;
        let rid = if name.starts_with("::") { name } else { format!("::{name}") };
        let text = format!("{rid}\0{DLLNAME_MODIFIER}\0");
        let block = self.som_malloc(text.len() as u32)?;
        self.write_out_bytes(block, text.as_bytes());
        let modifier = block + rid.len() as u32 + 1;
        let step = CallStep::hook_raised(method, vec![repo, env, block, modifier], 0b1111, false);
        Some(Box::new(CallChain::new(vcpu, vec![step], false, ChainThen::SomDllName { id, block, why })))
    }

    /// The kernel's own `Repository` was made (the chain's result): keep
    /// it and ask it for the `dllname`.
    pub(crate) fn som_ir_repository_made(&self, chain: &CallChain, id: u32, why: DllNameFor) -> super::pm_hook::ChainEnd {
        let repo = self.som_last(chain);
        if repo != 0 { self.shared.som.lock_or_recover().own_repository = repo; }
        match (repo != 0).then(|| self.som_dllname_chain(chain.tid, repo, id, why)).flatten() {
            Some(c) => super::pm_hook::ChainEnd::Next(c),
            None => self.som_dllname_found(chain.tid, id, 0, why),
        }
    }

    /// `lookup_modifier` returned the `dllname` (a string from SOMMalloc,
    /// or NULL): free the argument strings and go on.
    pub(crate) fn som_dllname_done(&self, chain: &CallChain, id: u32, block: u32, why: DllNameFor) -> super::pm_hook::ChainEnd {
        self.som_free_mem(block);
        self.som_dllname_found(chain.tid, id, self.som_last(chain), why)
    }

    /// `somInterfaceRepository` loaded the `Repository` class from
    /// SOMIR.DLL (the chain's result, 0 when it could not): free the
    /// strings at `block`, then make one.
    pub(crate) fn som_ir_class_loaded(&self, chain: &CallChain, block: u32) -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        self.som_free_mem(block);
        let class = self.som_last(chain);
        if class == 0 { return ChainEnd::Return(0); }
        let step = CallStep::hook_raised(self.som_resolve(class, TOKEN_SOM_NEW), vec![class], RAISED_FIRST, false);
        ChainEnd::Next(Box::new(CallChain::new(chain.tid, vec![step], false, ChainThen::ReturnLast)))
    }

    /// Go on with the `dllname` `file` (0, or an empty string: none).
    fn som_dllname_found(&self, tid: u32, id: u32, file: u32, why: DllNameFor) -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        let found = file != 0 && self.som_name(file).is_some_and(|f| !f.is_empty());
        if !found && file != 0 { self.som_free_mem(file); }
        let file = if found { file } else { 0 };
        let Some(name) = self.som_id_name(id) else { return ChainEnd::Return(file) };
        match why {
            // The caller owns the string, as the class's name otherwise.
            DllNameFor::Locate => ChainEnd::Return(if found { file } else { self.som_string(&name) }),
            DllNameFor::Find { major, minor } => {
                let r = self.som_load_class(tid, id, &name, (major, minor), file, SOM_INIT_MODULE);
                if found { self.som_free_mem(file); }
                match r {
                    ApiResult::CallChain(c) => ChainEnd::Next(c),
                    ApiResult::Normal(v) => ChainEnd::Return(v),
                    other => { log::warn!("SOM: unexpected {other:?} loading {name}"); ChainEnd::Return(0) }
                }
            }
        }
    }

    /// A class manager's own `somLocateClassFile` / `somFindClsInFile` /
    /// `somLoadClassFile` (SOM Programming Reference: somFindClass uses
    /// somLocateClassFile and somFindClsInFile, which uses
    /// somLoadClassFile): when `mgr` (a[0]) overrides the next method of
    /// the lookup and the class is not registered, the lookup goes through
    /// the methods. `None`: no override, the kernel's own path.
    fn som_find_via_methods(&self, vcpu: u32, a: &[u32; 10], in_file: bool) -> Option<ApiResult> {
        let (mgr, id, major, minor) = (a[0], a[1], a[2], a[3]);
        let registered = self.som_id_name(id).is_some_and(|n| self.shared.som.lock_or_recover().lookup(&n).is_some());
        if registered { return None; }
        if in_file {
            let load = self.som_resolve(mgr, TOKEN_SOM_LOAD_CLASS_FILE);
            if load == thunk(3405) { return None; }
            let step = CallStep::hook_raised(load, vec![mgr, id, major, minor, a[4]], 0b10011, false);
            return Some(self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::ReturnLast)));
        }
        let locate = self.som_resolve(mgr, TOKEN_SOM_LOCATE_CLASS_FILE);
        let find_in = self.som_resolve(mgr, TOKEN_SOM_FIND_CLS_IN_FILE);
        let load = self.som_resolve(mgr, TOKEN_SOM_LOAD_CLASS_FILE);
        if locate == thunk(3404) && find_in == thunk(3403) && load == thunk(3405) { return None; }
        let step = CallStep::hook_raised(locate, vec![mgr, id, major, minor], 0b11, false);
        Some(self.start_chain(CallChain::new(vcpu, vec![step], false,
                                             ChainThen::SomFindInFile { mgr, id, major, minor })))
    }

    /// The class manager's somLocateClassFile returned the file (its
    /// result): its somFindClsInFile looks there.
    pub(crate) fn som_find_in_file(&self, chain: &CallChain, mgr: u32, id: u32, major: u32, minor: u32)
        -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        let find_in = self.som_resolve(mgr, TOKEN_SOM_FIND_CLS_IN_FILE);
        let step = CallStep::hook_raised(find_in, vec![mgr, id, major, minor, self.som_last(chain)], 0b10011, false);
        ChainEnd::Next(Box::new(CallChain::new(chain.tid, vec![step], false, ChainThen::ReturnLast)))
    }

    /// The program's `SOMClassInitFuncName` returned the name of the
    /// initialization function (its result, a string): go on loading.
    pub(crate) fn som_find_class_named(&self, chain: &CallChain, id: u32, major: u32, minor: u32, file: u32)
        -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        let Some(name) = self.som_id_name(id) else { return ChainEnd::Return(0) };
        let func = self.som_name(self.som_last(chain)).filter(|f| !f.is_empty()).unwrap_or_else(|| SOM_INIT_MODULE.to_string());
        match self.som_load_class(chain.tid, id, &name, (major, minor), file, &func) {
            ApiResult::CallChain(c) => ChainEnd::Next(c),
            ApiResult::Normal(v) => ChainEnd::Return(v),
            other => { log::warn!("SOM: unexpected {other:?} loading {name}"); ChainEnd::Return(0) }
        }
    }

    /// `cls`, found as class `name`, if it meets the version asked for;
    /// else NULL (SOM Programming Reference, `somFindClass`).
    fn som_version_checked(&self, cls: u32, name: &str, version: (u32, u32)) -> u32 {
        if self.som_version_ok(cls, version) { return cls; }
        log::warn!("SOM: class {name} does not meet version {}.{}", version.0, version.1);
        0
    }

    /// Load the file of class `id` (`name`; `file`: a guest string, 0 for
    /// the class's name) through `SOMLoadModule`, the initialization
    /// function being `func`.
    fn som_load_class(&self, vcpu: u32, id: u32, name: &str, (major, minor): (u32, u32), file: u32,
                      func: &str) -> ApiResult {
        let file = if file == 0 { name.to_string() } else {
            match self.som_name(file) { Some(f) => f, None => return ApiResult::Normal(0) }
        };
        // A block for the module handle SOMLoadModule fills (a somToken, a
        // word at the program's width) and the strings it takes.
        let strings = [name, file.as_str(), func];
        let size = self.som_w() + strings.iter().map(|s| s.len() as u32 + 1).sum::<u32>();
        let Some(block) = self.som_malloc(size) else { return ApiResult::Normal(0) };
        let mut at = block + self.som_w();
        let mut ptrs = Vec::new();
        for s in strings {
            self.write_out_bytes(at, s.as_bytes());
            self.write_out::<u8>(at.wrapping_add(s.len() as u32), 0);
            ptrs.push(at);
            at += s.len() as u32 + 1;
        }
        let loader = self.som_var(SOM_VAR_LOAD_MODULE);
        let first = self.shared.som.lock_or_recover().ready_order.len() as u32;
        if loader == thunk(SOM_DEFAULT_LOAD_MODULE) {
            match self.som_module_steps(vcpu, &file, Some(func), name, ptrs[0], (major, minor)) {
                Ok((hmod, calls)) => {
                    // The whole word: the block is not zeroed.
                    if self.is_we() { self.write_out::<u64>(block, u64::from(hmod)); } else { self.write_out::<u32>(block, hmod); }
                    self.init_chain(vcpu, &calls.inits, vec![calls.entry],
                                    ChainThen::SomClassLoaded { id, block, how: SomLoad::Default { hmod }, first, major, minor })
                }
                Err((_, gone)) => { self.som_free_mem(block); self.end_refused(vcpu, gone, 0) }
            }
        } else {
            // The program's own SOMLoadModule; 0 is success, the module
            // handle in the block's first word.
            let step = CallStep::hook_raised(loader, vec![ptrs[0], ptrs[1], ptrs[2], major, minor, block], 0b100111, false);
            self.start_chain(CallChain::new(vcpu, vec![step], false,
                ChainThen::SomClassLoaded { id, block, how: SomLoad::Program, first, major, minor }))
        }
    }

    /// The calls loading a class's file returned: the class, if the
    /// loading succeeded (`how`) and made it.
    /// The classes that became ready since `first` came from the module
    /// whose handle is in the block's first word.
    pub(crate) fn som_class_loaded(&self, id: u32, block: u32, how: SomLoad, first: u32, version: (u32, u32),
                                   chain: &CallChain) -> super::pm_hook::ChainEnd {
        use super::pm_hook::ChainEnd;
        let hmod = if self.is_we() { self.guest_read::<u64>(block) } else { self.guest_read::<u32>(block).map(u64::from) }
            .unwrap_or(0);
        self.som_free_mem(block);
        let loaded = match how {
            SomLoad::Program => chain.last == 0,
            SomLoad::Default { hmod } => {
                if !self.finish_inits(hmod, chain.inits, chain.inits_ready()) { return self.give_back_end(chain.tid, hmod, 0); }
                true
            }
        };
        let name = self.som_id_name(id);
        if loaded && hmod != 0 {
            let mut rt = self.shared.som.lock_or_recover();
            let made: Vec<u32> = rt.ready_order.iter().skip(first as usize).copied().collect();
            for c in made { rt.modules.insert(c, hmod); }
            if let Some(cause) = name.as_ref().and_then(|n| rt.by_name.get(n).copied()) {
                rt.module_cause.insert(hmod, cause);
            }
        }
        let Some(name) = name else { return ChainEnd::Return(0) };
        let cls = self.shared.som.lock_or_recover().lookup(&name);
        ChainEnd::Return(match (loaded, cls) {
            (true, Some(cls)) => self.som_version_checked(cls, &name, version),
            (true, None) => { log::warn!("SOM: the class file of {name} did not make the class"); 0 }
            (false, _) => { log::warn!("SOM: loading the class file of {name} failed"); 0 }
        })
    }

    /// The default `SOMLoadModule` made its calls: the module handle goes
    /// to `phandle` and 0 is returned when every `_DLL_InitTerm` succeeded;
    /// else the module is given back.
    pub(crate) fn som_module_loaded(&self, hmod: u32, phandle: u32, chain: &CallChain) -> super::pm_hook::ChainEnd {
        if !self.finish_inits(hmod, chain.inits, chain.inits_ready()) {
            return self.give_back_end(chain.tid, hmod, super::constants::ERROR_INIT_ROUTINE_FAILED);
        }
        if phandle != 0 { let _ = self.set_som_word(phandle, hmod); }
        super::pm_hook::ChainEnd::Return(0)
    }

    /// The text `somPrintSelf` and `somDumpSelf` give an object.
    fn som_describe(&self, obj: u32) -> String {
        let cls = self.som_class_of(obj).unwrap_or(0);
        let name = self.shared.som.lock_or_recover().classes.get(&cls).map(|c| c.name.clone()).unwrap_or_default();
        format!("{{An instance of class {name} at address {obj:08X}}}")
    }

    /// A SOM function or root-class method by module ordinal `ord`, with
    /// its arguments `a` (the receiver first for methods).
    /// `somConstructClass(classInitRoutine, parentClass, metaClass, cds)`
    /// (IBM's OS/2 2.0 Toolkit `SOM.H`: "used to make class object creation
    /// an atomic operation, this is called by the generated <class
    /// name>NewClass routine"; `somTD_classInitRoutine` takes the parent
    /// class and the metaclass; `somClassDataStructure` begins with
    /// `classObject`). A class whose `cds->classObject` is set is built:
    /// nothing happens. Otherwise the routine is called with `parentClass`
    /// and `metaClass` on the calling thread; another thread asking for the
    /// same class meanwhile waits until it is done (at most
    /// `CONSTRUCT_WAIT`), then finds it built. The building thread asking
    /// again (from inside the routine) returns at once.
    fn som_construct_class(&self, vcpu: u32, [init, parent, meta, cds]: [u32; 4]) -> ApiResult {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        if init == 0 || cds == 0 { return ApiResult::Normal(0); }
        let built = |l: &Self| l.som_word(cds).unwrap_or(0) != 0;
        let deadline = std::time::Instant::now() + CONSTRUCT_WAIT;
        let mut som = self.shared.som.lock_or_recover();
        loop {
            if built(self) { return ApiResult::Normal(0); }
            match som.constructing.get(&cds) {
                None => break,
                Some(&t) if t == vcpu => return ApiResult::Normal(0),
                Some(_) => {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() { break; }
                    som = self.shared.som_constructed.wait_timeout(som, left)
                        .unwrap_or_else(|e| e.into_inner()).0;
                }
            }
        }
        som.constructing.insert(cds, vcpu);
        drop(som);
        // Both class objects the program's own (a WE program's lowered
        // when above 4 GB): given back raised (round eight W6).
        let step = CallStep::hook_raised(init, vec![parent, meta], 0b11, false);
        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::SomConstructed { cds }))
    }

    /// The class init routine `somConstructClass` called for `cds` returned:
    /// the class is no longer being built, and the threads waiting for it go
    /// on.
    pub(crate) fn som_constructed(&self, cds: u32) -> u32 {
        // The class the routine made answers somGetClassData with `cds`
        // unless its build already recorded one (round nine W5 review).
        let cls = self.som_word(cds).unwrap_or(0);
        let mut som = self.shared.som.lock_or_recover();
        som.constructing.remove(&cds);
        if let Some(c) = som.classes.get_mut(&cls).filter(|c| c.class_data == 0) { c.class_data = cds; }
        drop(som);
        self.shared.som_constructed.notify_all();
        0
    }

    pub(crate) fn som_call(&self, vcpu: u32, ord: u32, a: &[u32; 10]) -> ApiResult {
        self.som_init();
        let ok = ApiResult::Normal;
        let class_of = |obj: u32| self.som_class_of(obj).unwrap_or(0);
        let info = |cls: u32, f: &dyn Fn(&SomClass) -> u32| {
            self.shared.som.lock_or_recover().classes.get(&cls).map_or(0, f)
        };
        match ord {
            SOM_ENVIRONMENT_NEW => ok(self.shared.som.lock_or_recover().mgr),
            SOM_RESOLVE => ok(self.som_resolve(a[0], a[1])),
            SOM_RESOLVE_BY_NAME => {
                let name = self.som_name(a[1]).unwrap_or_default();
                let cls = class_of(a[0]);
                ok(self.shared.som.lock_or_recover().method_by_name(cls, &name).unwrap_or(0))
            }
            SOM_CLASS_RESOLVE => ok(self.shared.som.lock_or_recover().class_method(a[0], a[1]).unwrap_or_else(|| thunk(SOM_METHOD_ERROR))),
            // somDataResolve: an object without the token's data is a
            // runtime error (SOM Programming Reference); which error is
            // Warpine's choice. somDataResolveChk returns NULL instead.
            SOM_DATA_RESOLVE => match self.som_data_resolve(a[0], a[1]) {
                Some(at) => ok(at),
                None => self.som_raise(vcpu, SOMERROR_BAD_ARGUMENT, 0, 0, 0),
            },
            SOM_DATA_RESOLVE_CHK => ok(self.som_data_resolve(a[0], a[1]).unwrap_or(0)),
            SOM_GET_GLOBAL_ENVIRONMENT => ok(self.shared.som.lock_or_recover().env),
            SOM_ID_FROM_STRING => ok(self.som_name(a[0]).map_or(0, |n| self.som_caller_id(&n))),
            SOM_STRING_FROM_ID => ok(if a[0] == 0 { 0 } else { self.som_word(a[0]).unwrap_or(0) }),
            SOM_COMPARE_IDS => ok((self.som_id_name(a[0]).is_some() && self.som_id_name(a[0]) == self.som_id_name(a[1])) as u32),
            SOM_IS_OBJ => ok(self.shared.som.lock_or_recover().instances.contains(&a[0]) as u32),
            SOM_PRINTF => self.som_printf(vcpu, a),
            // SOMMalloc / SOMCalloc / SOMRealloc: SOMError on failure
            // (SOM Programming Reference); the code is Warpine's choice.
            SOM_MALLOC => match self.som_malloc(a[0]) {
                Some(at) => ok(at),
                None => self.som_raise(vcpu, SOMERROR_OUT_OF_MEMORY, 0, 0, 0),
            },
            SOM_CALLOC => match a[0].checked_mul(a[1]).and_then(|n| self.som_malloc(n)) {
                Some(at) => ok(at),
                None => self.som_raise(vcpu, SOMERROR_OUT_OF_MEMORY, 0, 0, 0),
            },
            SOM_REALLOC => {
                // Out of memory raises; a pointer that is no block of the
                // runtime's gives 0, as before.
                let block = a[0] == 0 || self.shared.som.lock_or_recover().heap.blocks.contains_key(&a[0]);
                match self.som_realloc(a[0], a[1]) {
                    0 if block && a[1] != 0 => self.som_raise(vcpu, SOMERROR_OUT_OF_MEMORY, 0, 0, 0),
                    at => ok(at),
                }
            }
            SOM_FREE_MEM => { self.som_free_mem(a[0]); ok(0) }
            SOM_METACLASS_FOR => ok(self.som_metaclass_for(a[0], a[1])),
            SOM_DEFAULT_LOAD_MODULE => {
                // SOMLoadModule(className, fileName, functionName, major,
                // minor, modHandle *): 0 when loaded.
                let (Some(class), Some(file)) = (self.som_name(a[0]), self.som_name(a[1])) else {
                    return ok(super::constants::ERROR_INVALID_PARAMETER);
                };
                let func = if a[2] == 0 { None } else { self.som_name(a[2]) };
                match self.som_module_steps(vcpu, &file, func.as_deref(), &class, a[0], (a[3], a[4])) {
                    Ok((hmod, calls)) => self.init_chain(vcpu, &calls.inits, vec![calls.entry],
                                                         ChainThen::SomModuleLoaded { hmod, phandle: a[5] }),
                    Err((e, gone)) => self.end_refused(vcpu, gone, e),
                }
            }
            SOM_DEFAULT_DELETE_MODULE => self.dos_free_module(a[0]),
            // SOMError(code, fileName, lineNum).
            SOM_DEFAULT_ERROR => self.som_default_error(vcpu, a[0], a[1], a[2]),
            // The default SOMOutCharRoutine: 1 when the character was
            // written, 0 when the write failed.
            SOM_DEFAULT_OUT_CHAR => ok(self.write_handle(STDOUT_HANDLE, &[a[0] as u8]).map_or(0, |n| (n == 1) as u32)),
            // somSetOutChar(routine): for the calling thread only ("affects
            // only the application (or thread) in which it occurs"); 0 puts
            // the default back. SOMOutCharRoutine stays process-wide.
            SOM_SET_OUT_CHAR => {
                let mut rt = self.shared.som.lock_or_recover();
                if a[0] == 0 {
                    rt.out_char.insert(vcpu, thunk(SOM_DEFAULT_OUT_CHAR));
                } else if rt.out_char.len() < MAX_THREAD_ROUTINES || rt.out_char.contains_key(&vcpu) {
                    rt.out_char.insert(vcpu, a[0]);
                }
                ok(0)
            }
            SOM_METHOD_ERROR => ok(0),
            // ── IBM's SOM 1.0 functions (ADR-0070) ──
            SOM_OBJECT_NEW_CLASS | SOM_CLASS_NEW_CLASS | SOM_CLASS_MGR_NEW_CLASS => {
                // `<Class>NewClass(major, minor)`: the root classes are
                // made with the runtime; every version is accepted.
                let rt = self.shared.som.lock_or_recover();
                ok(match ord {
                    SOM_OBJECT_NEW_CLASS => rt.som_object,
                    SOM_CLASS_NEW_CLASS => rt.som_class,
                    _ => rt.som_class_mgr,
                })
            }
            SOM_PARENT_RESOLVE => ok(self.som_parent_resolve(a[0], 1, a[1])),
            SOM_PARENT_NUM_RESOLVE => ok(self.som_parent_resolve(a[0], a[1], a[2])),
            SOM_BUILD_CLASS => self.som_build_class(vcpu, a[0], a[1], (a[2], a[3])),
            SOM_METHOD_NOT_IMPLEMENTED => self.som_raise(vcpu, SOMERROR_NOT_IMPLEMENTED_YET_IGNORE, 0, 0, 0),
            SOM_TEST_CLS => {
                // somTestCls(obj, class, file, line): the object, when it is
                // one and an instance of the class (or a descendant's);
                // else SOMERROR_TestObjectFailure (ADR-0072).
                let fine = self.som_class_of(a[0]).is_some_and(|c| self.shared.som.lock_or_recover().descends(c, a[1]));
                if fine { ok(a[0]) } else { self.som_raise(vcpu, SOMERROR_TEST_OBJECT_FAILURE, a[2], a[3], a[0]) }
            }
            SOM_TEST => {
                // somTest(condition, severity, file, line, msg) — SOM_Test
                // (fatal) and SOM_TestC (a warning): a passed test is noted
                // above SOM_AssertLevel 0; a failed one is fatal, or a
                // warning shown only above SOM_WarnLevel 0.
                if a[0] != 0 { return self.som_passed(vcpu, "Test", a[4]); }
                let severity = a[1] % 10;
                if severity != SOM_FATAL && self.som_var(SOM_WARN_LEVEL) as i32 <= 0 { return ok(0); }
                self.som_raise(vcpu, SOMERROR_FAILED_TEST_BASE + severity, a[2], a[3], 0)
            }
            SOM_ASSERT => {
                // somAssert(condition, code, file, line, msg): a kept
                // assertion is noted above SOM_AssertLevel 0; a failed one
                // with a fatal code raises it, with any other only above
                // SOM_WarnLevel 0 (SOM Programming Reference, SOM_Assert).
                if a[0] != 0 { return self.som_passed(vcpu, "Assertion", a[4]); }
                if a[1] % 10 != SOM_FATAL && self.som_var(SOM_WARN_LEVEL) as i32 <= 0 { return ok(0); }
                self.som_raise(vcpu, a[1], a[2], a[3], 0)
            }
            SOM_CHECK_ARGS => { self.som_check_args(a[0], a[1]); ok(0) }
            SOM_CHECK_ID => {
                // Registers the id and gives it back.
                if let Some(name) = self.som_id_name(a[0]) { self.som_id(&name); }
                ok(a[0])
            }
            SOM_REGISTER_ID => {
                // TRUE when the id was not registered before.
                let Some(name) = self.som_id_name(a[0]) else { return ok(0) };
                let known = self.shared.som.lock_or_recover().ids.contains_key(&name);
                ok((!known && self.som_id(&name) != 0) as u32)
            }
            SOM_UNIQUE_KEY => ok(self.som_id_name(a[0]).map_or(0, |n| self.som_id(&n))),
            SOM_TOTAL_REG_IDS => ok(self.shared.som.lock_or_recover().ids.len() as u32),
            // Hints and intervals with no effect here.
            SOM_SET_EXPECTED_IDS | SOM_BEGIN_PERSISTENT_IDS | SOM_END_PERSISTENT_IDS => ok(0),
            SOM_PREFIX_LEVEL => self.som_output(vcpu, som_prefix(a[0])),
            SOM_L_PRINTF => {
                let mut out = som_prefix(a[0]);
                out.extend(self.som_format(a[1], &mut Words(&mut a[2..].iter().copied())));
                self.som_output(vcpu, out)
            }
            SOM_VPRINTF => {
                let out = self.som_vformat(a[0], a[1]);
                self.som_output(vcpu, out)
            }
            // WrpSomVLPrintf(level, fmt, ap): somLPrintf with a va_list
            // (the WE SDK's somLPrintf, ADR-0189).
            SOM_VL_PRINTF => {
                let mut out = som_prefix(a[0]);
                out.extend(self.som_vformat(a[1], a[2]));
                self.som_output(vcpu, out)
            }
            SOM_DEFAULT_CLASS_INIT_FUNC_NAME => ok(self.som_init_func_name()),
            SOM_DATA_EXPORT => ok(self.som_data_address(a[0]).unwrap_or(0)),
            SOM_INIT_CTRL_NEW => ok(self.som_init_ctrl_new(a[0])),
            SOM_INIT_CTRL_FREE => { self.som_free_mem(a[0]); ok(0) }
            SOM_SET_DIRECT_INIT_CLASSES => ok(self.som_set_direct_init(a[0], a[1], a[2])),
            // somSetException(ev, major, exceptionName, params): any
            // exception already there is freed first; the name is kept as
            // given, the params (from SOMMalloc, or 0) are the
            // Environment's until somExceptionFree.
            SOM_SET_EXCEPTION => { self.som_set_exception(a[0], a[1], a[2], a[3]); ok(0) }
            SOM_EXCEPTION_ID | SOM_EXCEPTION_VALUE => {
                let major = if a[0] == 0 { 0 } else { self.som_word_at(a[0], ENV_MAJOR).unwrap_or(0) };
                if major == 0 { return ok(0); }
                let field = if ord == SOM_EXCEPTION_ID { ENV_EXCEPTION_NAME } else { ENV_EXCEPTION_PARAMS };
                ok(self.som_word_at(a[0], field).unwrap_or(0))
            }
            SOM_EXCEPTION_FREE => { if a[0] != 0 { self.som_exception_free(a[0]); } ok(0) }
            SOM_MAIN_PROGRAM => ok(self.shared.som.lock_or_recover().mgr),
            SOM_ENVIRONMENT_END => ok(0),
            SOM_APPLY => self.som_apply(vcpu, a),
            SOM_VA_BUF_CREATE => ok(self.som_va_buf_create(a[0], a[1])),
            SOM_VA_BUF_ADD => ok(self.som_va_buf_add(a[0], a[1], a[2])),
            SOM_VA_BUF_GET_VALIST => ok(self.som_va_buf_get_valist(a[0], a[1])),
            SOM_VA_BUF_DESTROY => ok(self.som_va_buf_destroy(a[0])),
            SOM_VALIST_GET_TARGET => ok(self.som_valist_target(a[0], None)),
            SOM_VALIST_SET_TARGET => ok(self.som_valist_target(a[0], Some(a[1]))),
            // somDispatch(retValue, methodId, ap) / somClassDispatch(clsObj,
            // retValue, methodId, ap) / somDispatchV / L / A(methodId,
            // descriptor, ap) (ADR-0126).
            3224 => self.som_dispatch(vcpu, a[0], 0, a[1], a[2], a[3]),
            3225 => self.som_dispatch(vcpu, a[0], a[1], a[2], a[3], a[4]),
            3226 => self.som_dispatch_x(vcpu, a, false),
            3227 | 3228 => self.som_dispatch_x(vcpu, a, true),
            SOM_INIT_WALK => match self.som_root_walk(a[0], false) {
                Some((steps, ctrl)) => self.start_chain(CallChain::new(vcpu, steps, false,
                                                                       ChainThen::SomWalkDone { ctrl, obj: 0, result: 0 })),
                None => self.som_call(vcpu, 3212, &[a[0], 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            },
            SOM_DESTRUCT_WALK => {
                if !self.shared.som.lock_or_recover().instances.contains(&a[0]) { return ok(0); }
                match self.som_root_walk(a[0], true) {
                    Some((steps, ctrl)) => {
                        let obj = if a[1] & 0xFF != 0 { a[0] } else { 0 };
                        self.start_chain(CallChain::new(vcpu, steps, false, ChainThen::SomWalkDone { ctrl, obj, result: 0 }))
                    }
                    None => self.som_call(vcpu, 3213, &[a[0], a[1], 0, 0, 0, 0, 0, 0, 0, 0]),
                }
            }
            SOM_CONSTRUCT_CLASS => self.som_construct_class(vcpu, [a[0], a[1], a[2], a[3]]),
            // Entries no source describes (metrics): accepted, no effect.
            SOM_SAVE_METRICS | SOM_WRITE_METRICS => {
                log::debug!("SOM: undocumented entry {ord} accepted, no effect");
                ok(0)
            }
            // ── SOMObject ──
            3200 | 3201 | 3211 => ok(0), // somInit / somUninit / somDumpSelfInt: nothing at the root
            3202 => {
                // somFree: the object's somDestruct with doFree set and a
                // null control ("somFree calls somDestruct", SOM
                // Programming Reference); the root's runs somUninit, then
                // frees the memory, as an override's chain to it does.
                {
                    let rt = self.shared.som.lock_or_recover();
                    if !rt.instances.contains(&a[0]) || rt.freeing.contains(&a[0]) { return ok(0); }
                }
                let destruct = self.som_resolve(a[0], TOKEN_SOM_DESTRUCT);
                if destruct != thunk(3213) {
                    return self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(destruct, vec![a[0], 1, 0], RAISED_FIRST, false)],
                                                           false, ChainThen::Return(0)));
                }
                // Marked under the lock: a second somFree of it on another
                // thread is refused, not a second free of its memory.
                if !self.shared.som.lock_or_recover().freeing.insert(a[0]) { return ok(0); }
                let uninit = self.som_resolve(a[0], TOKEN_SOM_UNINIT);
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(uninit, vec![a[0]], RAISED_FIRST, false)], false,
                                                ChainThen::SomFree { obj: a[0] }))
            }
            3203 => ok(class_of(a[0])),
            // somGetClassName "simply invokes somGetName on the class of
            // the receiver" (SOM Programming Reference): a metaclass's
            // override answers.
            3204 => {
                let cls = class_of(a[0]);
                let get_name = self.som_resolve(cls, TOKEN_SOM_GET_NAME);
                if get_name == thunk(3302) || cls == 0 { return ok(info(cls, &|c| c.name_addr)); }
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(get_name, vec![cls], RAISED_FIRST, false)], false, ChainThen::ReturnLast))
            }
            3205 => ok(info(class_of(a[0]), &|c| c.instance_size)),
            3206 => {
                // The class first: class_of takes the runtime's lock too.
                let cls = class_of(a[0]);
                ok(self.shared.som.lock_or_recover().descends(cls, a[1]) as u32)
            }
            3207 => ok((class_of(a[0]) == a[1] && a[1] != 0) as u32),
            3208 => {
                let name = self.som_id_name(a[1]).unwrap_or_default();
                let cls = class_of(a[0]);
                ok(self.shared.som.lock_or_recover().method_by_name(cls, &name).is_some() as u32)
            }
            // somPrintSelf / somDumpSelf write through the thread's output
            // routine, as somPrintf does.
            3209 => {
                let steps = self.som_text_steps(vcpu, format!("{}\n", self.som_describe(a[0])).as_bytes());
                if steps.is_empty() { return ok(a[0]); }
                self.start_chain(CallChain::new(vcpu, steps, false, ChainThen::ReturnRaised(a[0])))
            }
            3210 => {
                // somDumpSelf(level): a line, then the object's somDumpSelfInt.
                let indent = "  ".repeat((a[1] as i32).clamp(0, 32) as usize);
                let mut steps = self.som_text_steps(vcpu, format!("{indent}{}\n", self.som_describe(a[0])).as_bytes());
                let int = self.som_resolve(a[0], TOKEN_SOM_DUMP_SELF_INT);
                steps.push(CallStep::hook_raised(int, vec![a[0], a[1]], RAISED_FIRST, false));
                self.start_chain(CallChain::new(vcpu, steps, false, ChainThen::Return(0)))
            }
            3212 => {
                // somDefaultInit(ctrl): at the root, the object's somInit
                // (classes written for SOM 1.x initialize there).
                let init = self.som_resolve(a[0], TOKEN_SOM_INIT);
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(init, vec![a[0]], RAISED_FIRST, false)], false,
                                                ChainThen::Return(0)))
            }
            3213 => {
                // somDestruct(doFree, ctrl): the object's somUninit, then
                // its memory when doFree (an octet) is set.
                let free = a[1] & 0xFF != 0;
                {
                    let mut rt = self.shared.som.lock_or_recover();
                    if !rt.instances.contains(&a[0]) { return ok(0); }
                    // One free per object, as somFree's.
                    if free && !rt.freeing.insert(a[0]) { return ok(0); }
                }
                let uninit = self.som_resolve(a[0], TOKEN_SOM_UNINIT);
                let then = if free { ChainThen::SomFree { obj: a[0] } } else { ChainThen::Return(0) };
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(uninit, vec![a[0]], RAISED_FIRST, false)], false, then))
            }
            // somCastObj(cls): the object takes ancestor cls's method table
            // (its methods answer); somResetObj puts its own back. TRUE
            // when cast; somResetObj is always TRUE (SOM Programming
            // Reference). Warpine's: no derived "Class->Ancestor" class.
            3222 => {
                let Some(own) = self.som_class_of(a[0]) else { return ok(0) };
                let mtab = {
                    let rt = self.shared.som.lock_or_recover();
                    if !rt.instances.contains(&a[0]) || !rt.descends(own, a[1]) { return ok(0); }
                    rt.classes.get(&a[1]).filter(|c| c.ready).map(|c| c.mtab)
                };
                let Some(mtab) = mtab else { return ok(0) };
                let original = self.som_word(a[0]).unwrap_or(0);
                self.shared.som.lock_or_recover().casts.entry(a[0]).or_insert(original);
                ok(self.set_som_word(a[0], mtab).is_some() as u32)
            }
            3223 => {
                let original = {
                    let mut rt = self.shared.som.lock_or_recover();
                    if !rt.instances.contains(&a[0]) { return ok(1); }
                    rt.casts.remove(&a[0])
                };
                if let Some(m) = original { let _ = self.set_som_word(a[0], m); }
                ok(1)
            }
            // somDefault[Const][V]CopyInit(ctrl, fromObj) and
            // somDefault[Const][V]Assign(ctrl, fromObj): SOMObject has no
            // data, so as an entry of the protocol (a control block) they
            // do nothing; called without one, a shallow copy of the whole
            // instance (Warpine's default, ADR-0122). Assign returns self.
            3214..=3217 => { if a[1] == 0 { self.som_shallow_copy(a[0], a[2]); } ok(0) }
            3218..=3221 => { if a[1] == 0 { self.som_shallow_copy(a[0], a[2]); } ok(a[0]) }
            // ── SOMClass (the receiver is a class object) ──
            3300 | 3301 => {
                let Some(obj) = self.som_new_instance(a[0]) else { return ok(0) };
                if ord == 3301 { return ok(obj); }
                self.som_initialize(vcpu, obj)
            }
            // somRenew / somRenewNoInit / somRenewNoZero /
            // somRenewNoInitNoZero(obj): an instance made in the caller's
            // memory at obj (zeroed unless NoZero, initialized unless
            // NoInit); obj, or 0.
            3328..=3331 => {
                let (init, zero) = (ord == 3328 || ord == 3330, ord == 3328 || ord == 3329);
                match self.som_renew(a[0], a[1], zero) {
                    Some(obj) if init => self.som_initialize(vcpu, obj),
                    Some(obj) => ok(obj),
                    None => ok(0),
                }
            }
            // somGetMemberToken(memberOffset, instanceToken): a data token
            // for the member at that offset in the part instanceToken names.
            3332 => {
                let part = a[2];
                let fits = self.shared.som.lock_or_recover().classes.get(&part).is_some_and(|c| a[1] < c.data_size);
                ok(if fits { self.som_data_token(part, a[1]) } else { 0 })
            }
            // somGetMethodIndex(id): the method's place in the class's
            // method table, -1 when it has none.
            3333 => {
                let name = self.som_id_name(a[1]).unwrap_or_default();
                let rt = self.shared.som.lock_or_recover();
                let index = rt.token_of(a[0], &name)
                    .and_then(|t| rt.classes.get(&a[0])?.slots.iter().position(|s| s.token == t));
                ok(index.map_or(u32::MAX, |i| i as u32))
            }
            // somGetNthMethodInfo(n, descriptor *): the somId of the nth
            // method (no descriptor kept: 0 written).
            3334 => {
                if a[2] != 0 { let _ = self.set_som_word(a[2], 0); }
                ok(self.som_nth_method(a[0], a[1]).map_or(0, |(_, name, _)| self.som_id(&name)))
            }
            // somGetMethodData(id, md *) / somGetNthMethodData(n, md *):
            // the method's somMethodData; TRUE when there is one.
            3335 | 3336 => {
                let found = if ord == 3335 {
                    let name = self.som_id_name(a[1]).unwrap_or_default();
                    let rt = self.shared.som.lock_or_recover();
                    let slots = rt.classes.get(&a[0]).map(|c| c.slots.clone()).unwrap_or_default();
                    rt.token_of(a[0], &name).and_then(|t| slots.iter().position(|s| s.token == t))
                } else { Some(a[1] as usize) };
                ok(found.and_then(|i| self.som_nth_method(a[0], i as u32)).is_some_and(|m| self.som_write_method_data(a[2], m)) as u32)
            }
            // somGetMethodDescriptor(id): no descriptors are kept.
            3337 => ok(0),
            // somGetParents / _get_somInstanceDataOffsets return a sequence
            // by value: as Open Watcom's _System passes it, the caller's
            // buffer comes first (a[0]) and the caller removes it; the
            // receiver is a[1]. The buffer is SOMMalloc'ed.
            3338 => {
                let parents = self.shared.som.lock_or_recover().classes.get(&a[1]).map(|c| c.parents.clone()).unwrap_or_default();
                ok(self.som_write_sequence(a[0], &parents, 1))
            }
            3339 => {
                let parts = self.shared.som.lock_or_recover().classes.get(&a[1]).map(|c| c.parts.clone()).unwrap_or_default();
                let words: Vec<u32> = parts.iter().flat_map(|&(c, off)| [c, off]).collect();
                ok(self.som_write_sequence(a[0], &words, 2))
            }
            3302 => ok(info(a[0], &|c| c.name_addr)),
            3303 => ok(info(a[0], &|c| c.parents.first().copied().unwrap_or(0))),
            3304 => ok(info(a[0], &|c| c.instance_size)),
            // somGetInstancePartSize: the instance variables the class
            // introduced; SOMObject's method-table word is not one.
            3305 => {
                if a[0] == self.shared.som.lock_or_recover().som_object { return ok(0); }
                ok(info(a[0], &|c| c.data_size))
            }
            // The data token of a class is the class itself.
            3306 => ok(info(a[0], &|c| if c.parts.is_empty() { 0 } else { a[0] })),
            // somSetClassData / somGetClassData: the class's pointer to its
            // <className>ClassData structure (IBM's OS/2 2.0 Toolkit
            // SOMCLS.H; round nine W5), the one its build was given until
            // set again. A WE program's comes back raised.
            3341 => {
                let before = self.shared.som.lock_or_recover().classes.get_mut(&a[0])
                    .map_or(0, |c| std::mem::replace(&mut c.class_data, a[1]));
                self.som_let_go(before);
                ok(0)
            }
            3342 => ok(info(a[0], &|c| c.class_data)),
            3307 => ok(info(a[0], &|c| c.slots.len() as u32)),
            // somGetNumStaticMethods: the static methods the class has,
            // inherited ones included (SOM Programming Reference).
            3308 => ok(info(a[0], &|c| c.slots.len() as u32)),
            3309 => ok(self.shared.som.lock_or_recover().descends(a[0], a[1]) as u32),
            3310 => {
                // somInitClass(self, className, parent, dataSize,
                // maxStaticMethods, majorVersion, minorVersion).
                let r = self.som_init_class(a[0], a[1], &[a[2]], a[3]);
                if let Some(c) = self.shared.som.lock_or_recover().classes.get_mut(&a[0]) { c.version = (a[5], a[6]); }
                ok(r)
            }
            3317 => ok(self.som_version_ok(a[0], (a[1], a[2])) as u32), // somCheckVersion(major, minor)
            3318 => {
                // somGetVersionNumbers(&major, &minor).
                let v = self.shared.som.lock_or_recover().classes.get(&a[0]).map_or((0, 0), |c| c.version);
                if a[1] != 0 { let _ = self.set_som_word(a[1], v.0); }
                if a[2] != 0 { let _ = self.set_som_word(a[2], v.1); }
                ok(0)
            }
            3319 => ok(info(a[0], &|c| c.mtab)),
            3320 => ok(info(a[0], &|c| c.offset_of(a[0]).unwrap_or(0))),
            3321 | 3322 => {
                // somFindMethod(Ok)(id, &m): the procedure in *m, TRUE when
                // it is static, FALSE for a dynamic one (SOM Programming
                // Reference); not found: NULL, FALSE, and the Ok form raises
                // SOMERROR_MethodNotFound.
                let proc = self.som_find_method(a[0], a[1]);
                if a[2] != 0 { let _ = self.set_som_word(a[2], proc.unwrap_or(0)); }
                match proc {
                    Some(_) => ok(self.som_find_static_method(a[0], a[1]).is_some() as u32),
                    None if ord == 3322 => self.som_raise(vcpu, SOMERROR_METHOD_NOT_FOUND, 0, 0, 0),
                    None => ok(0),
                }
            }
            3323..=3325 => {
                // somFindSMethod / somFindSMethodOk (static methods) /
                // somLookupMethod(id) (name lookup: dynamic ones too).
                let proc = if ord == 3325 { self.som_find_method(a[0], a[1]) } else { self.som_find_static_method(a[0], a[1]) };
                match proc {
                    Some(p) => ok(p),
                    None if ord == 3323 => ok(0),
                    None => self.som_raise(vcpu, SOMERROR_METHOD_NOT_FOUND, 0, 0, 0),
                }
            }
            // somAllocate(size) / somDeallocate(memptr): through SOMMalloc
            // and SOMFree, a program's replacements included.
            3326 => {
                let malloc = self.som_var(SOM_VAR_MALLOC);
                if malloc == thunk(SOM_MALLOC) || malloc == 0 { return self.som_call(vcpu, SOM_MALLOC, &[a[1], 0, 0, 0, 0, 0, 0, 0, 0, 0]); }
                // A size past 32 bits (`we_exec::SATURATED_VALUES`): the
                // program's own SOMMalloc is not asked for less than that.
                if self.is_we() && a[1] == u32::MAX { return self.som_raise(vcpu, SOMERROR_OUT_OF_MEMORY, 0, 0, 0); }
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook(malloc, vec![a[1]], false)], false, ChainThen::ReturnLast))
            }
            // somDeallocate: the block goes; an object freed this way (a
            // destructor's own deallocation) is no object any more.
            3327 => {
                self.som_forget_object(a[1]);
                let free = self.som_var(SOM_VAR_FREE);
                if free == thunk(SOM_FREE_MEM) || free == 0 { self.som_free_mem(a[1]); return ok(0); }
                // The block, raised: the program's SOMFree gets what its
                // SOMMalloc gave (round nine W1).
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(free, vec![a[1]], RAISED_FIRST, false)], false, ChainThen::Return(0)))
            }
            3311 => ok(self.som_add_method(a[0], a[1], a[3], a[5])),
            3312 => ok(self.som_override(a[0], a[1], a[2])),
            3340 => {
                self.som_add_dynamic(a[0], a[1], a[3], a[4]);
                ok(0)
            }
            3313 => ok(self.som_class_ready(a[0])),
            3314 | 3315 => {
                let name = self.som_id_name(a[1]).unwrap_or_default();
                let token = self.shared.som.lock_or_recover().token_of(a[0], &name).unwrap_or(0);
                ok(if ord == 3314 { token } else { (token != 0) as u32 })
            }
            3316 => ok(self.som_init_mi_class(a, 0)),
            // ── SOMClassMgr ──
            3401 => {
                let name = self.som_id_name(a[1]).unwrap_or_default();
                ok(self.shared.som.lock_or_recover().lookup(&name).unwrap_or(0))
            }
            3400 => self.som_find_via_methods(vcpu, a, false).unwrap_or_else(|| self.som_find_class(vcpu, a[1], a[2], a[3], None, false)),
            3403 => self.som_find_via_methods(vcpu, a, true).unwrap_or_else(|| self.som_find_class(vcpu, a[1], a[2], a[3], Some(a[4]), false)),
            // somGetRelatedClasses(cls): the affinity group of the module
            // that made the class, a SOMMalloc'ed array ending with NULL —
            // the class whose lookup loaded it, then the group newest
            // first; NULL for a class no module made.
            3409 => {
                let group = {
                    let rt = self.shared.som.lock_or_recover();
                    rt.modules.get(&a[1]).map(|&hmod| {
                        let mut g: Vec<u32> = rt.ready_order.iter().rev()
                            .filter(|c| rt.modules.get(c) == Some(&hmod)).copied().collect();
                        g.insert(0, rt.module_cause.get(&hmod).copied().unwrap_or_else(|| *g.last().unwrap_or(&a[1])));
                        g
                    })
                };
                let Some(mut group) = group else { return ok(0) };
                group.push(0);
                let Some(array) = self.som_malloc(group.len() as u32 * self.som_w()) else { return ok(0) };
                for (i, c) in group.iter().enumerate() { let _ = self.set_som_word_at(array, i as u32, *c); }
                ok(array)
            }
            // somGetInitFunction: the name SOMClassInitFuncName gives.
            3408 => {
                let func = self.som_var(SOM_VAR_CLASS_INIT_FUNC_NAME);
                if func == thunk(SOM_DEFAULT_CLASS_INIT_FUNC_NAME) || func == 0 { return ok(self.som_init_func_name()); }
                self.start_chain(CallChain::new(vcpu, vec![CallStep::hook(func, Vec::new(), false)], false, ChainThen::ReturnLast))
            }
            3410 => ok(self.som_substitute_class(a[1], a[2])),
            3411 => ok(self.som_merge_into(a[0], a[1])),
            // _get_somRegisteredClasses: every registered class, a
            // sequence returned by value (its buffer SOMMalloc'ed).
            3412 => {
                let mut classes: Vec<u32> = self.shared.som.lock_or_recover().by_name.values().copied().collect();
                classes.sort_unstable();
                ok(self.som_write_sequence(a[0], &classes, 1))
            }
            // The interface repository (ADR-0145): the object set, else a
            // new `Repository` (its class's own somNew) — the class the
            // program made, or else the one SOMIR.DLL holds, loaded
            // through somFindClsInFile — else NULL, "not available" in the
            // Reference.
            3413 => {
                let (set, class) = {
                    let rt = self.shared.som.lock_or_recover();
                    (rt.interface_repository, rt.by_name.get(REPOSITORY_CLASS).copied())
                };
                match (set, class) {
                    (0, Some(class)) => {
                        let new = self.som_resolve(class, TOKEN_SOM_NEW);
                        self.start_chain(CallChain::new(vcpu, vec![CallStep::hook_raised(new, vec![class], RAISED_FIRST, false)], false, ChainThen::ReturnLast))
                    }
                    (0, None) => {
                        let text = format!("{REPOSITORY_CLASS}\0{REPOSITORY_FILE}\0");
                        let Some(block) = self.som_malloc(text.len() as u32) else { return ok(0) };
                        self.write_out_bytes(block, text.as_bytes());
                        let id = self.som_id(REPOSITORY_CLASS);
                        let file = block.wrapping_add(REPOSITORY_CLASS.len() as u32).wrapping_add(1);
                        let step = CallStep::hook(thunk(3403), vec![a[0], id, 0, 0, file], false);
                        self.start_chain(CallChain::new(vcpu, vec![step], false, ChainThen::SomIrClassLoaded { block }))
                    }
                    (set, _) => ok(set),
                }
            }
            3414 => {
                let before = std::mem::replace(&mut self.shared.som.lock_or_recover().interface_repository, a[1]);
                self.som_let_go(before);
                ok(0)
            }
            // somLocateClassFile: without an interface repository, the
            // class's name.
            3404 => self.som_ir_dllname(vcpu, a[1], DllNameFor::Locate)
                .unwrap_or_else(|| ok(self.som_id_name(a[1]).map_or(0, |n| self.som_string(&n)))),
            3405 => self.som_find_class(vcpu, a[1], a[2], a[3], Some(a[4]), true),
            3406 => self.som_unregister(vcpu, a[1]),
            3407 => self.som_unload_class_file(vcpu, a[1]),
            3402 => {
                let mut rt = self.shared.som.lock_or_recover();
                if let Some(name) = rt.classes.get(&a[1]).filter(|c| c.ready).map(|c| c.name.clone()) {
                    rt.by_name.insert(name, a[1]);
                }
                ok(0)
            }
            _ => ok(0),
        }
    }

    /// Write a sequence (`_maximum`, `_length`, `_buffer`) of the
    /// `words.len() / per_item` items in `words` to `seq`, its buffer
    /// SOMMalloc'ed (NULL for none); returns `seq`, as a structure return does.
    /// `somSubstituteClass(mgr, origClassName, newClassName)`: from now on
    /// the lookups by `origClassName` give class `newClassName`, which must
    /// be registered, as must the original, and be its immediate child; the
    /// original's `ClassData.classObject` becomes the new class, so
    /// `<orig>New` makes instances of it (SOM Programming Reference). 0, or
    /// `SOMERROR_NotRegistered` / `SOMERROR_NoParentClass` (unverified:
    /// the Reference says only "non-zero").
    fn som_substitute_class(&self, orig: u32, new: u32) -> u32 {
        let (Some(orig), Some(new)) = (self.som_name(orig), self.som_name(new)) else { return SOMERROR_BAD_ARGUMENT };
        let mut rt = self.shared.som.lock_or_recover();
        let (Some(&old_cls), Some(&new_cls)) = (rt.by_name.get(&orig), rt.by_name.get(&new)) else {
            return SOMERROR_NOT_REGISTERED;
        };
        if old_cls == new_cls || !rt.classes.get(&new_cls).is_some_and(|c| c.parents.contains(&old_cls)) {
            return SOMERROR_NO_PARENT_CLASS;
        }
        rt.substitutes.insert(orig, new_cls);
        let class_data = rt.classes.get(&old_cls).map_or(0, |c| c.class_data);
        drop(rt);
        if class_data != 0 { let _ = self.set_som_word(class_data, new_cls); }
        0
    }

    /// `somMergeInto(receiver, target)`: `target`, a `SOMClassMgr`, takes
    /// over from `receiver`. The registry is the kernel's, shared by every
    /// class manager, so nothing is copied: when `receiver` is
    /// `SOMClassMgrObject`, `target` becomes it (SOM Programming
    /// Reference). A target that is no class manager changes nothing.
    fn som_merge_into(&self, receiver: u32, target: u32) -> u32 {
        let mgr_class = self.shared.som.lock_or_recover().som_class_mgr;
        let is_mgr = self.som_object_class(target).is_some_and(|c| self.shared.som.lock_or_recover().descends(c, mgr_class));
        if !is_mgr { return 0; }
        let Some(var) = self.som_data_address(SOM_CLASS_MGR_OBJECT) else { return 0 };
        if self.som_word(var) == Some(receiver) {
            let _ = self.set_som_word(var, target);
            let before = std::mem::replace(&mut self.shared.som.lock_or_recover().mgr, target);
            self.som_let_go(before);
        }
        0
    }

    fn som_write_sequence(&self, seq: u32, words: &[u32], per_item: usize) -> u32 {
        let n = (words.len() / per_item) as u32;
        let buffer = if words.is_empty() { 0 } else {
            let Some(b) = self.som_malloc(words.len() as u32 * self.som_w()) else { return 0 };
            for (i, w) in words.iter().enumerate() { let _ = self.set_som_word_at(b, i as u32, *w); }
            b
        };
        for (i, v) in [n, n, buffer].into_iter().enumerate() { let _ = self.set_som_word_at(seq, i as u32, v); }
        seq
    }

    /// `somFree`'s chain called `somUninit`: the object's memory goes.
    /// The stand-ins of an object in the reservation area go with it
    /// (round thirty-six).
    pub(crate) fn som_free_done(&self, obj: u32) -> u32 {
        let class_data = self.shared.som.lock_or_recover().classes.get(&obj).map_or(0, |c| c.class_data);
        if self.som_forget_object(obj) {
            self.som_let_go(class_data);
            self.som_free_mem(obj);
            self.release_object_stand_ins(obj);
        }
        0
    }

    /// Drop the records of object `obj` before its memory goes: whether it
    /// was one.
    fn som_forget_object(&self, obj: u32) -> bool {
        let mut rt = self.shared.som.lock_or_recover();
        rt.classes.remove(&obj);
        // A later object at the same address is not cast, nor being freed.
        rt.casts.remove(&obj);
        rt.freeing.remove(&obj);
        rt.instances.remove(&obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 32-bit program's sizes of the structures the tests read.
    const MTAB_HEADER_SIZE: u32 = MTAB_HEADER_WORDS * SOM_WORD_32;
    const SOM_INIT_CTRL_SIZE: u32 = SOM_INIT_CTRL_WORDS * SOM_WORD_32;
    const SOM_INIT_INFO_SIZE: u32 = SOM_INIT_INFO_WORDS * SOM_WORD_32;
    const DATA_ALIGNMENT: u32 = SOM_WORD_32;

    fn ok(r: ApiResult) -> u32 {
        match r { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
    }

    fn call(l: &Loader, ord: u32, args: &[u32]) -> ApiResult {
        let mut a = [0u32; 10];
        a[..args.len()].copy_from_slice(args);
        l.som_call(0, ord, &a)
    }

    /// Run a chain the way a guest would: each step "returns" 0.
    fn finish(l: &Loader, r: ApiResult) -> u32 {
        match r {
            ApiResult::CallChain(mut c) => {
                while c.steps.pop_front().is_some() { c.returned(0, false); }
                match l.finish_chain(&c) {
                    super::super::pm_hook::ChainEnd::Return(v) => v,
                    other => panic!("{other:?}"),
                }
            }
            ApiResult::Normal(v) => v,
            other => panic!("{other:?}"),
        }
    }

    /// A WE program's runtime (ADR-0189): every SOM structure in words of
    /// 8 bytes — the data exports, method tables, class objects, somIds,
    /// an Environment — and instance data aligned to 8.
    #[test]
    fn a_we_programs_som_structures_are_words_of_eight_bytes() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        l.som_init();
        assert_eq!(l.som_w(), SOM_WORD_64);
        let q = |at: u32| l.guest_read::<u64>(at).unwrap();
        // SOMObjectClassData: the class object, then a token per method,
        // each 8 bytes; the exports one after the other in words.
        let obj_data = l.som_data_address(SOM_OBJECT_CLASS_DATA).unwrap();
        let o = q(obj_data) as u32;
        assert_eq!(l.som_data_address(SOM_CLASS_CLASS_DATA).unwrap() - l.som_data_address(SOM_CLASS_CCLASS_DATA).unwrap(),
                   CCLASS_DATA_WORDS * 8);
        assert_eq!(q(obj_data + 8), 1, "somInit's token, the first");
        // The class object's method table: the header's words, then the
        // entries.
        let mtab = q(o) as u32;
        let n = SOMCLASS_METHODS.len() as u64 + SOMOBJECT_METHODS.len() as u64;
        assert_eq!((q(mtab), q(mtab + 3 * 8), q(mtab + 4 * 8)), (u64::from(l.shared.som.lock_or_recover().som_class), 8, 8),
                   "classObject, instanceSize, dataAlignment");
        assert_eq!(q(mtab + 5 * 8), (u64::from(MTAB_HEADER_WORDS) + n) * 8, "mtabSize");
        assert_eq!(q(mtab + u64::from(MTAB_HEADER_WORDS) as u32 * 8), u64::from(thunk(3200)), "somInit's entry");
        // A somId: the string's pointer, then the string.
        let id = l.som_id("hello");
        assert_eq!(q(id), u64::from(id + 8));
        assert_eq!(l.som_id_name(id).as_deref(), Some("hello"));
        // A class with 4 bytes of its own: after SOMObject's 8-byte word,
        // its instance 16 bytes (8-aligned).
        let som_class = l.shared.som.lock_or_recover().som_class;
        let cls = l.som_new_instance(som_class).unwrap();
        let name = put(&l, 0x3000, "Wide");
        l.som_init_class(cls, name, &[o], 4);
        l.som_class_ready(cls);
        let k = l.shared.som.lock_or_recover().classes.get(&cls).cloned().unwrap();
        assert_eq!((k.offset_of(cls), k.instance_size), (Some(8), 16));
        // A static class information's data size: the whole word, not its
        // low half (4 bytes here).
        let size_at = 0x3300 + SCI_INSTANCE_DATA_SIZE * 8;
        for (size, want) in [(4u64, Some(4)), (0x1_0000_0004, None), (u64::from(MAX_INSTANCE_DATA) + 1, None)] {
            l.guest_write::<u64>(size_at, size).unwrap();
            assert_eq!(l.sci_data_size(0x3300), want, "{size:#x}");
        }
        // An Environment's exception: _major, the name, the value, words.
        let ev = 0x3100;
        l.som_set_exception(ev, 1, 0x3200, 0);
        assert_eq!((q(ev), q(ev + 8)), (1, 0x3200));
    }

    /// A WE program's word past 32 bits: a pointer in the high window is
    /// lowered to the pool's address, and written back raised; a
    /// sign-extended -1 keeps its low half.
    #[test]
    fn som_words_past_32_bits_are_window_pointers_or_signed() {
        use super::super::constants::{WE_HIGH_BASE, WE_POOL_BASE};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        l.shared.we_pool.store(true, std::sync::atomic::Ordering::Release);
        l.guest_write::<u64>(0x3000, WE_HIGH_BASE + 0x40).unwrap();
        assert_eq!(l.som_word(0x3000), Some(WE_POOL_BASE + 0x40));
        l.guest_write::<u64>(0x3000, u64::MAX).unwrap();
        assert_eq!(l.som_word(0x3000), Some(u32::MAX), "-1");
        l.set_som_word(0x3000, WE_POOL_BASE + 0x40).unwrap();
        assert_eq!(l.guest_read::<u64>(0x3000), Some(WE_HIGH_BASE + 0x40), "raised back");
        l.set_som_word_at(0x3000, 1, 7).unwrap();
        assert_eq!(l.guest_read::<u64>(0x3008), Some(7));
        // A 32-bit program's words stay 4 bytes.
        let l32 = Loader::new_mock();
        l32.set_som_word_at(0x3000, 1, 9).unwrap();
        assert_eq!(l32.guest_read::<u32>(0x3004), Some(9));
    }

    fn put(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap();
        at
    }

    fn root(l: &Loader, ord: u32) -> u32 {
        l.guest_read::<u32>(l.som_data_address(ord).unwrap()).unwrap()
    }

    /// The token of root method `n` in its class's exported ClassData.
    /// The token of method `name` in root `ClassData` export `ord`, at its
    /// place in IBM's release order.
    fn named_token(l: &Loader, ord: u32, name: &str) -> u32 {
        let table = match ord {
            SOM_OBJECT_CLASS_DATA => SOMOBJECT_METHODS,
            SOM_CLASS_CLASS_DATA => SOMCLASS_METHODS,
            _ => SOMCLASSMGR_METHODS,
        };
        root_token(l, ord, table.iter().position(|m| m.1 == name).expect("a root method"))
    }

    fn root_token(l: &Loader, ord: u32, n: usize) -> u32 {
        l.guest_read::<u32>(l.som_data_address(ord).unwrap() + 4 + 4 * n as u32).unwrap()
    }

    /// A class built as a binding does: an instance of `meta`, its
    /// initialization, methods added or overridden, ready.
    fn new_class(l: &Loader, meta: u32, name: &str, parents: &[u32], size: u32, methods: &[(&str, u32)]) -> u32 {
        let cls = finish(l, call(l, 3300, &[meta]));
        assert_ne!(cls, 0);
        let n = put(l, 0x3400, name);
        if parents.len() <= 1 {
            ok(call(l, 3310, &[cls, n, parents.first().copied().unwrap_or(0), size, 0, 0, 0]));
        } else {
            for (i, p) in parents.iter().enumerate() { l.guest_write::<u32>(0x3800 + 4 * i as u32, *p).unwrap(); }
            let k = parents.len() as u32;
            ok(call(l, 3316, &[cls, 0, n, k, k, 0x3800, size, 4, 0, 0]));
        }
        for &(m, p) in methods {
            let id = ok(call(l, SOM_ID_FROM_STRING, &[put(l, 0x3900, m)]));
            if ok(call(l, 3314, &[cls, id])) != 0 {
                ok(call(l, 3312, &[cls, id, p]));
            } else {
                assert_ne!(ok(call(l, 3311, &[cls, id, 0, p, 0, 0])), 0);
            }
        }
        ok(call(l, 3313, &[cls]));
        cls
    }

    fn token(l: &Loader, cls: u32, name: &str) -> u32 {
        let id = ok(call(l, SOM_ID_FROM_STRING, &[put(l, 0x3900, name)]));
        ok(call(l, 3314, &[cls, id]))
    }

    /// somSubstituteClass: the lookups by the old name give the new class,
    /// an immediate child that must be registered, and a class that goes
    /// takes its substitution along; somMergeInto: a class manager takes
    /// over SOMClassMgrObject, one that is none does not; the registered
    /// classes and the (absent) interface repository (SOM Programming
    /// Reference).
    #[test]
    fn class_substitution_and_a_class_manager_taking_over() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let som_class_mgr = root(&l, SOM_CLASS_MGR_CLASS_DATA);
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        let old = new_class(&l, som_class, "Old", &[som_object], 0, &[]);
        let new = new_class(&l, som_class, "New", &[old], 0, &[]);
        let other = new_class(&l, som_class, "Other", &[som_object], 0, &[]);
        let id = |n: &str| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3A00, n)]));
        let names = |a: &str, b: &str| (put(&l, 0x3B00, a), put(&l, 0x3B40, b));
        // (Each pair is written to the same two strings.)
        let (x, y) = names("Other", "Nowhere");
        assert_eq!(ok(call(&l, 3410, &[mgr, x, y])), SOMERROR_NOT_REGISTERED);
        let (x, y) = names("Other", "New");
        assert_eq!(ok(call(&l, 3410, &[mgr, x, y])), SOMERROR_NO_PARENT_CLASS, "not its child");
        let (x, y) = names("Old", "New");
        assert_eq!(ok(call(&l, 3410, &[mgr, x, y])), 0);
        assert_eq!(ok(call(&l, 3401, &[mgr, id("Old")])), new, "somClassFromId");
        assert_eq!(ok(call(&l, 3400, &[mgr, id("Old"), 0, 0])), new, "somFindClass");
        assert_eq!(ok(call(&l, 3401, &[mgr, id("Other")])), other, "others as they were");
        // The registered classes, as a sequence returned by value.
        let seq = 0x3C00;
        assert_eq!(ok(call(&l, 3412, &[seq, mgr])), seq);
        let (len, buf) = (l.guest_read::<u32>(seq.wrapping_add(4)).unwrap(), l.guest_read::<u32>(seq.wrapping_add(8)).unwrap());
        let listed: Vec<u32> = (0..len).map(|i| l.guest_read::<u32>(buf + 4 * i).unwrap()).collect();
        assert!([old, new, other, som_object, som_class, som_class_mgr].iter().all(|c| listed.contains(c)), "{listed:?}");
        // No Repository class: it is loaded from SOMIR.DLL through
        // somFindClsInFile, then made; nothing loaded: NULL.
        let ApiResult::CallChain(mut c) = call(&l, 3413, &[mgr]) else { panic!("a chain") };
        let Some(CallStep::Guest { proc_addr, args, .. }) = c.steps.pop_front() else { panic!("a call") };
        assert_eq!(proc_addr, thunk(3403), "somFindClsInFile");
        assert_eq!(l.som_id_name(args[1]).as_deref(), Some("Repository"));
        assert_eq!(l.read_guest_string(args[4]), "SOMIR");
        c.returned(0, false);
        assert!(matches!(l.finish_chain(&c), super::super::pm_hook::ChainEnd::Return(0)), "not loaded: NULL");
        // A Repository class made: a new one through its somNew (a chain).
        let repo = new_class(&l, som_class, "Repository", &[som_object], 4, &[]);
        assert!(matches!(call(&l, 3413, &[mgr]), ApiResult::CallChain(_)));
        // One set is the attribute's value.
        ok(call(&l, 3414, &[mgr, repo]));
        assert_eq!(ok(call(&l, 3413, &[mgr])), repo);
        ok(call(&l, 3414, &[mgr, 0]));
        // The new class goes: so does its substitution.
        finish(&l, call(&l, 3406, &[mgr, new]));
        assert_eq!(ok(call(&l, 3401, &[mgr, id("Old")])), old);
        // somMergeInto: an object that is no class manager changes nothing,
        // another class manager becomes SOMClassMgrObject.
        let not_mgr = finish(&l, call(&l, 3300, &[other]));
        ok(call(&l, 3411, &[mgr, not_mgr]));
        assert_eq!(root(&l, SOM_CLASS_MGR_OBJECT), mgr);
        let mgr2 = finish(&l, call(&l, 3300, &[som_class_mgr]));
        ok(call(&l, 3411, &[mgr, mgr2]));
        assert_eq!(root(&l, SOM_CLASS_MGR_OBJECT), mgr2);
        assert_eq!(ok(call(&l, SOM_ENVIRONMENT_NEW, &[])), mgr2, "the kernel's own idea too");
        assert_eq!(ok(call(&l, 3401, &[mgr2, id("Other")])), other, "the registry is the same");
    }

    #[test]
    fn the_root_classes_and_their_exported_data() {
        let l = Loader::new_mock();
        let som_object = root(&l, SOM_OBJECT_CLASS_DATA);
        assert_ne!(som_object, 0);
        assert_eq!(named_token(&l, SOM_OBJECT_CLASS_DATA, "somInit"), TOKEN_SOM_INIT);
        assert_eq!(named_token(&l, SOM_OBJECT_CLASS_DATA, "somUninit"), TOKEN_SOM_UNINIT);
        assert_eq!(named_token(&l, SOM_OBJECT_CLASS_DATA, "somDumpSelfInt"), TOKEN_SOM_DUMP_SELF_INT);
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        assert_eq!(ok(call(&l, SOM_ENVIRONMENT_NEW, &[])), mgr);
        // The manager is an instance of SOMClassMgr, itself a SOMObject.
        let mgr_class = ok(call(&l, 3203, &[mgr]));
        assert_eq!(l.read_guest_string(ok(call(&l, 3204, &[mgr]))), "SOMClassMgr");
        assert_eq!(ok(call(&l, 3206, &[mgr, som_object])), 1, "somIsA SOMObject");
        assert_eq!(ok(call(&l, 3303, &[mgr_class])), som_object, "its parent");
        // somResolve answers from the class's methods.
        let get_class = named_token(&l, SOM_OBJECT_CLASS_DATA, "somGetClass");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, get_class])), thunk(3203), "somGetClass");
        let find = named_token(&l, SOM_CLASS_MGR_CLASS_DATA, "somFindClass");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, find])), thunk(3400), "somFindClass");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[som_object, find])), thunk(SOM_METHOD_ERROR), "not a SOMClassMgr's");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, 99_999])), thunk(SOM_METHOD_ERROR));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[0x1234_0000, 1])), thunk(SOM_METHOD_ERROR), "not an object");
        // The runtime variables hold the allocation procedures.
        assert_eq!(root(&l, SOM_VAR_MALLOC), thunk(SOM_MALLOC));
        assert_eq!(root(&l, SOM_VAR_FREE), thunk(SOM_FREE_MEM));
        assert_eq!(root(&l, SOM_TRACE_LEVEL), 0);
        let span = l.som_data_address(SOM_LAST_DATA).unwrap() + 4 - l.som_data_address(SOM_FIRST_DATA).unwrap();
        assert_eq!(span, data_size(SOM_WORD_32));
    }

    /// A class built as a binding does: a new class object from SOMClass,
    /// somInitClass, a static method, an override, somClassReady; then an
    /// instance, its data, a parent call and somFree.
    #[test]
    fn a_class_is_built_and_used() {
        let l = Loader::new_mock();
        let som_class = root(&l, SOM_CLASS_CLASS_DATA);
        let som_object = root(&l, SOM_OBJECT_CLASS_DATA);
        let cls = new_class(&l, som_class, "Hello", &[som_object], 8, &[("sayHello", 0x0060_0000), ("somInit", 0x0060_1000)]);
        let tok = token(&l, cls, "sayHello");
        assert_eq!(tok as usize, SOMOBJECT_METHODS.len() + SOMCLASS_METHODS.len() + SOMCLASSMGR_METHODS.len() + 1);
        assert_eq!(ok(call(&l, 3304, &[cls])), 12, "4 + its 8 bytes");
        assert_eq!(ok(call(&l, 3306, &[cls])), cls, "its data token");
        // Round nine W5: somGetClassData, none until set (a class built
        // through somBuildClass gets its ClassData's, below), then what
        // somSetClassData sets; the root classes their ClassData exports.
        assert_eq!(ok(call(&l, 3342, &[cls])), 0);
        assert_eq!(ok(call(&l, 3341, &[cls, 0x5000])), 0);
        assert_eq!(ok(call(&l, 3342, &[cls])), 0x5000);
        assert_eq!(ok(call(&l, 3341, &[0x1234_0000, 0x6000])), 0, "not a class: nothing");
        assert_eq!(ok(call(&l, 3342, &[som_class])), l.som_data_address(SOM_CLASS_CLASS_DATA).unwrap());
        assert_eq!(ok(call(&l, 3342, &[som_object])), l.som_data_address(SOM_OBJECT_CLASS_DATA).unwrap());
        // An instance: somNew calls its somInit (the override).
        let r = call(&l, 3300, &[cls]);
        let ApiResult::CallChain(ref c) = r else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0060_1000, .. })));
        let obj = finish(&l, r);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, tok])), 0x0060_0000);
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[obj, cls])), obj + 4);
        assert!(
            matches!(call(&l, SOM_DATA_RESOLVE, &[obj, som_class]), ApiResult::ExitProcess(SOMERROR_BAD_ARGUMENT)),
            "not its ancestor: SOMError"
        );
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE_CHK, &[obj, som_class])), 0, "the checking form answers NULL");
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE_CHK, &[obj, cls])), obj + 4);
        assert_eq!(ok(call(&l, SOM_CLASS_RESOLVE, &[som_object, TOKEN_SOM_INIT])), thunk(3200), "the parent's somInit");
        assert_eq!(l.read_guest_string(ok(call(&l, 3204, &[obj]))), "Hello");
        let id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3100, "sayHello")]));
        let again = ok(call(&l, SOM_ID_FROM_STRING, &[0x3100]));
        assert_ne!(again, id, "each caller owns its id");
        assert_eq!(ok(call(&l, SOM_COMPARE_IDS, &[id, again])), 1, "for the same string");
        assert_eq!(ok(call(&l, 3208, &[obj, id])), 1, "somRespondsTo sayHello");
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1);
        // somFree: somUninit, then the memory. A second somFree while the
        // first runs (another thread's) is refused, not a second free.
        let first = call(&l, 3202, &[obj]);
        assert!(matches!(first, ApiResult::CallChain(_)));
        assert_eq!(ok(call(&l, 3202, &[obj])), 0, "already being freed");
        assert_eq!(ok(call(&l, 3213, &[obj, 1, 0])), 0, "nor through somDestruct");
        assert_eq!(finish(&l, first), 0);
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 0);
        // Its memory may still hold its method table: no dispatch on it
        // (ADR-0191 rule 7).
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, tok])), thunk(SOM_METHOD_ERROR), "freed: no method");
        // Nor on any other path that asks for its class (the second
        // soundness round): dispatch, resolution by name, class tests.
        assert_eq!(l.som_object_class(obj), None, "a freed object has no class");
        assert!(l.shared.som.lock_or_recover().freeing.is_empty());
        // A ready class takes no more methods; the manager finds it.
        assert_eq!(ok(call(&l, 3311, &[cls, id, 0, 0x0060_2000, 0, 0])), 0);
        let mgr = ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        assert_eq!(ok(call(&l, 3400, &[mgr, ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3200, "Hello")])), 0, 0])), cls);
    }

    /// The SOM 2.1 initializers the C++ bindings use: somNew calls the
    /// object's somDefaultInit (straight to somInit at the root),
    /// Round nine W1: SOM's calls into a program's methods mark the object
    /// to be raised for a WE program (an object in `OBJ_ANY` memory reached
    /// them at its pool address), and somNew's chain gives it back raised.
    #[test]
    fn calls_into_a_programs_methods_raise_its_object() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let plain = new_class(&l, som_class, "Raised", &[som_object], 0, &[("somInit", 0x0061_0000), ("somUninit", 0x0061_1000)]);
        let ApiResult::CallChain(c) = call(&l, 3300, &[plain]) else { panic!("a chain") };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0061_0000, raised: 0b1, .. })), "{:?}", c.steps);
        assert!(matches!(c.then, ChainThen::ReturnRaised(_)), "the object, raised");
        let obj = finish(&l, ApiResult::CallChain(c));
        let ApiResult::CallChain(c) = call(&l, 3213, &[obj, 0, 0]) else { panic!("a chain") };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0061_1000, raised: 0b1, .. })), "somUninit");
    }

    /// somDefaultInit calls somInit, somDestruct calls somUninit and frees
    /// only when asked.
    #[test]
    fn default_init_and_destruct() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        assert_eq!(named_token(&l, SOM_OBJECT_CLASS_DATA, "somDefaultInit"), TOKEN_SOM_DEFAULT_INIT);
        let first = |r: &ApiResult| match r {
            ApiResult::CallChain(c) => match c.steps.front() {
                Some(CallStep::Guest { proc_addr, args, .. }) => (*proc_addr, args.clone()),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        // Only somInit overridden: somNew goes to it.
        let plain = new_class(&l, som_class, "Plain", &[som_object], 0, &[("somInit", 0x0061_0000), ("somUninit", 0x0061_1000)]);
        let r = call(&l, 3300, &[plain]);
        assert_eq!(first(&r).0, 0x0061_0000);
        let obj = finish(&l, r);
        // somDefaultInit at the root: the object's somInit.
        let r = call(&l, 3212, &[obj, 0]);
        assert_eq!(first(&r), (0x0061_0000, vec![obj]));
        assert_eq!(finish(&l, r), 0);
        // somDestruct without doFree: somUninit, the object stays.
        let r = call(&l, 3213, &[obj, 0, 0]);
        assert_eq!(first(&r), (0x0061_1000, vec![obj]));
        finish(&l, r);
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1);
        // With doFree (only its low byte counts): the memory goes too.
        finish(&l, call(&l, 3213, &[obj, 0x0100, 0]));
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1, "doFree is an octet");
        finish(&l, call(&l, 3213, &[obj, 1, 0]));
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 0);
        assert_eq!(ok(call(&l, 3213, &[obj, 1, 0])), 0, "not twice");
        // somDestruct overridden: somFree calls it with doFree set and a
        // null control, and leaves the freeing to it.
        let tidy = new_class(&l, som_class, "Tidy", &[som_object], 0, &[("somDestruct", 0x0063_0000)]);
        let obj = finish(&l, call(&l, 3300, &[tidy]));
        let r = call(&l, 3202, &[obj]);
        assert_eq!(first(&r), (0x0063_0000, vec![obj, 1, 0]));
        finish(&l, r);
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1, "freed by the override's chain, not by somFree");
        // Its chain to the root's somDestruct frees it.
        finish(&l, call(&l, 3213, &[obj, 1, 0]));
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 0);
        // somDefaultInit overridden: somNew calls it with a null control.
        let modern = new_class(&l, som_class, "Modern", &[som_object], 0, &[("somDefaultInit", 0x0062_0000)]);
        let r = call(&l, 3300, &[modern]);
        let (proc, args) = first(&r);
        assert_eq!(proc, 0x0062_0000);
        assert_eq!(args[1], 0);
        let obj = finish(&l, r);
        assert_eq!(args[0], obj);
    }

    /// The replaceable runtime variables: somPrintf through a program's
    /// The kernel's guest strings stop at Warpine's protected memory: a
    /// name or `%s` there is not copied or printed.
    #[test]
    fn guest_strings_stop_at_protected_memory() {
        use super::super::constants::SYSTEM_AREA_BASE;
        let l = Loader::new_mock();
        assert!(l.som_bytes(SYSTEM_AREA_BASE, 16).is_none(), "inside");
        let at = super::super::paging::PROCESS_TABLES - 4;
        l.guest_write_bytes(at, b"abcd").unwrap();
        assert!(l.som_bytes(at, 16).is_none(), "running into it");
        assert_eq!(l.som_bytes(put(&l, 0x3400, "ok"), 16).as_deref(), Some(&b"ok"[..]));
    }

    /// SOMOutCharRoutine, somSetOutChar, SOMError's default, and their
    /// initial procedures.
    #[test]
    fn output_and_error_routines() {
        let l = Loader::new_mock();
        for (var, f) in [(SOM_VAR_OUT_CHAR, SOM_DEFAULT_OUT_CHAR), (SOM_VAR_LOAD_MODULE, SOM_DEFAULT_LOAD_MODULE),
                         (SOM_VAR_DELETE_MODULE, SOM_DEFAULT_DELETE_MODULE), (SOM_VAR_ERROR, SOM_DEFAULT_ERROR)] {
            assert_eq!(root(&l, var), thunk(f));
        }
        // The default routine writes directly.
        let fmt = put(&l, 0x3400, "n=%d\n");
        assert_eq!(ok(call(&l, SOM_PRINTF, &[fmt, 42])), 5);
        // A program's routine gets every character, in order.
        assert_eq!(ok(call(&l, SOM_SET_OUT_CHAR, &[0x0063_0000])), 0);
        assert_eq!(l.som_out_routine(0), 0x0063_0000, "this thread's");
        assert_eq!(l.som_out_routine(1), thunk(SOM_DEFAULT_OUT_CHAR), "not another thread's");
        assert_eq!(root(&l, SOM_VAR_OUT_CHAR), thunk(SOM_DEFAULT_OUT_CHAR), "SOMOutCharRoutine stays");
        let r = call(&l, SOM_PRINTF, &[fmt, 42]);
        let ApiResult::CallChain(ref c) = r else { panic!("{r:?}") };
        let chars: Vec<u32> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr: 0x0063_0000, args, .. } => args[0],
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(chars, b"n=42\n".iter().map(|&b| b as u32).collect::<Vec<_>>());
        assert_eq!(finish(&l, r), 5);
        // somSetOutChar(0) puts the default back.
        ok(call(&l, SOM_SET_OUT_CHAR, &[0]));
        assert_eq!(l.som_out_routine(0), thunk(SOM_DEFAULT_OUT_CHAR));
        assert_eq!(ok(call(&l, SOM_DEFAULT_OUT_CHAR, &[b'x' as u32])), 1);
        // SOMError: a warning returns, a fatal code (last digit 9) ends
        // the process with it.
        let file = put(&l, 0x3500, "x.c");
        assert_eq!(ok(call(&l, SOM_DEFAULT_ERROR, &[20012, file, 7])), 0);
        assert!(matches!(call(&l, SOM_DEFAULT_ERROR, &[20019, file, 7]), ApiResult::ExitProcess(20019)));
    }

    /// Class loading: a registered class is found at once; an unknown one
    /// is looked for in a file named after it; a program's SOMLoadModule
    /// is called with the class, the file, "SOMInitModule", the versions
    /// and a handle cell, and the class it made is returned.
    #[test]
    fn classes_are_found_and_loaded() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let mgr = ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let id = |n: &str, at: u32| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, at, n)]));
        let known = new_class(&l, som_class, "Known", &[som_object], 0, &[]);
        assert_eq!(finish(&l, call(&l, 3400, &[mgr, id("Known", 0x3600), 0, 0])), known);
        // somLocateClassFile: the class's name.
        let missing = id("Nowhere", 0x3620);
        assert_eq!(l.read_guest_string(ok(call(&l, 3404, &[mgr, missing, 0, 0]))), "Nowhere");
        // No such file: no class, nothing leaked into a chain.
        assert_eq!(ok(call(&l, 3400, &[mgr, missing, 0, 0])), 0);
        let file = put(&l, 0x3640, "NOFILE");
        assert_eq!(ok(call(&l, 3403, &[mgr, missing, 0, 0, file])), 0);
        // A program's SOMLoadModule.
        let var = l.som_data_address(SOM_VAR_LOAD_MODULE).unwrap();
        l.guest_write::<u32>(var, 0x0064_0000).unwrap();
        let lazy = id("Lazy", 0x3660);
        let r = call(&l, 3403, &[mgr, lazy, 1, 2, file]);
        let ApiResult::CallChain(ref c) = r else { panic!("{r:?}") };
        let Some(CallStep::Guest { proc_addr: 0x0064_0000, args, .. }) = c.steps.front() else { panic!() };
        let args = args.clone();
        assert_eq!(l.read_guest_string(args[0]), "Lazy");
        assert_eq!(l.read_guest_string(args[1]), "NOFILE");
        assert_eq!(l.read_guest_string(args[2]), SOM_INIT_MODULE);
        assert_eq!(&args[3..5], &[1, 2]);
        assert_ne!(args[5], 0, "a handle cell");
        // It "loaded" without making the class: no class.
        assert_eq!(finish(&l, r), 0);
        // It made the class (as SOMInitModule would): that class.
        let r = call(&l, 3405, &[mgr, lazy, 0, 0, file]);
        let made = new_class(&l, som_class, "Lazy", &[som_object], 0, &[]);
        assert_eq!(finish(&l, r), made);
        // A failing SOMLoadModule (non-zero): no class, though one exists.
        let r = call(&l, 3405, &[mgr, lazy, 0, 0, file]);
        let ApiResult::CallChain(mut c) = r else { panic!() };
        c.steps.pop_front();
        c.returned(1, false);
        assert!(matches!(l.finish_chain(&c), super::super::pm_hook::ChainEnd::Return(0)));
        // The default SOMLoadModule without such a file.
        let (cls_name, file_name) = (put(&l, 0x3680, "Lazy"), put(&l, 0x36A0, "NOFILE"));
        assert_eq!(ok(call(&l, SOM_DEFAULT_LOAD_MODULE, &[cls_name, file_name, 0, 0, 0, 0x36C0])),
                   crate::loader::constants::ERROR_MOD_NOT_FOUND);
    }

    /// somFindClass answers NULL for a class that does not meet the
    /// version asked for, registered or just loaded; a program's own
    /// SOMClassInitFuncName names the initialization function; the default
    /// SOMLoadModule fails a module with neither entry point.
    #[test]
    fn class_loading_checks_versions_and_init_names() {
        use super::super::pm_hook::ChainEnd;
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let mgr = ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let id = |n: &str, at: u32| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, at, n)]));
        // A class of version major.minor, made as somInitClass gives it.
        let versioned = |name: &str, major: u32, minor: u32| {
            let cls = finish(&l, call(&l, 3300, &[som_class]));
            ok(call(&l, 3310, &[cls, put(&l, 0x3400, name), som_object, 0, 0, major, minor]));
            ok(call(&l, 3313, &[cls]));
            cls
        };
        let known = versioned("Versioned", 1, 2);
        let vid = id("Versioned", 0x3600);
        assert_eq!(ok(call(&l, 3400, &[mgr, vid, 0, 0])), known);
        assert_eq!(ok(call(&l, 3400, &[mgr, vid, 1, 1])), known, "1.2 meets 1.1");
        assert_eq!(ok(call(&l, 3400, &[mgr, vid, 1, 3])), 0, "registered, too old: NULL");
        assert_eq!(ok(call(&l, 3400, &[mgr, vid, 2, 0])), 0, "another major version: NULL");
        // A program's SOMLoadModule makes a class too old for the request.
        let file = put(&l, 0x3640, "OLDFILE");
        l.guest_write::<u32>(l.som_data_address(SOM_VAR_LOAD_MODULE).unwrap(), 0x0064_0000).unwrap();
        let old = id("Old", 0x3660);
        let r = call(&l, 3405, &[mgr, old, 3, 0, file]);
        versioned("Old", 2, 0);
        assert_eq!(finish(&l, r), 0, "loaded, too old: NULL");
        // A program's SOMClassInitFuncName is asked first; the name it
        // returns goes to SOMLoadModule.
        l.guest_write::<u32>(l.som_data_address(SOM_VAR_CLASS_INIT_FUNC_NAME).unwrap(), 0x0066_0000).unwrap();
        let fresh = id("Fresh", 0x3680);
        let ApiResult::CallChain(mut c) = call(&l, 3400, &[mgr, fresh, 0, 0]) else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0066_0000, .. })));
        c.steps.pop_front();
        c.returned(put(&l, 0x36A0, "MyClassInit"), false);
        let ChainEnd::Next(next) = l.finish_chain(&c) else { panic!() };
        let Some(CallStep::Guest { proc_addr: 0x0064_0000, args, .. }) = next.steps.front() else { panic!() };
        assert_eq!(l.read_guest_string(args[0]), "Fresh");
        assert_eq!(l.read_guest_string(args[2]), "MyClassInit");
        // An empty name falls back to SOMInitModule.
        let ApiResult::CallChain(mut c) = call(&l, 3400, &[mgr, fresh, 0, 0]) else { panic!() };
        c.steps.pop_front();
        c.returned(put(&l, 0x36C0, ""), false);
        let ChainEnd::Next(next) = l.finish_chain(&c) else { panic!() };
        let Some(CallStep::Guest { args, .. }) = next.steps.front() else { panic!() };
        assert_eq!(l.read_guest_string(args[2]), SOM_INIT_MODULE);
        // The default SOMLoadModule: a failing _DLL_InitTerm is
        // ERROR_INIT_ROUTINE_FAILED and the module goes, else the handle.
        let loaded = |result: u32| {
            let hmod = {
                let mut m = l.shared.dll_mgr.lock_or_recover();
                let handle = m.alloc_handle();
                m.register(crate::loader::module_table::LoadedDll {
                    name: "SOMDLL".into(), handle, object_bases: vec![], object_sizes: vec![],
                    exports_by_ordinal: Default::default(), exports_by_name: Default::default(), ref_count: 1,
                    initterm_addr: Some(0x5000), is_builtin: false, imports: vec![] });
                m.add_pending_init(handle, 0x5000);
                assert_eq!(m.begin_inits(0, handle).len(), 1);
                handle
            };
            let ApiResult::CallChain(mut c) = l.init_chain(0, &[(hmod, 0x5000)], vec![CallStep::hook(0x6000, vec![], false)],
                                                           ChainThen::SomModuleLoaded { hmod, phandle: 0x3700 }) else { panic!() };
            c.steps.pop_front();
            c.returned(result, false);
            assert_eq!(c.steps.len() as u32, result, "the entry point only of an initialized module");
            (hmod, l.finish_chain(&c))
        };
        let (hmod, end) = loaded(0);
        assert_eq!(end, ChainEnd::Return(crate::loader::constants::ERROR_INIT_ROUTINE_FAILED));
        assert!(l.shared.dll_mgr.lock_or_recover().find_by_handle(hmod).is_none());
        assert_eq!(l.guest_read::<u32>(0x3700), Some(0), "no handle on failure");
        let (hmod, end) = loaded(1);
        assert_eq!((end, l.guest_read::<u32>(0x3700)), (ChainEnd::Return(0), Some(hmod)));
    }

    /// Warpine's initializer protocol (ADR-0122): a class's table lists its
    /// ancestors once each, parents' ancestors first and the class last,
    /// with the somDefaultInit / somDestruct each introduced or overrode
    /// (0 for inherited ones) and its data offset; a control block flags
    /// every entry but the class's own. WrpSomDataExport gives the data
    /// exports' addresses.
    #[test]
    fn initializer_tables_follow_the_ancestry() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        // A diamond: Base; Left and Right from Base; Bottom from both.
        let base = new_class(&l, som_class, "Base", &[som_object], 4,
                             &[("somDefaultInit", 0x0061_0000), ("somDestruct", 0x0061_1000)]);
        let left = new_class(&l, som_class, "Left", &[base], 8, &[("somDefaultInit", 0x0062_0000)]);
        let right = new_class(&l, som_class, "Right", &[base], 4, &[]);
        let bottom = new_class(&l, som_class, "Bottom", &[left, right], 0, &[("somDestruct", 0x0064_1000)]);
        assert_eq!(l.shared.som.lock_or_recover().init_order(bottom), [som_object, base, left, right, bottom]);
        let ctrl = ok(call(&l, SOM_INIT_CTRL_NEW, &[bottom]));
        assert_ne!(ctrl, 0);
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        let (mask, info) = (word(ctrl), word(ctrl + 4));
        assert_eq!((mask, word(ctrl + 8), word(ctrl + 12)), (ctrl + SOM_INIT_CTRL_SIZE, SOM_INIT_INFO_SIZE, 5));
        let entry = |i: u32| [0, 4, 8, 12].map(|o| word(info + i * SOM_INIT_INFO_SIZE + o));
        assert_eq!(entry(0), [som_object, thunk(3212), thunk(3213), 0], "SOMObject introduces both");
        assert_eq!(entry(1), [base, 0x0061_0000, 0x0061_1000, 4]);
        assert_eq!(entry(2), [left, 0x0062_0000, 0, 8], "Left inherits Base's somDestruct");
        assert_eq!(entry(3), [right, 0, 0, 16], "Right inherits both");
        assert_eq!(entry(4), [bottom, 0, 0x0064_1000, 20]);
        let flags: Vec<u8> = (0..5).map(|i| l.guest_read::<u8>(mask + i).unwrap()).collect();
        assert_eq!(flags, [1, 1, 1, 1, 0], "every ancestor still to run, not the class itself");
        // The table is made once and shared; each control block is new.
        let other = ok(call(&l, SOM_INIT_CTRL_NEW, &[bottom]));
        assert_ne!(other, ctrl);
        assert_eq!(word(other + 4), info);
        assert_eq!(ok(call(&l, SOM_INIT_CTRL_FREE, &[other])), 0);
        assert_eq!(ok(call(&l, SOM_INIT_CTRL_NEW, &[0x3000])), 0, "not a class");
        let unready = finish(&l, call(&l, 3300, &[som_class]));
        assert_eq!(ok(call(&l, SOM_INIT_CTRL_NEW, &[unready])), 0, "not ready");
        // SOMObject's own table: itself alone, nothing flagged.
        let root_ctrl = ok(call(&l, SOM_INIT_CTRL_NEW, &[som_object]));
        assert_eq!(word(root_ctrl + 12), 1);
        assert_eq!(l.guest_read::<u8>(word(root_ctrl)), Some(0));
        // The data exports.
        assert_eq!(ok(call(&l, SOM_DATA_EXPORT, &[SOM_OBJECT_CLASS_DATA])), l.som_data_address(SOM_OBJECT_CLASS_DATA).unwrap());
        assert_eq!(ok(call(&l, SOM_DATA_EXPORT, &[SOM_CLASS_MGR_NEW_CLASS])), 0, "a function, not data");
    }

    /// The kernel's walk (ADR-0122): WrpSomInitWalk / WrpSomDestructWalk
    /// run every own initializer of the object's class
    /// table in order (SOMObject's as its somInit), destructors last
    /// first, each with a new control block whose flags are cleared; the
    /// block is freed afterwards, and the object too for doFree. Classes
    /// with nothing but SOMObject's keep the plain somInit / somUninit.
    #[test]
    fn the_kernel_walks_the_initializer_table() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let plain = new_class(&l, som_class, "Plain", &[som_object], 0, &[]);
        let mixin = new_class(&l, som_class, "Mixin", &[som_object], 4,
                              &[("somDefaultInit", 0x0065_0000), ("somDestruct", 0x0065_1000)]);
        let combo = new_class(&l, som_class, "Combo", &[plain, mixin], 0, &[]);
        let obj = ok(call(&l, 3301, &[combo]));
        // As Mixin's inherited initializer hands over: the walk.
        let ApiResult::CallChain(c) = call(&l, SOM_INIT_WALK, &[obj]) else { panic!() };
        let procs: Vec<(u32, Vec<u32>)> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, .. } => (*proc_addr, args.clone()),
            other => panic!("{other:?}"),
        }).collect();
        let ctrl = procs[1].1[1];
        assert_eq!(procs, [(thunk(3200), vec![obj]), (0x0065_0000, vec![obj, ctrl])], "SOMObject's somInit, then Mixin's");
        let flags: Vec<u8> = (0..4).map(|i| l.guest_read::<u8>(ctrl + SOM_INIT_CTRL_SIZE + i).unwrap()).collect();
        assert_eq!(flags, [0, 0, 0, 0], "the root makes every call");
        assert_eq!(finish(&l, ApiResult::CallChain(c)), 0);
        assert!(!l.shared.som.lock_or_recover().heap.blocks.contains_key(&ctrl), "the block is freed");
        // SOMObject's own, without a block, stay SOM 1.x's: somInit only
        // (a class's destructor may call its parent's with the null block
        // it got).
        let ApiResult::CallChain(c) = call(&l, 3212, &[obj, 0]) else { panic!() };
        assert_eq!(c.steps.len(), 1);
        // somFree calls the somDestruct Combo has (Mixin's, the later
        // parent's override); handing over, the walk runs the destructors
        // last first, then frees the memory.
        let ApiResult::CallChain(c) = call(&l, 3202, &[obj]) else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0065_1000, args, .. }) if args == &vec![obj, 1, 0]));
        let ApiResult::CallChain(c) = call(&l, SOM_DESTRUCT_WALK, &[obj, 1]) else { panic!() };
        let procs: Vec<u32> = c.steps.iter().map(|s| match s { CallStep::Guest { proc_addr, .. } => *proc_addr, _ => 0 }).collect();
        assert_eq!(procs, [0x0065_1000, thunk(3201)], "Mixin's somDestruct, then SOMObject's somUninit");
        assert_eq!(finish(&l, ApiResult::CallChain(c)), 0);
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 0, "freed");
        // Nothing but SOMObject's: the walk is SOMObject's somDefaultInit.
        let lone = ok(call(&l, 3301, &[plain]));
        let ApiResult::CallChain(c) = call(&l, SOM_INIT_WALK, &[lone]) else { panic!() };
        assert!(matches!(c.then, ChainThen::Return(0)));
        assert_eq!(c.steps.len(), 1);
    }

    /// The SDK's root IDL (sdk/include/somobj.idl, somcls.idl, somcm.idl;
    /// ADR-0122) has the kernel's release orders, so the ClassData a
    /// somidl-built class reads its parents' tokens from match.
    #[test]
    fn the_sdk_root_idl_has_the_kernel_s_release_orders() {
        let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sdk/include");
        for (file, table) in [("somobj.idl", SOMOBJECT_METHODS), ("somcls.idl", SOMCLASS_METHODS),
                              ("somcm.idl", SOMCLASSMGR_METHODS)] {
            let text = std::fs::read_to_string(sdk.join(file)).expect(file);
            let start = text.find("releaseorder:").expect("a release order") + "releaseorder:".len();
            let order: Vec<&str> = text[start..].split(';').next().unwrap_or("")
                .split(',').map(str::trim).collect();
            let kernel: Vec<&str> = table.iter().map(|m| m.1).collect();
            assert_eq!(order, kernel, "{file}");
        }
    }

    /// Stage S3 (ADR-0122): SOMObject's copy and assign initializers copy
    /// the instance shallowly when called without a control block (and
    /// do nothing as an entry of the protocol); directinitclasses change
    /// which ancestors a class's table visits.
    #[test]
    fn copy_assign_and_direct_init_classes() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let pt = new_class(&l, som_class, "Point", &[som_object], 8, &[]);
        let (a, b) = (ok(call(&l, 3301, &[pt])), ok(call(&l, 3301, &[pt])));
        l.guest_write::<u32>(b.wrapping_add(4), 7).unwrap();
        l.guest_write::<u32>(b.wrapping_add(8), 9).unwrap();
        let copy = named_token(&l, SOM_OBJECT_CLASS_DATA, "somDefaultCopyInit");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[a, copy])), thunk(3214), "no longer NotImplementedYet");
        assert_eq!(ok(call(&l, 3214, &[a, 0, b])), 0);
        assert_eq!((l.guest_read::<u32>(a.wrapping_add(4)), l.guest_read::<u32>(a.wrapping_add(8))), (Some(7), Some(9)));
        l.guest_write::<u32>(b.wrapping_add(4), 1).unwrap();
        assert_eq!(ok(call(&l, 3218, &[a, 0, b])), a, "somDefaultAssign returns self");
        assert_eq!(l.guest_read::<u32>(a.wrapping_add(4)), Some(1));
        l.guest_write::<u32>(b.wrapping_add(4), 2).unwrap();
        assert_eq!(ok(call(&l, 3218, &[a, 0x3000, b])), a, "as a protocol entry: nothing");
        assert_eq!(l.guest_read::<u32>(a.wrapping_add(4)), Some(1));
        // Only from an object of the class or a descendant.
        let other = new_class(&l, som_class, "Other", &[som_object], 8, &[]);
        let o = ok(call(&l, 3301, &[other]));
        l.guest_write::<u32>(o.wrapping_add(4), 55).unwrap();
        ok(call(&l, 3214, &[a, 0, o]));
        assert_eq!(l.guest_read::<u32>(a.wrapping_add(4)), Some(1), "an unrelated class: nothing");
        ok(call(&l, 3214, &[a, 0, 0x3000]));
        // directinitclasses: Bottom's initializers visit Right before Left.
        let left = new_class(&l, som_class, "DLeft", &[som_object], 0, &[]);
        let right = new_class(&l, som_class, "DRight", &[som_object], 0, &[]);
        let bottom = new_class(&l, som_class, "DBottom", &[left, right], 0, &[]);
        assert_eq!(l.shared.som.lock_or_recover().init_order(bottom), [som_object, left, right, bottom]);
        let ctrl = ok(call(&l, SOM_INIT_CTRL_NEW, &[bottom]));
        let id = |n: &str, at: u32| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, at, n)]));
        let (r, lf) = (id("DRight", 0x3600), id("DLeft", 0x3620));
        l.guest_write::<u32>(0x3700, r).unwrap();
        l.guest_write::<u32>(0x3704, lf).unwrap();
        assert_eq!(ok(call(&l, SOM_SET_DIRECT_INIT_CLASSES, &[bottom, 2, 0x3700])), 0);
        assert_eq!(l.shared.som.lock_or_recover().init_order(bottom), [som_object, right, left, bottom]);
        // The table is made again: Right's entry before Left's.
        let info = l.guest_read::<u32>(ok(call(&l, SOM_INIT_CTRL_NEW, &[bottom])) + 4).unwrap();
        assert_eq!(l.guest_read::<u32>(info.wrapping_add(SOM_INIT_INFO_SIZE)), Some(right));
        assert_ne!(ctrl, 0);
        l.guest_write::<u32>(0x3700, id("Point", 0x3640)).unwrap();
        assert_eq!(ok(call(&l, SOM_SET_DIRECT_INIT_CLASSES, &[bottom, 1, 0x3700])), 1, "not an ancestor");
    }

    /// Stage S4 (ADR-0122): exceptions in an Environment. somSetException
    /// sets _major, the name and the value (freeing any exception there);
    /// somExceptionId / Value give them while there is one; somExceptionFree
    /// frees the value and clears the Environment.
    #[test]
    fn exceptions_travel_in_the_environment() {
        let l = Loader::new_mock();
        let ev = ok(call(&l, SOM_GET_GLOBAL_ENVIRONMENT, &[]));
        assert_ne!(ev, 0);
        assert_eq!(ok(call(&l, SOM_EXCEPTION_ID, &[ev])), 0, "no exception");
        let name = put(&l, 0x3600, "Gauge::TooBig");
        let value = ok(call(&l, SOM_MALLOC, &[4]));
        l.guest_write::<u32>(value, 10).unwrap();
        assert_eq!(ok(call(&l, SOM_SET_EXCEPTION, &[ev, 1, name, value])), 0);
        assert_eq!(l.guest_read::<u32>(ev), Some(1), "USER_EXCEPTION");
        assert_eq!(ok(call(&l, SOM_EXCEPTION_ID, &[ev])), name);
        assert_eq!(ok(call(&l, SOM_EXCEPTION_VALUE, &[ev])), value);
        // Another exception replaces it, freeing the first value.
        let second = ok(call(&l, SOM_MALLOC, &[4]));
        ok(call(&l, SOM_SET_EXCEPTION, &[ev, 2, name, second]));
        assert!(!l.shared.som.lock_or_recover().heap.blocks.contains_key(&value), "the first value is freed");
        assert_eq!(ok(call(&l, SOM_EXCEPTION_FREE, &[ev])), 0);
        assert!(!l.shared.som.lock_or_recover().heap.blocks.contains_key(&second));
        assert_eq!((l.guest_read::<u32>(ev), ok(call(&l, SOM_EXCEPTION_VALUE, &[ev]))), (Some(0), 0));
        // A value not from SOMMalloc is left alone; a null Environment is ignored.
        ok(call(&l, SOM_SET_EXCEPTION, &[ev, 1, name, 0x3700]));
        ok(call(&l, SOM_EXCEPTION_FREE, &[ev]));
        assert_eq!(ok(call(&l, SOM_SET_EXCEPTION, &[0, 1, name, 0])), 0);
        assert_eq!(ok(call(&l, SOM_EXCEPTION_ID, &[0])), 0);
    }

    /// The second batch of corrections after IBM's SOM Programming
    /// Reference: the levels of somTest / somAssert, SOMObject's part size,
    /// somGetClassName through somGetName, somAllocate through SOMMalloc,
    /// somPrintSelf through the thread's output routine, somInitMIClass's
    /// version, a metaclass's somClassReady after somBuildClass, and a
    /// class manager's own lookup methods.
    #[test]
    fn reference_corrections_second_batch() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let som_class_mgr = l.shared.som.lock_or_recover().som_class_mgr;
        let set = |var: u32, v: u32| l.guest_write::<u32>(l.som_data_address(var).unwrap(), v).unwrap();
        let chained = |r: ApiResult| matches!(r, ApiResult::CallChain(_));
        // somTest / somAssert: a program's SOMError shows when one is raised.
        set(SOM_VAR_ERROR, 0x0066_0000);
        let msg = put(&l, 0x3000, "m");
        assert_eq!(ok(call(&l, SOM_TEST, &[1, 9, 0, 0, msg])), 0, "passed, SOM_AssertLevel 0: nothing");
        assert_eq!(ok(call(&l, SOM_TEST, &[0, 2, 0, 0, msg])), 0, "a warning, SOM_WarnLevel 0: nothing");
        assert!(chained(call(&l, SOM_TEST, &[0, 9, 0, 0, msg])), "a fatal failure always");
        assert_eq!(ok(call(&l, SOM_ASSERT, &[0, 20012, 0, 0, msg])), 0, "a warning code, SOM_WarnLevel 0");
        assert!(chained(call(&l, SOM_ASSERT, &[0, 20019, 0, 0, msg])), "a fatal code always");
        set(SOM_WARN_LEVEL, 1);
        assert!(chained(call(&l, SOM_TEST, &[0, 2, 0, 0, msg])), "a warning above SOM_WarnLevel 0");
        assert!(chained(call(&l, SOM_ASSERT, &[0, 20012, 0, 0, msg])));
        // SOMObject introduces no instance variables.
        assert_eq!(ok(call(&l, 3305, &[som_object])), 0);
        // somGetClassName asks the class's somGetName (a metaclass's own).
        let namer = new_class(&l, som_class, "Namer", &[som_class], 0, &[("somGetName", 0x0067_0000)]);
        let named = new_class(&l, namer, "Named", &[som_object], 0, &[]);
        let obj = ok(call(&l, 3301, &[named]));
        let ApiResult::CallChain(c) = call(&l, 3204, &[obj]) else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0067_0000, args, .. }) if args == &vec![named]));
        let plain = new_class(&l, som_class, "Plain2", &[som_object], 0, &[]);
        let p = ok(call(&l, 3301, &[plain]));
        assert_eq!(l.read_guest_string(ok(call(&l, 3204, &[p]))), "Plain2");
        // somAllocate through a program's SOMMalloc.
        set(SOM_VAR_MALLOC, 0x0068_0000);
        let ApiResult::CallChain(c) = call(&l, 3326, &[plain, 16]) else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0068_0000, args, .. }) if args == &vec![16]));
        set(SOM_VAR_MALLOC, thunk(SOM_MALLOC));
        // somPrintSelf through this thread's output routine.
        ok(call(&l, SOM_SET_OUT_CHAR, &[0x0063_0000]));
        let ApiResult::CallChain(c) = call(&l, 3209, &[p]) else { panic!() };
        assert!(c.steps.iter().all(|s| matches!(s, CallStep::Guest { proc_addr: 0x0063_0000, .. })));
        assert!(matches!(c.then, ChainThen::ReturnRaised(r) if r == p), "returns the object, raised for a WE caller");
        ok(call(&l, SOM_SET_OUT_CHAR, &[0]));
        // somInitMIClass records its version (the minor from the 11th word).
        let mi = finish(&l, call(&l, 3300, &[som_class]));
        l.guest_write::<u32>(0x3800, som_object).unwrap();
        let a = [mi, 0, put(&l, 0x3820, "Versioned2"), 1, 1, 0x3800, 0, 4, 0, 3];
        assert_eq!(l.som_init_mi_class(&a, 7), 0);
        ok(call(&l, 3313, &[mi]));
        assert_eq!((ok(call(&l, 3317, &[mi, 3, 7])), ok(call(&l, 3317, &[mi, 3, 8]))), (1, 0));
        // somBuildClass: the metaclass's own somClassReady runs.
        let readier = new_class(&l, som_class, "Readier", &[som_class], 0, &[("somClassReady", 0x0069_0000)]);
        assert_ne!(readier, 0);
        let built_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3840, "Built")]));
        let meta_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3860, "Readier")]));
        let none = [(0, 0); 6];
        let sci = put_sci(&l, 0x4000, built_id, &[], 0x5900, 0, 0x5000, 0, none, 0, 0, meta_id);
        let ApiResult::CallChain(c) = call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]) else { panic!() };
        let built = l.guest_read::<u32>(0x5000).unwrap();
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x0069_0000, args, .. }) if args == &vec![built]));
        // ... after its own somDefaultInit, which initializes the class
        // object (no control block: the walk starts there).
        let initer = new_class(&l, som_class, "Initer", &[som_class], 0,
                               &[("somDefaultInit", 0x006B_0000), ("somClassReady", 0x006C_0000)]);
        assert_ne!(initer, 0);
        let inited_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x38E0, "Inited")]));
        let initer_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3900, "Initer")]));
        let sci = put_sci(&l, 0x4100, inited_id, &[], 0x5A80, 0, 0x5080, 0, none, 0, 0, initer_id);
        let ApiResult::CallChain(c) = call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]) else { panic!() };
        let inited = l.guest_read::<u32>(0x5080).unwrap();
        let procs: Vec<(u32, Vec<u32>)> = c.steps.iter().map(|s| match s {
            CallStep::Guest { proc_addr, args, .. } => (*proc_addr, args.clone()),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(procs, vec![(0x006B_0000, vec![inited, 0]), (0x006C_0000, vec![inited])]);
        // A metaclass without its own somDefaultInit adds no step (above).
        // A class manager's own somLocateClassFile, then its somFindClsInFile.
        let my_mgr = new_class(&l, som_class, "MyMgr", &[som_class_mgr], 0, &[("somLocateClassFile", 0x006A_0000)]);
        let m = ok(call(&l, 3301, &[my_mgr]));
        let nowhere = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3880, "Nowhere2")]));
        let ApiResult::CallChain(mut c) = call(&l, 3400, &[m, nowhere, 0, 0]) else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x006A_0000, args, .. }) if args == &vec![m, nowhere, 0, 0]));
        c.steps.pop_front();
        c.returned(0x38A0, false);
        let super::super::pm_hook::ChainEnd::Next(next) = l.finish_chain(&c) else { panic!() };
        assert!(matches!(next.steps.front(), Some(CallStep::Guest { proc_addr, args, .. })
                         if *proc_addr == thunk(3403) && args == &vec![m, nowhere, 0, 0, 0x38A0]));
        // A registered class is answered at once, overrides or not.
        assert_eq!(ok(call(&l, 3400, &[m, ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x38C0, "Plain2")])), 0, 0])), plain);
    }

    /// The entries the Reference documents that the kernel lacked: the
    /// somRenew family, introspection, somGetInitFunction, somCastObj /
    /// somResetObj, somMainProgram and somEnvironmentEnd.
    #[test]
    fn renew_introspection_and_casts() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let mgr = ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let base = new_class(&l, som_class, "RBase", &[som_object], 8, &[("ping", 0x0070_0000)]);
        let kid = new_class(&l, som_class, "RKid", &[base], 4, &[("ping", 0x0071_0000)]);
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        // somRenew: an instance in the caller's memory, zeroed, initialized.
        l.guest_write::<u32>(0x3004, 0xFFFF_FFFF).unwrap();
        let ApiResult::CallChain(c) = call(&l, 3328, &[kid, 0x3000]) else { panic!() };
        assert!(matches!(c.then, ChainThen::ReturnRaised(0x3000)), "the buffer, raised for a WE caller");
        assert_eq!(word(0x3004), 0, "zeroed");
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[0x3000])), 1);
        let ping = token(&l, base, "ping");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[0x3000, ping])), 0x0071_0000);
        // NoInitNoZero: neither.
        l.guest_write::<u32>(0x3104, 7).unwrap();
        assert_eq!(ok(call(&l, 3331, &[kid, 0x3100])), 0x3100);
        assert_eq!(word(0x3104), 7, "not zeroed");
        assert_eq!(ok(call(&l, 3329, &[0x5555, 0x3200])), 0, "not a class");
        // somGetMemberToken: the field at offset 4 of Base's part.
        let tok = ok(call(&l, 3332, &[base, 4, base]));
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[0x3000, tok])), 0x3000 + 4 + 4, "Base's part, then 4");
        assert_eq!(ok(call(&l, 3332, &[base, 8, base])), 0, "past the part");
        // somGetMethodIndex / somGetNthMethodInfo / somGetMethodData.
        let id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3300, "ping")]));
        let index = ok(call(&l, 3333, &[kid, id]));
        assert_ne!(index, u32::MAX);
        let nth = ok(call(&l, 3334, &[kid, index, 0x3400]));
        assert_eq!(l.read_guest_string(word(nth)), "ping");
        assert_eq!(ok(call(&l, 3335, &[kid, id, 0x3500])), 1);
        assert_eq!((word(0x3500 + 12), word(0x3500 + 16)), (ping, 0x0071_0000), "token and procedure");
        assert_eq!(ok(call(&l, 3336, &[kid, index, 0x3600])), 1);
        assert_eq!(word(0x3600 + 16), 0x0071_0000);
        let none = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3320, "nothing")]));
        assert_eq!(ok(call(&l, 3333, &[kid, none])), u32::MAX);
        assert_eq!(ok(call(&l, 3335, &[kid, none, 0x3500])), 0);
        assert_eq!(ok(call(&l, 3337, &[kid, id])), 0, "no descriptors");
        // somCastObj: Base's methods answer until somResetObj.
        let obj = finish(&l, call(&l, 3300, &[kid]));
        assert_eq!(ok(call(&l, 3222, &[obj, base])), 1);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, ping])), 0x0070_0000, "as a Base");
        assert_eq!(ok(call(&l, 3222, &[obj, som_class])), 0, "not an ancestor");
        assert_eq!(ok(call(&l, 3223, &[obj])), 1);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, ping])), 0x0071_0000, "its own again");
        assert_eq!(ok(call(&l, 3223, &[obj])), 1, "always TRUE");
        // somGetInitFunction; somMainProgram; somEnvironmentEnd.
        assert_eq!(l.read_guest_string(ok(call(&l, 3408, &[mgr]))), SOM_INIT_MODULE);
        assert_eq!(ok(call(&l, SOM_MAIN_PROGRAM, &[])), mgr);
        assert_eq!(ok(call(&l, SOM_ENVIRONMENT_END, &[])), 0);
    }

    /// somUnregisterClass forgets a class; somUnloadClassFile forgets the
    /// classes of the module that made one, withdraws their method tables
    /// (their objects resolve nothing) and frees the module.
    #[test]
    fn classes_are_unregistered_and_unloaded() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let mgr = ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let a = new_class(&l, som_class, "ModA", &[som_object], 0, &[("work", 0x0065_0000)]);
        let b = new_class(&l, som_class, "ModB", &[som_object], 0, &[]);
        // somUnregisterClass frees the class object; a second time, 1.
        assert_eq!(ok(call(&l, 3406, &[mgr, b])), 0);
        assert!(!l.shared.som.lock_or_recover().classes.contains_key(&b), "freed");
        assert_eq!(ok(call(&l, 3406, &[mgr, b])), 1, "not registered any more");
        // somUnloadClassFile of an unregistered class: SOMError.
        assert!(matches!(call(&l, 3407, &[mgr, b]), ApiResult::ExitProcess(SOMERROR_NOT_REGISTERED)));
        // A class no file made is freed alone.
        let c = new_class(&l, som_class, "ModC", &[som_object], 0, &[]);
        assert_eq!(ok(call(&l, 3407, &[mgr, c])), 0);
        assert!(!l.shared.som.lock_or_recover().by_name.contains_key("ModC"));
        // The root classes stay.
        assert_eq!(ok(call(&l, 3406, &[mgr, som_object])), 1);
        assert_eq!(ok(call(&l, 3407, &[mgr, som_object])), 1);
        // As if a module 0x1234 had made A and another class B2.
        let b2 = new_class(&l, som_class, "ModB2", &[som_object], 0, &[]);
        l.shared.som.lock_or_recover().modules.extend([(a, 0x1234), (b2, 0x1234)]);
        let obj = finish(&l, call(&l, 3300, &[a]));
        let work = token(&l, a, "work");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, work])), 0x0065_0000);
        // The default SOMDeleteModule: DosFreeModule of an unknown handle.
        assert_ne!(ok(call(&l, 3407, &[mgr, a])), 0);
        let rt = l.shared.som.lock_or_recover();
        assert!(!rt.by_name.contains_key("ModA") && !rt.by_name.contains_key("ModB2") && rt.modules.is_empty());
        assert!(!rt.classes.contains_key(&a) && !rt.classes.contains_key(&b2), "the group's class objects are freed");
        drop(rt);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, work])), thunk(SOM_METHOD_ERROR), "its code is gone");
        // Its instance is dead (ADR-0191 rule 7): a method table made later
        // at the same address does not bring it back.
        assert!(!l.shared.som.lock_or_recover().instances.contains(&obj), "the unloaded class's object is no object");
        assert_eq!(l.som_object_class(obj), None);
        // Its method's token is given to the next new method (ADR-0191:
        // loading and unloading class files does not use tokens up).
        assert!(l.shared.som.lock_or_recover().free_tokens.contains(&work));
        let d = new_class(&l, som_class, "ModD", &[som_object], 0, &[("fresh", 0x0066_0000)]);
        assert_eq!(token(&l, d, "fresh"), work, "the freed token, reused");
        let o = finish(&l, call(&l, 3300, &[d]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[o, work])), 0x0066_0000);
        assert_eq!(ok(call(&l, 3400, &[mgr, ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3700, "ModA")])), 0, 0])), 0,
                   "looked for again (no file here)");
    }

    /// Two parents: methods of both, the right one's override where the
    /// left one kept the introducer's, each ancestor's data once.
    #[test]
    fn multiple_inheritance_merges_methods_and_data() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let a = new_class(&l, som_class, "A", &[som_object], 4, &[("fa", 0xA000), ("shared", 0xA100)]);
        let b = new_class(&l, som_class, "B", &[a], 8, &[("fb", 0xB000)]);
        let c = new_class(&l, som_class, "C", &[a], 12, &[("fc", 0xC000), ("shared", 0xC100), ("somInit", 0xC200)]);
        let d = new_class(&l, som_class, "D", &[b, c], 0, &[]);
        for (m, p) in [("fa", 0xA000), ("fb", 0xB000), ("fc", 0xC000), ("shared", 0xC100), ("somInit", 0xC200)] {
            assert_eq!(ok(call(&l, SOM_CLASS_RESOLVE, &[d, token(&l, d, m)])), p, "{m}");
        }
        assert_eq!(token(&l, d, "shared"), token(&l, a, "shared"), "one token, introduced by A");
        // D: SOMObject 0..4, A 4..8, B 8..16, C 16..28.
        assert_eq!(ok(call(&l, 3304, &[d])), 28);
        let obj = finish(&l, call(&l, 3300, &[d]));
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[obj, a])), obj + 4);
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[obj, b])), obj + 8);
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[obj, c])), obj + 16);
        assert_eq!(ok(call(&l, 3206, &[obj, c])), 1, "somIsA its right parent");
        assert_eq!(ok(call(&l, 3309, &[d, b])), 1);
        assert_eq!(ok(call(&l, 3303, &[d])), b, "somGetParent: the first");
    }

    /// A metaclass with data and a somInit override; a class whose
    /// requested metaclass is unrelated to its parent's gets a derived one.
    #[test]
    fn metaclasses_and_derived_metaclasses() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let m_animal = new_class(&l, som_class, "M_Animal", &[som_class], 12, &[("newAnimal", 0x7000), ("somInit", 0x7100)]);
        let kennel = new_class(&l, som_class, "Kennel", &[som_class], 4, &[("newDog", 0x8000), ("somNew", 0x8100)]);
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[m_animal, som_object])), m_animal);
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[0, som_object])), som_class, "the parent's");
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[som_object, som_object])), 0, "not a metaclass");
        // somNew of a metaclass runs the metaclass's somInit on the new class.
        let r = call(&l, 3300, &[m_animal]);
        let ApiResult::CallChain(ref c) = r else { panic!() };
        assert!(matches!(c.steps.front(), Some(CallStep::Guest { proc_addr: 0x7100, .. })));
        drop(r);
        // A class object of M_Animal carries M_Animal's data.
        let animal = new_class(&l, m_animal, "Animal", &[som_object], 8, &[("talk", 0x9000)]);
        assert_eq!(ok(call(&l, 3203, &[animal])), m_animal);
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[animal, m_animal])), animal + 4);
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[0, animal])), m_animal, "inherited");
        // Dog asks for Kennel: Kennel + M_Animal, made once.
        let derived = ok(call(&l, SOM_METACLASS_FOR, &[kennel, animal]));
        assert!(derived != 0 && derived != kennel && derived != m_animal);
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[kennel, animal])), derived);
        assert_eq!(l.read_guest_string(ok(call(&l, 3302, &[derived]))), "Kennel+M_Animal");
        // Names do not grow without bound as derived ones are derived from.
        let (mut meta, mut base) = (derived, animal);
        for i in 0..6 {
            let other = new_class(&l, som_class, &format!("M_{}{i}", "x".repeat(80)), &[som_class], 0, &[]);
            meta = ok(call(&l, SOM_METACLASS_FOR, &[other, base]));
            assert!(meta != 0);
            base = new_class(&l, meta, &format!("C{i}"), &[base], 0, &[]);
        }
        assert!(l.read_guest_string(ok(call(&l, 3302, &[meta]))).len() <= MAX_NAME);
        let dog = new_class(&l, derived, "Dog", &[animal], 8, &[]);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[dog, token(&l, kennel, "newDog")])), 0x8000);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[dog, token(&l, m_animal, "newAnimal")])), 0x7000);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[dog, TOKEN_SOM_INIT])), 0x7100, "M_Animal's somInit");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[dog, token(&l, som_class, "somNew")])), 0x8100, "Kennel's somNew");
        // Kennel's data, then M_Animal's, in the Dog class object.
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[dog, kennel])), dog + 4);
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[dog, m_animal])), dog + 8);
        assert_eq!(ok(call(&l, SOM_METACLASS_FOR, &[0, dog])), derived);
        // A Dog is an Animal; its class descends from both metaclasses.
        let rex = finish(&l, call(&l, 3301, &[dog]));
        assert_eq!(ok(call(&l, 3206, &[rex, animal])), 1);
        assert_eq!(ok(call(&l, 3206, &[dog, m_animal])), 1);
        assert_eq!(ok(call(&l, 3206, &[dog, kennel])), 1);
    }

    #[test]
    fn the_heap_allocates_frees_and_reallocates() {
        let l = Loader::new_mock();
        let a = ok(call(&l, SOM_MALLOC, &[20]));
        let b = ok(call(&l, SOM_MALLOC, &[20]));
        assert!(a != 0 && b == a + 32, "16-byte rounding in one arena");
        l.guest_write_bytes(a, b"abcdef").unwrap();
        let r = ok(call(&l, SOM_REALLOC, &[a, 100]));
        assert_eq!(l.guest_read_bytes(r, 6).unwrap(), b"abcdef");
        assert_eq!(l.shared.som.lock_or_recover().heap.blocks.get(&a), None, "the old block is gone");
        assert_eq!(ok(call(&l, SOM_MALLOC, &[20])), a, "and reused");
        let z = ok(call(&l, SOM_CALLOC, &[4, 8]));
        assert_eq!(l.guest_read_bytes(z, 32).unwrap(), vec![0; 32]);
        // A failed allocation calls SOMError (SOMERROR_OutOfMemory, fatal).
        assert!(matches!(call(&l, SOM_CALLOC, &[u32::MAX, 2]), ApiResult::ExitProcess(SOMERROR_OUT_OF_MEMORY)), "overflow");
        assert!(matches!(call(&l, SOM_MALLOC, &[MAX_ALLOC + 1]), ApiResult::ExitProcess(SOMERROR_OUT_OF_MEMORY)));
        let big = ok(call(&l, SOM_MALLOC, &[100_000]));
        assert_eq!(big % 4096, 0, "pages of its own");
        ok(call(&l, SOM_FREE_MEM, &[big]));
        ok(call(&l, SOM_FREE_MEM, &[0x1234_5678]));
        assert_eq!(ok(call(&l, SOM_REALLOC, &[0x1234_5678, 8])), 0, "not a block");
        assert_eq!(ok(call(&l, SOM_REALLOC, &[r, 0])), 0, "freed");
        assert_eq!(l.shared.som.lock_or_recover().heap.blocks.get(&r), None);
    }

    #[test]
    fn c_format_follows_printf() {
        let strs = |p: u64| -> Vec<u8> { if p == 1 { b"dog".to_vec() } else { b"cat".to_vec() } };
        let f = |fmt: &str, args: &[u32]| String::from_utf8(c_format(fmt.as_bytes(), &mut Words(&mut args.iter().copied()), &strs)).unwrap();
        assert_eq!(f("\tThe %s says %d%%\n", &[1, 42]), "\tThe dog says 42%\n");
        assert_eq!(f("[%5d|%-5d|%05d|%+d|% d]", &[7, 7, 7, 7, 7]), "[    7|7    |00007|+7| 7]");
        assert_eq!(f("%d %u %x %X %#x %o %c", &[(-3i32) as u32, (-1i32) as u32, 255, 255, 255, 8, b'A' as u32]),
                   "-3 4294967295 ff FF 0xff 10 A");
        assert_eq!(f("%.3d|%.2s|%*d|%-*d|%s", &[5, 2, 4, 9, 3, 1, 0]), "005|ca|   9|1  |(null)");
        assert_eq!(f("%hd %lld %p", &[0x1_FFFF, 1, 1, 0xABCD]), "-1 4294967297 0000ABCD");
        let d = 3.25f64.to_bits();
        let (lo, hi) = (d as u32, (d >> 32) as u32);
        assert_eq!(f("%f %.1f %e %g %G", &[lo, hi, lo, hi, lo, hi, lo, hi, lo, hi]),
                   "3.250000 3.2 3.250000e+00 3.25 3.25");
        let big = 1.5e20f64.to_bits();
        assert_eq!(f("%g", &[big as u32, (big >> 32) as u32]), "1.5e+20");
        assert_eq!(f("%y|100%", &[]), "%y|100%", "unknown conversions are kept");
        assert_eq!(f("%d", &[]), "0", "missing arguments are 0");
        assert!(c_format(b"%4096d%4096d", &mut Words(&mut std::iter::empty()), &strs).len() <= MAX_PRINT);
    }

    #[test]
    fn bad_input_is_refused() {
        let l = Loader::new_mock();
        let som_class = root(&l, SOM_CLASS_CLASS_DATA);
        let cls = finish(&l, call(&l, 3300, &[som_class]));
        // Instance data too large; an unready parent; no name.
        assert_eq!(ok(call(&l, 3310, &[cls, put(&l, 0x3000, "Big"), 0, MAX_INSTANCE_DATA + 1, 0, 0, 0])), 0);
        let other = finish(&l, call(&l, 3300, &[som_class]));
        ok(call(&l, 3310, &[cls, put(&l, 0x3000, "Kid"), other, 4, 0, 0, 0]));
        assert_eq!(ok(call(&l, 3313, &[cls])), 0);
        assert_eq!(ok(call(&l, 3300, &[cls])), 0, "not ready: no instances");
        // Too many parents, or none, for somInitMIClass.
        assert_eq!(ok(call(&l, 3316, &[cls, 0, 0x3000, 99, 99, 0x3800, 0, 4, 0, 0])), 0);
        assert_eq!(ok(call(&l, 3316, &[cls, 0, 0x3000, 0, 0, 0x3800, 0, 4, 0, 0])), 0);
        // somFree of something that is not an object frees nothing.
        assert_eq!(ok(call(&l, 3202, &[0x3000])), 0);
        assert_eq!(l.som_data_address(55), None);
        assert!(matches!(call(&l, SOM_DATA_RESOLVE, &[0x3000, som_class]), ApiResult::ExitProcess(SOMERROR_BAD_ARGUMENT)));
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE_CHK, &[0x3000, som_class])), 0, "not an object");
    }

    /// IBM's SOM 1.0 exports as osFree lists them (`SOM/som/makefile` in
    /// osfree-project/osfree, BSD-3-Clause; ADR-0070), in ordinal order.
    const OSFREE_SOM_EXPORTS: [&str; 47] = [
        "SOMCalloc", "SOMClassCClassData", "SOMClassClassData", "SOMClassInitFuncName",
        "SOMClassMgrCClassData", "SOMClassMgrClassData", "SOMClassMgrObject", "SOMDeleteModule",
        "SOMError", "SOMFree", "SOMLoadModule", "SOMMalloc", "SOMObjectCClassData",
        "SOMObjectClassData", "SOMOutCharRoutine", "SOMRealloc", "SOM_AssertLevel",
        "SOM_TraceLevel", "SOM_WarnLevel", "SOMClassMgrNewClass", "SOMClassNewClass",
        "SOMObjectNewClass", "somAssert", "somBeginPersistentIds", "somCheckArgs", "somCheckId",
        "somCompareIds", "somConstructClass", "somEndPersistentIds", "somEnvironmentNew",
        "somIdFromString", "somLPrintf", "somParentResolve", "somPrefixLevel", "somPrintf",
        "somRegisterId", "somResolve", "somSaveMetrics", "somSetExpectedIds", "somStringFromId",
        "somTest", "somTestCls", "somTotalRegIds", "somUniqueKey", "somVprintf", "somWriteMetrics",
        "somDataResolve",
    ];

    /// Ordinals 1–47 are osFree's; every other SOM export is Warpine's own,
    /// at 3072 or above (ADR-0071), so IBM's later numbers cannot collide with them.
    #[test]
    fn ordinals_follow_osfree_and_keep_ibm_s_range_free() {
        use super::super::api_registry::{all, find_by_module_and_name};
        for (i, name) in OSFREE_SOM_EXPORTS.iter().enumerate() {
            assert_eq!(find_by_module_and_name("SOM", name), Some(i as u32 + 1), "{name}");
        }
        for e in all().iter().filter(|e| e.module == "SOM") {
            let ord = e.ordinal - SOM_BASE;
            assert!(ord <= SOM_LAST_IBM || ord >= SOM_FIRST_PRIVATE, "{} at {ord}", e.name);
            assert!(ord < super::super::constants::SOM_ORDINALS, "{} past the module's ordinals", e.name);
        }
    }

    /// Data exports are ordinals 1–19, each at its own address; the
    /// functions after them are thunks.
    #[test]
    fn data_exports_are_the_first_nineteen() {
        let l = Loader::new_mock();
        let mut seen = HashSet::new();
        for ord in SOM_FIRST_DATA..=SOM_LAST_DATA {
            let at = l.som_data_address(ord).expect("data");
            assert!(seen.insert(at), "ordinal {ord} shares an address");
        }
        assert_eq!(l.som_data_address(SOM_CLASS_MGR_NEW_CLASS), None);
        assert_eq!(root(&l, SOM_CLASS_MGR_OBJECT), l.shared.som.lock_or_recover().mgr);
        // SOMClassInitFuncName holds a procedure giving "SOMInitModule".
        assert_eq!(root(&l, SOM_VAR_CLASS_INIT_FUNC_NAME), thunk(SOM_DEFAULT_CLASS_INIT_FUNC_NAME));
        let name = ok(call(&l, SOM_DEFAULT_CLASS_INIT_FUNC_NAME, &[]));
        assert_eq!(l.read_guest_string(name), SOM_INIT_MODULE);
        assert_eq!(ok(call(&l, SOM_DEFAULT_CLASS_INIT_FUNC_NAME, &[])), name, "one copy");
    }

    /// `<Class>NewClass`, `CClassData.parentMtab` and `somParentResolve`.
    #[test]
    fn new_class_procedures_and_parent_resolution() {
        let l = Loader::new_mock();
        l.som_init();
        let (o, c, m) = {
            let rt = l.shared.som.lock_or_recover();
            (rt.som_object, rt.som_class, rt.som_class_mgr)
        };
        assert_eq!(ok(call(&l, SOM_OBJECT_NEW_CLASS, &[1, 4])), o);
        assert_eq!(ok(call(&l, SOM_CLASS_NEW_CLASS, &[0, 0])), c);
        assert_eq!(ok(call(&l, SOM_CLASS_MGR_NEW_CLASS, &[2, 0])), m);
        // parentMtab: a somParentMtabStruct — the class's own method
        // table, its parents' list, its class object, its instance size.
        let mtab_of = |cls: u32| l.shared.som.lock_or_recover().classes[&cls].mtab;
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        let obj_pm = root(&l, SOM_OBJECT_CCLASS_DATA);
        assert_eq!((word(obj_pm), word(obj_pm + 4), word(obj_pm + 8)), (mtab_of(o), 0, o), "SOMObject: no parents");
        let parents = root(&l, SOM_CLASS_CCLASS_DATA);
        assert_eq!((word(parents), word(parents + 8), word(parents + 16)), (mtab_of(c), c, 4));
        let list = word(parents + 4);
        assert_eq!((word(list), word(list + 4)), (mtab_of(o), 0), "SOMObject's table, one entry");
        let mgr_pm = root(&l, SOM_CLASS_MGR_CCLASS_DATA);
        assert_eq!((word(mgr_pm), word(mgr_pm + 4)), (mtab_of(m), list));
        // SOMObjectCClassData's somDispatch* procedures.
        let dispatch = l.som_data_address(SOM_OBJECT_CCLASS_DATA).unwrap() + 8;
        assert_eq!(word(dispatch), thunk(SOM_METHOD_NOT_IMPLEMENTED));
        // The instance-data token follows parentMtab.
        let token_at = l.som_data_address(SOM_CLASS_CCLASS_DATA).unwrap() + 4;
        assert_eq!(l.guest_read::<u32>(token_at), Some(c));
        let init = named_token(&l, SOM_OBJECT_CLASS_DATA, "somInit");
        assert_eq!(ok(call(&l, SOM_PARENT_RESOLVE, &[parents, init])), thunk(3200), "SOMObject's somInit");
        assert_eq!(ok(call(&l, SOM_PARENT_RESOLVE, &[0, init])), thunk(SOM_METHOD_ERROR));
        let find = named_token(&l, SOM_CLASS_MGR_CLASS_DATA, "somFindClass");
        assert_eq!(ok(call(&l, SOM_PARENT_RESOLVE, &[parents, find])), thunk(SOM_METHOD_ERROR),
                   "not a method of the parent");
        assert_eq!(ok(call(&l, SOM_PARENT_NUM_RESOLVE, &[parents, 1, init])), thunk(3200), "parent 1");
        assert_eq!(ok(call(&l, SOM_PARENT_NUM_RESOLVE, &[parents, 2, init])), thunk(SOM_METHOD_ERROR), "no parent 2");
        assert_eq!(ok(call(&l, SOM_PARENT_NUM_RESOLVE, &[parents, 0, init])), thunk(SOM_METHOD_ERROR));
        assert_eq!(ok(call(&l, SOM_PARENT_RESOLVE, &[obj_pm, init])), thunk(SOM_METHOD_ERROR), "SOMObject has none");
    }

    /// Round nine W5 review: the class a `somConstructClass` init routine
    /// made without `somBuildClass` answers `somGetClassData` with the
    /// structure the call named; one already recorded is kept.
    #[test]
    fn a_constructed_class_answers_with_its_class_data() {
        let l = Loader::new_mock();
        let som_class = root(&l, SOM_CLASS_CLASS_DATA);
        let som_object = root(&l, SOM_OBJECT_CLASS_DATA);
        let cls = new_class(&l, som_class, "Made", &[som_object], 4, &[]);
        let cds = l.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        l.guest_write::<u32>(cds, cls).unwrap();
        assert_eq!(ok(call(&l, 3342, &[cls])), 0);
        l.som_constructed(cds);
        assert_eq!(ok(call(&l, 3342, &[cls])), cds);
        let other = l.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        l.guest_write::<u32>(other, cls).unwrap();
        l.som_constructed(other);
        assert_eq!(ok(call(&l, 3342, &[cls])), cds, "kept");
    }

    /// `somConstructClass` (IBM's OS/2 2.0 Toolkit `SOM.H`) calls the class
    /// init routine with the parent and metaclass once: not when the class
    /// data structure holds a class, not again while it is being built by
    /// the same thread; another thread waits until it is built.
    #[test]
    fn som_construct_class_runs_the_init_routine_once() {
        use super::super::pm_hook::{CallStep, ChainThen};
        let l = Loader::new_mock();
        let cds = l.shared.mem_mgr.lock_or_recover().alloc(4).unwrap();
        l.guest_write::<u32>(cds, 0).unwrap();
        let (init, parent, meta) = (0x0061_0000, 0x1111, 0x2222);
        let ApiResult::CallChain(c) = call(&l, SOM_CONSTRUCT_CLASS, &[init, parent, meta, cds]) else { panic!("a call") };
        let Some(CallStep::Guest { proc_addr, args, .. }) = c.steps.front() else { panic!("the init routine") };
        assert_eq!((*proc_addr, args.as_slice()), (init, &[parent, meta][..]));
        assert!(matches!(c.then, ChainThen::SomConstructed { cds: d } if d == cds));
        // Asked again on the same thread meanwhile (from the routine): done.
        assert!(matches!(call(&l, SOM_CONSTRUCT_CLASS, &[init, parent, meta, cds]), ApiResult::Normal(0)));
        // Another thread waits until the routine has returned and built it.
        let waiter = std::thread::scope(|s| {
            let h = s.spawn(|| {
                let mut a = [0u32; 10];
                a[..4].copy_from_slice(&[init, parent, meta, cds]);
                l.som_call(7, SOM_CONSTRUCT_CLASS, &a)
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            l.guest_write::<u32>(cds, 0x3333).unwrap();
            l.som_constructed(cds);
            h.join().unwrap()
        });
        assert!(matches!(waiter, ApiResult::Normal(0)), "the class built: no second call");
        assert!(l.shared.som.lock_or_recover().constructing.is_empty());
        // Built: nothing to do; no routine or no structure: nothing either.
        assert!(matches!(call(&l, SOM_CONSTRUCT_CLASS, &[init, parent, meta, cds]), ApiResult::Normal(0)));
        assert!(matches!(call(&l, SOM_CONSTRUCT_CLASS, &[0, parent, meta, cds]), ApiResult::Normal(0)));
    }

    /// The id registry: `somCheckId`, `somRegisterId`, `somUniqueKey`,
    /// `somTotalRegIds`; the hints and the metrics do nothing
    /// (`somConstructClass` without a class data structure neither).
    #[test]
    fn ids_are_registered_and_counted() {
        let l = Loader::new_mock();
        // A program's own somId: a pointer to the string's pointer.
        let id = 0x3600;
        l.guest_write::<u32>(id, put(&l, 0x3610, "Fresh")).unwrap();
        let before = ok(call(&l, SOM_TOTAL_REG_IDS, &[]));
        assert_eq!(ok(call(&l, SOM_REGISTER_ID, &[id])), 1, "not registered before");
        assert_eq!(ok(call(&l, SOM_REGISTER_ID, &[id])), 0, "registered now");
        assert_eq!(ok(call(&l, SOM_TOTAL_REG_IDS, &[])), before + 1);
        assert_eq!(ok(call(&l, SOM_CHECK_ID, &[id])), id, "gives the id back");
        let other = 0x3700;
        l.guest_write::<u32>(other, put(&l, 0x3710, "Fresh")).unwrap();
        let key = ok(call(&l, SOM_UNIQUE_KEY, &[id]));
        assert_ne!(key, 0);
        assert_eq!(ok(call(&l, SOM_UNIQUE_KEY, &[other])), key, "one key per string");
        assert_eq!(ok(call(&l, SOM_CHECK_ID, &[0])), 0);
        assert_eq!(ok(call(&l, SOM_REGISTER_ID, &[0])), 0);
        for ord in [SOM_SET_EXPECTED_IDS, SOM_BEGIN_PERSISTENT_IDS, SOM_END_PERSISTENT_IDS, SOM_SAVE_METRICS,
                    SOM_WRITE_METRICS, SOM_CONSTRUCT_CLASS] {
            assert_eq!(ok(call(&l, ord, &[1, 2, 3])), 0, "ordinal {ord}");
        }
        assert_eq!(ok(call(&l, SOM_TOTAL_REG_IDS, &[])), before + 1);
    }

    /// `somIdFromString` gives the caller an id of its own, which it may
    /// free with `SOMFree` (SOM Programming Reference) without harming the
    /// registry: the string is found again afterwards.
    #[test]
    fn caller_ids_can_be_freed() {
        let l = Loader::new_mock();
        let name = put(&l, 0x3100, "Owned");
        let id = ok(call(&l, SOM_ID_FROM_STRING, &[name]));
        assert_eq!(l.read_guest_string(ok(call(&l, SOM_STRING_FROM_ID, &[id]))), "Owned");
        let key = ok(call(&l, SOM_UNIQUE_KEY, &[id]));
        let count = ok(call(&l, SOM_TOTAL_REG_IDS, &[]));
        assert!(l.som_free_mem(id), "the caller's id is a SOMMalloc block");
        let again = ok(call(&l, SOM_ID_FROM_STRING, &[name]));
        assert_eq!(l.read_guest_string(ok(call(&l, SOM_STRING_FROM_ID, &[again]))), "Owned");
        assert_eq!(ok(call(&l, SOM_UNIQUE_KEY, &[again])), key, "the same key");
        assert_eq!(ok(call(&l, SOM_TOTAL_REG_IDS, &[])), count, "registered once");
    }

    /// `somGetNumStaticMethods` counts inherited static methods too (SOM
    /// Programming Reference: "including inherited ones").
    /// somAddDynamicMethod (SOM Programming Reference): a method added to a
    /// ready class, found by name only (somFindMethod's FALSE marks it as
    /// not static; somFindSMethod does not see it, somLookupMethod and
    /// somRespondsTo do), inherited by a class made after it, replaced
    /// when added again; a static name or a NULL procedure is not added.
    /// somDispatch applies it through its apply stub as the Reference has
    /// it: (receiver, retValue, procedure, the caller's va_list).
    #[test]
    fn dynamic_methods_are_found_by_name_and_dispatched_through_their_stub() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let base = new_class(&l, som_class, "DynBase", &[som_object], 0, &[("one", 0x0060_0000)]);
        let id = |s: &str| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3900, s)]));
        let add = |c: u32, name: &str, p: u32, stub: u32| ok(call(&l, 3340, &[c, id(name), 0, p, stub]));
        add(base, "dyn", 0x0060_3000, 0x0060_4000);
        add(base, "one", 0x0060_5000, 0x0060_4000);
        add(base, "nullProc", 0, 0x0060_4000);
        let derived = new_class(&l, som_class, "DynDerived", &[base], 0, &[]);
        let find = |c: u32, name: &str| {
            let r = ok(call(&l, 3321, &[c, id(name), 0x3A00]));
            (r, l.guest_read::<u32>(0x3A00).unwrap())
        };
        assert_eq!(find(base, "dyn"), (0, 0x0060_3000), "found; FALSE: not static");
        assert_eq!(find(derived, "dyn"), (0, 0x0060_3000), "inherited");
        assert_eq!(find(base, "one"), (1, 0x0060_0000), "the static method is not replaced");
        assert_eq!(find(base, "nullProc"), (0, 0), "a NULL procedure is not added");
        assert_eq!(ok(call(&l, 3323, &[base, id("dyn")])), 0, "somFindSMethod: static methods only");
        assert_eq!(ok(call(&l, 3325, &[derived, id("dyn")])), 0x0060_3000, "somLookupMethod: name lookup");
        assert_eq!(ok(call(&l, 3314, &[base, id("dyn")])), 0, "no token");
        add(base, "dyn", 0x0060_6000, 0x0060_4000);
        assert_eq!(find(derived, "dyn").1, 0x0060_6000, "added again: replaced");
        let obj = finish(&l, call(&l, 3300, &[derived]));
        assert_eq!(ok(call(&l, 3208, &[obj, id("dyn")])), 1, "somRespondsTo");
        assert_eq!(ok(call(&l, 3208, &[obj, id("none")])), 0);
        // A va_list (GCC's form) whose first argument is the receiver.
        l.guest_write::<u32>(0x3B00, obj).unwrap();
        let ApiResult::CallChain(c) = l.som_dispatch(0, obj, 0, 0x3C00, id("dyn"), 0x3B00) else { panic!("a chain") };
        match c.steps.front() {
            Some(CallStep::Guest { proc_addr, args, .. }) => {
                assert_eq!((*proc_addr, args.as_slice()), (0x0060_4000, &[obj, 0x3C00, 0x0060_6000, 0x3B00][..]));
            }
            other => panic!("{other:?}"),
        }
        add(base, "noStub", 0x0060_7000, 0);
        assert!(matches!(l.som_dispatch(0, obj, 0, 0x3C00, id("noStub"), 0x3B00), ApiResult::Normal(0)),
                "without an apply stub it is found but not dispatched");
    }

    #[test]
    fn static_method_counts_include_inherited_ones() {
        let l = Loader::new_mock();
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        let count = |c: u32| ok(call(&l, 3308, &[c]));
        assert_eq!(count(som_object) as usize, SOMOBJECT_METHODS.len());
        assert_eq!(count(som_class) as usize, SOMOBJECT_METHODS.len() + SOMCLASS_METHODS.len());
        let cls = new_class(&l, som_class, "Counted", &[som_object], 0, &[("one", 0x0060_0000), ("somInit", 0x0060_1000)]);
        assert_eq!(count(cls), count(som_object) + 1, "the new method, not the override");
        assert_eq!(count(cls), ok(call(&l, 3307, &[cls])), "every method is static: somGetNumMethods agrees");
    }

    /// `somPrefixLevel`, `somLPrintf` and `somVprintf` write through
    /// `SOMOutCharRoutine` as `somPrintf` does.
    #[test]
    fn prefixed_and_va_list_printing() {
        let l = Loader::new_mock();
        ok(call(&l, SOM_SET_OUT_CHAR, &[0x0063_0000]));
        let text = |r: ApiResult| -> String {
            let ApiResult::CallChain(ref c) = r else { panic!("{r:?}") };
            c.steps.iter().map(|s| match s {
                CallStep::Guest { args, .. } => args[0] as u8 as char,
                other => panic!("{other:?}"),
            }).collect()
        };
        assert_eq!(text(call(&l, SOM_PREFIX_LEVEL, &[2])), "    ");
        let fmt = put(&l, 0x3400, "n=%d %s");
        let s = put(&l, 0x3480, "ok");
        assert_eq!(text(call(&l, SOM_L_PRINTF, &[1, fmt, 7, s])), "  n=7 ok");
        // A va_list: the arguments as words in memory.
        l.guest_write::<u32>(0x3500, 9).unwrap();
        l.guest_write::<u32>(0x3504, s).unwrap();
        assert_eq!(text(call(&l, SOM_VPRINTF, &[fmt, 0x3500])), "n=9 ok");
        // Level 0 and negative levels write nothing; huge ones are capped.
        assert_eq!(ok(call(&l, SOM_PREFIX_LEVEL, &[0])), 0);
        assert_eq!(ok(call(&l, SOM_PREFIX_LEVEL, &[u32::MAX])), 0);
        let r = call(&l, SOM_PREFIX_LEVEL, &[1_000_000]);
        assert_eq!(text(r).len(), (SOM_MAX_PREFIX_LEVEL * SOM_PREFIX_WIDTH) as usize);
    }

    /// The root classes' `ClassData` hold a token for every method of
    /// IBM's release order, at IBM's offsets; a method Warpine lacks
    /// raises `SOMERROR_NotImplementedYet` (Ignore severity) and returns 0
    /// (ADR-0072).
    #[test]
    fn class_data_follows_ibm_s_release_order() {
        let l = Loader::new_mock();
        l.som_init();
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        assert_eq!(data_export_size(SOM_OBJECT_CLASS_DATA, SOM_WORD_32), 4 + 4 * 32);
        assert_eq!(data_export_size(SOM_CLASS_CLASS_DATA, SOM_WORD_32), 4 + 4 * 76);
        assert_eq!(data_export_size(SOM_CLASS_MGR_CLASS_DATA, SOM_WORD_32), 4 + 4 * 22);
        // IBM's SOMObject order: somInit, somUninit, somFree,
        // somDefaultVCopyInit, somGetClassName, somGetClass, …
        assert_eq!(SOMOBJECT_METHODS[4].1, "somGetClassName");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, root_token(&l, SOM_OBJECT_CLASS_DATA, 4)])), thunk(3204));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, root_token(&l, SOM_OBJECT_CLASS_DATA, 5)])), thunk(3203));
        // somFindClsInFile comes first in SOMClassMgr's.
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, root_token(&l, SOM_CLASS_MGR_CLASS_DATA, 0)])), thunk(3403));
        // A method Warpine lacks: a warning through SOMError, then 0.
        let dispatch_d = named_token(&l, SOM_OBJECT_CLASS_DATA, "somDispatchD");
        let proc = ok(call(&l, SOM_RESOLVE, &[mgr, dispatch_d]));
        assert_eq!(proc, thunk(SOM_METHOD_NOT_IMPLEMENTED));
        // somDispatch is Warpine's now (ADR-0126).
        let dispatch = named_token(&l, SOM_OBJECT_CLASS_DATA, "somDispatch");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[mgr, dispatch])), thunk(3224));
        assert_eq!(ok(call(&l, SOM_METHOD_NOT_IMPLEMENTED, &[mgr])), 0);
        // Every token is distinct and resolves to a procedure.
        let all: HashSet<u32> = (0..32).map(|i| root_token(&l, SOM_OBJECT_CLASS_DATA, i)).collect();
        assert_eq!(all.len(), 32);
    }

    /// Method tables have IBM's header (`somMethodTab`): class object,
    /// class name, instance size, alignment and size, then the entries.
    #[test]
    fn method_tables_have_ibm_s_header() {
        let l = Loader::new_mock();
        l.som_init();
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        let mtab = word(mgr);
        let cls = l.shared.som.lock_or_recover().som_class_mgr;
        assert_eq!(word(mtab), cls, "classObject");
        assert_eq!(word(mtab + 4), 0, "classInfo");
        assert_eq!(l.read_guest_string(word(mtab + 8)), "SOMClassMgr");
        assert_eq!(word(mtab + 12), 4, "instanceSize");
        assert_eq!(word(mtab + 16), DATA_ALIGNMENT);
        let n = SOMOBJECT_METHODS.len() + SOMCLASSMGR_METHODS.len();
        assert_eq!(word(mtab + 20), MTAB_HEADER_SIZE + 4 * n as u32, "mtabSize");
        // The entries start after the header, in token order.
        assert_eq!(word(mtab + MTAB_HEADER_SIZE), thunk(3200), "somInit");
        assert_eq!(ok(call(&l, 3319, &[cls])), mtab, "somGetClassMtab");
    }

    /// The SOMClass methods added with IBM's release order: versions,
    /// method lookup by id, the instance offset, allocation.
    #[test]
    fn class_versions_lookup_and_allocation() {
        let l = Loader::new_mock();
        l.som_init();
        let (c, mgr) = { let rt = l.shared.som.lock_or_recover(); (rt.som_class_mgr, rt.mgr) };
        // Versions: the root classes are 1.5.
        assert_eq!(ok(call(&l, 3317, &[c, 1, 4])), 1, "1.4 is met by 1.5");
        assert_eq!(ok(call(&l, 3317, &[c, 1, 6])), 0);
        assert_eq!(ok(call(&l, 3317, &[c, 2, 0])), 0);
        assert_eq!(ok(call(&l, 3317, &[c, 0, 0])), 1, "0.0 asks for nothing");
        ok(call(&l, 3318, &[c, 0x3000, 0x3004]));
        assert_eq!((l.guest_read::<u32>(0x3000), l.guest_read::<u32>(0x3004)), (Some(1), Some(5)));
        // Lookup by somId.
        let id = |s: &str, at: u32| ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, at, s)]));
        let find = id("somFindClass", 0x3100);
        let missing = id("noSuchMethod", 0x3200);
        assert_eq!(ok(call(&l, 3321, &[c, find, 0x3300])), 1);
        assert_eq!(l.guest_read::<u32>(0x3300), Some(thunk(3400)));
        assert_eq!(ok(call(&l, 3321, &[c, missing, 0x3300])), 0);
        assert_eq!(l.guest_read::<u32>(0x3300), Some(0));
        assert_eq!(ok(call(&l, 3323, &[c, find])), thunk(3400), "somFindSMethod");
        assert_eq!(ok(call(&l, 3323, &[c, missing])), 0);
        // The Ok forms raise SOMERROR_MethodNotFound, which is fatal.
        assert!(matches!(call(&l, 3324, &[c, missing]), ApiResult::ExitProcess(SOMERROR_METHOD_NOT_FOUND)));
        assert!(matches!(call(&l, 3325, &[c, missing]), ApiResult::ExitProcess(SOMERROR_METHOD_NOT_FOUND)));
        assert!(matches!(call(&l, 3322, &[c, missing, 0x3300]), ApiResult::ExitProcess(SOMERROR_METHOD_NOT_FOUND)));
        // A program's own SOMError is called instead, and the call returns.
        let at = l.som_data_address(SOM_VAR_ERROR).unwrap();
        l.guest_write::<u32>(at, 0x0064_0000).unwrap();
        let r = call(&l, 3325, &[c, missing]);
        let ApiResult::CallChain(ref chain) = r else { panic!("{r:?}") };
        assert!(matches!(chain.steps.front(), Some(CallStep::Guest { proc_addr: 0x0064_0000, args, .. })
                         if args[0] == SOMERROR_METHOD_NOT_FOUND));
        assert_eq!(finish(&l, r), 0);
        // The instance offset of SOMClassMgr's own data; allocation.
        assert_eq!(ok(call(&l, 3320, &[c])), 4);
        let block = ok(call(&l, 3326, &[c, 64]));
        assert_ne!(block, 0);
        assert_eq!(ok(call(&l, 3327, &[c, block])), 0);
        // somDeallocate of an object (a destructor freeing it): no object
        // any more.
        let o = l.shared.som.lock_or_recover().som_object;
        let obj = ok(call(&l, 3301, &[o]));
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1);
        assert_eq!(ok(call(&l, 3327, &[o, obj])), 0);
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 0);
        let _ = mgr;
    }

    /// somTestCls, somTest, somAssert and somCheckArgs as `somapi.h` and
    /// `somcdev.h` declare them (ADR-0072).
    #[test]
    fn testing_entries_and_argument_flags() {
        let l = Loader::new_mock();
        l.som_init();
        let (o, c, mgr) = { let rt = l.shared.som.lock_or_recover(); (rt.som_object, rt.som_class_mgr, rt.mgr) };
        let file = put(&l, 0x3000, "t.c");
        assert_eq!(ok(call(&l, SOM_TEST_CLS, &[mgr, c, file, 7])), mgr, "an instance: the object itself");
        assert_eq!(ok(call(&l, SOM_TEST_CLS, &[mgr, o, file, 7])), mgr, "of a descendant too");
        assert!(matches!(call(&l, SOM_TEST_CLS, &[0x3100, c, file, 7]), ApiResult::ExitProcess(SOMERROR_TEST_OBJECT_FAILURE)));
        // somTest: a kept condition does nothing; a failed one raises
        // SOMERROR_FailedTest with the given severity.
        assert_eq!(ok(call(&l, SOM_TEST, &[1, 9, file, 8, 0])), 0);
        assert_eq!(ok(call(&l, SOM_TEST, &[0, 1, file, 8, 0])), 0, "a warning returns");
        assert!(matches!(call(&l, SOM_TEST, &[0, 9, file, 8, 0]), ApiResult::ExitProcess(20119)));
        // somAssert: a failed one raises its code.
        assert_eq!(ok(call(&l, SOM_ASSERT, &[1, 20019, file, 9, 0])), 0);
        assert!(matches!(call(&l, SOM_ASSERT, &[0, 20019, file, 9, 0]), ApiResult::ExitProcess(20019)));
        // somCheckArgs: the flags set the levels.
        let args = [put(&l, 0x3200, "prog"), put(&l, 0x3210, "-somtc"), put(&l, 0x3220, "-soma"), put(&l, 0x3230, "-somw")];
        for (i, a) in args.iter().enumerate() { l.guest_write::<u32>(0x3300 + 4 * i as u32, *a).unwrap(); }
        ok(call(&l, SOM_CHECK_ARGS, &[4, 0x3300]));
        assert_eq!((root(&l, SOM_TRACE_LEVEL), root(&l, SOM_ASSERT_LEVEL), root(&l, SOM_WARN_LEVEL)), (2, 1, 1));
        // A kept assertion is noted once SOM_AssertLevel is above 0.
        ok(call(&l, SOM_SET_OUT_CHAR, &[0x0063_0000]));
        let r = call(&l, SOM_ASSERT, &[1, 20019, file, 9, put(&l, 0x3400, "x > 0")]);
        let ApiResult::CallChain(ref chain) = r else { panic!("{r:?}") };
        let text: String = chain.steps.iter().map(|s| match s {
            CallStep::Guest { args, .. } => args[0] as u8 as char,
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(text, "Assertion passed: x > 0\n");
    }

    /// A `somStaticClassInfo` in guest memory at `at`, layout 3: the class
    /// named `name` with `parents` (somIds at `ids`), its ClassData at
    /// `cds`, CClassData at `ccds`, the given tables (address, count) and
    /// class init function.
    #[allow(clippy::too_many_arguments)]
    fn put_sci(l: &Loader, at: u32, name_id: u32, parents: &[u32], ids: u32, size: u32, cds: u32, ccds: u32,
               tables: [(u32, u32); 6], nit_base: u32, cif: u32, meta_id: u32) -> u32 {
        // tables: smt, omt, nit, pmt, vft, imt.
        for (i, &p) in parents.iter().enumerate() { l.guest_write::<u32>(ids + 4 * i as u32, p).unwrap(); }
        let mut w = [0u32; 41];
        w[0] = 3;
        (w[1], w[2], w[3], w[4], w[5]) = (tables[0].1, tables[1].1, tables[2].1, tables[3].1, tables[4].1);
        (w[6], w[7], w[8], w[10]) = (1, 2, size, parents.len() as u32);
        (w[11], w[12], w[14], w[15], w[16]) = (name_id, meta_id, ids, cds, ccds);
        (w[17], w[18], w[19], w[20], w[21], w[22], w[23]) = (tables[0].0, tables[1].0, nit_base, tables[2].0, tables[3].0, tables[4].0, cif);
        (w[31], w[32]) = (tables[5].1, tables[5].0);
        for (i, v) in w.iter().enumerate() { l.guest_write::<u32>(at + 4 * i as u32, *v).unwrap(); }
        at
    }

    /// A somId of `s` stored at `cell` (the static tables hold `somId *`).
    fn id_cell(l: &Loader, cell: u32, text_at: u32, s: &str) -> u32 {
        let id = ok(call(l, SOM_ID_FROM_STRING, &[put(l, text_at, s)]));
        l.guest_write::<u32>(cell, id).unwrap();
        cell
    }

    /// somBuildClass from IBM's static class information (ADR-0073):
    /// static methods (tokens into ClassData), an override by descriptor,
    /// a non-internal data token, a procedure entry, CClassData, a
    /// subclass with an inherited implementation and a class init
    /// function; a second call gives the class already built.
    #[test]
    fn build_class_from_static_class_info() {
        let l = Loader::new_mock();
        l.som_init();
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        // Animal: talk, eat; somInit overridden; data field at offset 4.
        let animal_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3000, "Animal")]));
        let (cds, ccds) = (0x5000, 0x5100);
        let smt = 0x5200;
        for (i, (name, proc, slot)) in [("talk", 0x7000u32, cds + 4), ("eat", 0x7100, cds + 8)].iter().enumerate() {
            let e = smt + 24 * i as u32;
            let cell = id_cell(&l, 0x5800 + 4 * i as u32, 0x3100 + 0x20 * i as u32, name);
            for (k, v) in [*slot, cell, 0, *proc, 0, 0].iter().enumerate() { l.guest_write::<u32>(e + 4 * k as u32, *v).unwrap(); }
        }
        let omt = 0x5300;
        l.guest_write::<u32>(omt, id_cell(&l, 0x5810, 0x3200, "SOMObject::somDumpSelfInt")).unwrap();
        l.guest_write::<u32>(omt.wrapping_add(4), 0x7200).unwrap();
        let nit = 0x5400;
        l.guest_write::<u32>(nit, cds + 12).unwrap();
        l.guest_write::<u32>(nit.wrapping_add(4), 0x6004).unwrap();
        let pmt = 0x5500;
        l.guest_write::<u32>(pmt, cds + 16).unwrap();
        l.guest_write::<u32>(pmt.wrapping_add(4), 0x7300).unwrap();
        let sci = put_sci(&l, 0x4000, animal_id, &[], 0x5900, 8, cds, ccds,
                          [(smt, 2), (omt, 1), (nit, 1), (pmt, 1), (0, 0), (0, 0)], 0x6000, 0, 0);
        let animal = ok(call(&l, SOM_BUILD_CLASS, &[0, sci, 1, 2]));
        assert_ne!(animal, 0);
        assert_eq!(word(cds), animal, "ClassData.classObject");
        assert_eq!(ok(call(&l, 3342, &[animal])), cds, "somGetClassData: its ClassData (round nine W5)");
        let (talk, eat) = (word(cds + 4), word(cds + 8));
        assert!(talk != 0 && eat != 0 && talk != eat);
        assert_eq!(word(cds + 16), 0x7300, "the procedure entry");
        assert_eq!(ok(call(&l, SOM_BUILD_CLASS, &[0, sci, 1, 2])), animal, "built once");
        assert_eq!(l.read_guest_string(ok(call(&l, 3302, &[animal]))), "Animal");
        assert_eq!(ok(call(&l, 3317, &[animal, 1, 2])), 1, "its version");
        // An instance: its methods, the override, the data field.
        let obj = finish(&l, call(&l, 3300, &[animal]));
        assert_ne!(obj, 0);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, talk])), 0x7000);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[obj, TOKEN_SOM_DUMP_SELF_INT])), 0x7200, "overridden");
        let part = ok(call(&l, SOM_DATA_RESOLVE, &[obj, animal]));
        assert_eq!(ok(call(&l, SOM_DATA_RESOLVE, &[obj, word(cds + 12)])), part + 4, "the field");
        // CClassData: parentMtab (own table, then SOMObject's), data token.
        let pm = word(ccds);
        let o = l.shared.som.lock_or_recover().som_object;
        let mtab_of = |c: u32| l.shared.som.lock_or_recover().classes[&c].mtab;
        assert_eq!((word(pm), word(pm + 8)), (mtab_of(animal), animal));
        assert_eq!(word(word(pm + 4)), mtab_of(o));
        assert_eq!(word(ccds + 4), animal, "instanceDataToken");

        // Dog(Animal): talk overridden by descriptor, eat overridden and
        // then given back Animal's through the inherited-method table; a
        // class init function is called with the class.
        let dog_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3300, "Dog")]));
        let (dcds, dccds) = (0x5a00, 0x5b00);
        let domt = 0x5c00;
        for (i, (name, proc)) in [("Animal::talk", 0x7400u32), ("eat", 0x7500)].iter().enumerate() {
            let cell = id_cell(&l, 0x5d00 + 4 * i as u32, 0x3400 + 0x20 * i as u32, name);
            l.guest_write::<u32>(domt + 8 * i as u32, cell).unwrap();
            l.guest_write::<u32>(domt + 8 * i as u32 + 4, *proc).unwrap();
        }
        let imt = 0x5e00;
        for (k, v) in [id_cell(&l, 0x5d10, 0x3500, "eat"), 1, 0].iter().enumerate() {
            l.guest_write::<u32>(imt + 4 * k as u32, *v).unwrap();
        }
        let dsci = put_sci(&l, 0x4400, dog_id, &[animal_id], 0x5f00, 0, dcds, dccds,
                           [(0, 0), (domt, 2), (0, 0), (0, 0), (0, 0), (imt, 1)], 0, 0x7600, 0);
        let r = call(&l, SOM_BUILD_CLASS, &[0, dsci, 1, 0]);
        let ApiResult::CallChain(ref chain) = r else { panic!("{r:?}") };
        let dog = word(dcds);
        assert!(matches!(chain.steps.front(), Some(CallStep::Guest { proc_addr: 0x7600, args, .. }) if args[0] == dog));
        assert_eq!(finish(&l, r), dog);
        let rex = finish(&l, call(&l, 3300, &[dog]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[rex, talk])), 0x7400, "Dog's talk");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[rex, eat])), 0x7100, "Animal's eat, inherited");
        assert_eq!(ok(call(&l, SOM_PARENT_NUM_RESOLVE, &[word(dccds), 1, talk])), 0x7000, "the parent's talk");
        assert_eq!(ok(call(&l, 3206, &[rex, animal])), 1, "somIsA Animal");
    }

    /// somLocateClassFile reads the class's `dllname` modifier from the
    /// Interface Repository (SOM Programming Reference; ADR-0145
    /// addendum): its `lookup_modifier(repo, ev, "::Name", "dllname")`;
    /// the value is the file, NULL (or "") leaves the class's name.
    #[test]
    fn locate_class_file_reads_dllname_from_the_repository() {
        use super::super::pm_hook::ChainEnd;
        let l = Loader::new_mock();
        l.som_init();
        let (som_object, som_class, mgr) = {
            let rt = l.shared.som.lock_or_recover();
            (rt.som_object, rt.som_class, rt.mgr)
        };
        let zoo = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3000, "Zoo::Animal")]));
        let name = |r: u32| l.read_guest_string(r);
        // No repository: the class's name.
        assert_eq!(name(ok(call(&l, 3404, &[mgr, zoo, 0, 0]))), "Zoo::Animal");
        // One set: its lookup_modifier is asked.
        let repo_class = new_class(&l, som_class, "Repository", &[som_object], 4, &[("lookup_modifier", 0x8800)]);
        let repo = finish(&l, call(&l, 3300, &[repo_class]));
        ok(call(&l, 3414, &[mgr, repo]));
        let ask = |answer: u32| {
            let ApiResult::CallChain(mut c) = call(&l, 3404, &[mgr, zoo, 0, 0]) else { panic!("a chain") };
            let Some(CallStep::Guest { proc_addr: 0x8800, args, .. }) = c.steps.pop_front() else { panic!("lookup_modifier") };
            assert_eq!(args[0], repo);
            assert_eq!((name(args[2]), name(args[3])), ("::Zoo::Animal".to_string(), "dllname".to_string()));
            c.returned(answer, false);
            match l.finish_chain(&c) { ChainEnd::Return(v) => v, other => panic!("{other:?}") }
        };
        let value = l.som_string("zoo.dll");
        assert_eq!(ask(value), value, "the dllname");
        assert_eq!(name(ask(0)), "Zoo::Animal", "none: the class's name");
        assert_eq!(name(ask(l.som_string(""))), "Zoo::Animal", "an empty value: the class's name");
        ok(call(&l, 3414, &[mgr, 0]));
    }

    /// somBuildClass's general method table (layout 3): a nonstatic
    /// method has a token but is not overridden, and a descendant adding
    /// one of its name reintroduces it (SOM Programming Guide); a dynamic
    /// method is found by name only, with no token.
    #[test]
    fn build_class_nonstatic_and_dynamic_methods() {
        let l = Loader::new_mock();
        l.som_init();
        let word = |at: u32| l.guest_read::<u32>(at).unwrap();
        // somMethods_t entries: type, classData, methodId, descriptor,
        // method, redispatch stub, apply stub.
        let put_mt = |at: u32, entries: &[(u32, u32, u32, u32)]| {
            for (i, &(kind, slot, cell, proc)) in entries.iter().enumerate() {
                for (k, v) in [kind, slot, cell, 0, proc, 0, 0].iter().enumerate() {
                    l.guest_write::<u32>(at + 28 * i as u32 + 4 * k as u32, *v).unwrap();
                }
            }
        };
        let with_mt = |sci: u32, mt: u32, n: u32| {
            l.guest_write::<u32>(sci + 4 * SCI_NUM_METHODS, n).unwrap();
            l.guest_write::<u32>(sci + 4 * SCI_MT, mt).unwrap();
        };
        let none = [(0, 0); 6];
        // Base: walk (nonstatic), sing (dynamic), run (static).
        let base_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3000, "Base")]));
        let cds = 0x5000;
        put_mt(0x5200, &[(SCI_MT_NONSTATIC, cds + 4, id_cell(&l, 0x5800, 0x3100, "walk"), 0x7000),
                         (SCI_MT_DYNAMIC, cds + 8, id_cell(&l, 0x5804, 0x3120, "sing"), 0x7100),
                         (SCI_MT_STATIC, cds + 12, id_cell(&l, 0x5808, 0x3140, "run"), 0x7200)]);
        let sci = put_sci(&l, 0x4000, base_id, &[], 0x5900, 0, cds, 0x5100, none, 0, 0, 0);
        with_mt(sci, 0x5200, 3);
        let base = ok(call(&l, SOM_BUILD_CLASS, &[u32::MAX, sci, 1, 0]));
        let (walk, run) = (word(cds + 4), word(cds + 12));
        assert!(walk != 0 && run != 0 && walk != run);
        assert_eq!(word(cds + 8), 0, "a dynamic method has no token");
        assert!(l.shared.som.lock_or_recover().nonstatic.contains(&walk));
        assert_eq!(l.shared.som.lock_or_recover().dynamic_method(base, "sing").map(|m| m.proc), Some(0x7100));
        let b = finish(&l, call(&l, 3300, &[base]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[b, walk])), 0x7000);

        // Kid(Base) overrides walk and run: run is, walk is not.
        let kid_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3300, "Kid")]));
        let omt = 0x5c00;
        for (i, (name, proc)) in [("walk", 0x7400u32), ("run", 0x7500)].iter().enumerate() {
            l.guest_write::<u32>(omt + 8 * i as u32, id_cell(&l, 0x5d00 + 4 * i as u32, 0x3400 + 0x20 * i as u32, name)).unwrap();
            l.guest_write::<u32>(omt + 8 * i as u32 + 4, *proc).unwrap();
        }
        let ksci = put_sci(&l, 0x4400, kid_id, &[base_id], 0x5f00, 0, 0x5a00, 0x5b00,
                           [(0, 0), (omt, 2), (0, 0), (0, 0), (0, 0), (0, 0)], 0, 0, 0);
        let kid = ok(call(&l, SOM_BUILD_CLASS, &[u32::MAX, ksci, 1, 0]));
        let k = finish(&l, call(&l, 3300, &[kid]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[k, run])), 0x7500, "a static method is overridden");
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[k, walk])), 0x7000, "a nonstatic one is not");
        // An override by token is refused too.
        let tsci = put_sci(&l, 0x4800, ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3600, "Tok")])), &[base_id], 0x6100, 0,
                           0x6200, 0x6300, none, 0, 0, 0);
        // Action 6's methodId field points to the token.
        l.guest_write::<u32>(0x6500, walk).unwrap();
        put_mt(0x6400, &[(SCI_MT_TOKEN_OVERRIDE, 0, 0x6500, 0x7600)]);
        with_mt(tsci, 0x6400, 1);
        let tok = ok(call(&l, SOM_BUILD_CLASS, &[u32::MAX, tsci, 1, 0]));
        let t = finish(&l, call(&l, 3300, &[tok]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[t, walk])), 0x7000, "not overridden by token");

        // Heir(Base) reintroduces walk: a token of its own, found by name;
        // Base's walk, by its token, stays Base's.
        let heir_id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3700, "Heir")]));
        let hcds = 0x6600;
        put_mt(0x6700, &[(SCI_MT_STATIC, hcds + 4, id_cell(&l, 0x6800, 0x3720, "walk"), 0x7700)]);
        let hsci = put_sci(&l, 0x4c00, heir_id, &[base_id], 0x6900, 0, hcds, 0x6a00, none, 0, 0, 0);
        with_mt(hsci, 0x6700, 1);
        let heir = ok(call(&l, SOM_BUILD_CLASS, &[u32::MAX, hsci, 1, 0]));
        let own = word(hcds + 4);
        assert!(own != 0 && own != walk, "a new token");
        let h = finish(&l, call(&l, 3300, &[heir]));
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[h, own])), 0x7700);
        assert_eq!(ok(call(&l, SOM_RESOLVE, &[h, walk])), 0x7000, "Base's walk through Base's interface");
        assert_eq!(l.shared.som.lock_or_recover().token_of(heir, "walk"), Some(own), "by name: the reintroduced one");
    }

    /// somBuildClass refuses what it cannot build: an unknown layout, a
    /// missing parent or metaclass (SOMERROR_BadArgument / NoParentClass /
    /// NoMetaClass, fatal).
    #[test]
    fn build_class_errors() {
        let l = Loader::new_mock();
        l.som_init();
        let id = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3000, "Lost")]));
        let missing = ok(call(&l, SOM_ID_FROM_STRING, &[put(&l, 0x3100, "NoSuchParent")]));
        let none = [(0, 0); 6];
        let sci = put_sci(&l, 0x4000, id, &[missing], 0x5900, 0, 0x5000, 0, none, 0, 0, 0);
        assert!(matches!(call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]), ApiResult::ExitProcess(SOMERROR_NO_PARENT_CLASS)));
        let sci = put_sci(&l, 0x4000, id, &[], 0x5900, 0, 0x5000, 0, none, 0, 0, missing);
        assert!(matches!(call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]), ApiResult::ExitProcess(SOMERROR_NO_META_CLASS)));
        l.guest_write::<u32>(0x4000, 99).unwrap();
        assert!(matches!(call(&l, SOM_BUILD_CLASS, &[0, 0x4000, 0, 0]), ApiResult::ExitProcess(SOMERROR_BAD_ARGUMENT)));
        assert!(matches!(call(&l, SOM_BUILD_CLASS, &[0, 0, 0, 0]), ApiResult::ExitProcess(SOMERROR_BAD_ARGUMENT)));
        // More instance data than somInitClass takes; the most it takes.
        let sci = put_sci(&l, 0x4000, id, &[], 0x5900, MAX_INSTANCE_DATA + 1, 0x5000, 0, none, 0, 0, 0);
        assert!(matches!(call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]), ApiResult::ExitProcess(SOMERROR_BAD_ARGUMENT)));
        assert_eq!(l.guest_read::<u32>(0x5000), Some(0), "no class made");
        put_sci(&l, 0x4000, id, &[], 0x5900, MAX_INSTANCE_DATA, 0x5000, 0, none, 0, 0, 0);
        assert_eq!(l.sci_data_size(0x4000), Some(MAX_INSTANCE_DATA));
        // Huge counts are capped, not trusted: no read past the tables.
        let sci = put_sci(&l, 0x4000, id, &[], 0x5900, 0, 0x5000, 0, [(0x0FFF_FFF0, u32::MAX); 6], 0, 0, 0);
        let r = call(&l, SOM_BUILD_CLASS, &[0, sci, 0, 0]);
        assert!(matches!(r, ApiResult::Normal(c) if c != 0), "{r:?}");
    }

    /// somGetParents and _get_somInstanceDataOffsets fill the caller's
    /// sequence (the hidden first argument) and return it;
    /// somGetRelatedClasses is NULL for a class no class file made.
    #[test]
    fn sequences_by_value_and_related_classes() {
        let l = Loader::new_mock();
        l.som_init();
        let (som_object, som_class) = (root(&l, SOM_OBJECT_CLASS_DATA), root(&l, SOM_CLASS_CLASS_DATA));
        let a = new_class(&l, som_class, "SeqA", &[som_object], 4, &[]);
        let b = new_class(&l, som_class, "SeqB", &[som_object], 8, &[]);
        let both = new_class(&l, som_class, "SeqAB", &[a, b], 4, &[]);
        let seq = 0x0020_0000;
        assert_eq!(ok(call(&l, 3338, &[seq, both])), seq);
        let read = |at: u32| l.guest_read::<u32>(at).unwrap();
        assert_eq!((read(seq), read(seq + 4)), (2, 2));
        assert_eq!((read(read(seq + 8)), read(read(seq + 8) + 4)), (a, b), "left to right");
        assert_eq!(ok(call(&l, 3338, &[seq, som_object])), seq);
        assert_eq!((read(seq + 4), read(seq + 8)), (0, 0), "SOMObject: none, no buffer");
        assert_eq!(ok(call(&l, 3339, &[seq, both])), seq);
        let n = read(seq + 4);
        let last = read(seq + 8) + 8 * (n - 1);
        assert!(n >= 3, "SOMObject, the parents and the class itself: {n}");
        assert_eq!(read(last), both, "the class's own data last");
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        assert_eq!(ok(call(&l, 3409, &[mgr, a])), 0);
    }

    /// ADR-0213 stage 5d: a WE program's pointer into the reservation
    /// area reaches the kernel as a stand-in, which every access follows
    /// to the program's own address; a word read there that points into
    /// the area becomes one, and is written back as the address.
    #[test]
    fn the_kernel_follows_a_stand_in_into_the_area() {
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let wide = |off: u64| GuestPtr::wide(va + off);
        let at = l.alias_lower(va).expect("a stand-in");
        assert!(l.guest_read::<u32>(at).is_none(), "a stand-in is no memory");
        // A string, and words: 8 bytes each, far past the stand-in's step.
        l.write_bytes_at(wide(0x10), b"FarName\0").unwrap();
        assert_eq!(l.som_name(at + 0x10).as_deref(), Some("FarName"));
        l.write_at::<u64>(wide(8 * 100), 0x1234).unwrap();
        assert_eq!(l.som_word_at(at, 100), Some(0x1234));
        l.set_som_word_at(at, 101, 0x5678).unwrap();
        assert_eq!(l.read_at::<u64>(wide(8 * 101)), Some(0x5678));
        // A pointer into the area: the address in memory, its stand-in in
        // the kernel, the same one each time.
        l.write_at::<u64>(wide(0), va + 0x2000).unwrap();
        let other = l.som_word(at).expect("readable");
        assert_eq!(l.alias_address(other), Some(va + 0x2000));
        assert_eq!(l.som_word(at), Some(other));
        l.set_som_word_at(at, 1, other).unwrap();
        assert_eq!(l.read_at::<u64>(wide(8)), Some(va + 0x2000));
        // An object longer than a stand-in's step, placed in the area:
        // an address counted from it is counted in the object.
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let big = new_class(&l, som_class, "FarBig", &[som_object], 1024, &[]);
        l.write_bytes_at(wide(0x1000), &[0xEE; 0x500]).unwrap();
        let place = l.alias_lower(va + 0x1000).unwrap();
        let obj = ok(call(&l, 3329, &[big, place]));
        assert_eq!(l.alias_address(obj), Some(va + 0x1000), "where it was put");
        assert_eq!(l.alias_lower(va + 0x1000), Some(obj), "its stand-in from then on");
        assert_eq!(l.alias_address(obj + 0x300), Some(va + 0x1300));
        assert_eq!(l.read_bytes_at(wide(0x1008), 1024), Some(vec![0u8; 1024]), "zeroed");
        assert_ne!(l.read_at::<u64>(wide(0x1000)), Some(0), "its method table");
        assert_eq!(ok(call(&l, SOM_IS_OBJ, &[obj])), 1);
        assert_eq!(l.som_class_of(obj), Some(big));
    }

    /// Round forty-six: a SOM call's stand-ins go with the call, but
    /// those its tables keep, which go when the tables let go of them.
    #[test]
    fn a_calls_stand_ins_go_but_what_the_tables_keep() {
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let area = || {
            let mut va = 0u64;
            assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
            va
        };
        let made = || l.shared.we_aliases.lock_or_recover().made();
        let va = area();
        // As `we_api_call` makes a call: its stand-ins until its end.
        let during = |f: &dyn Fn() -> u32| { let kept = l.call_stand_ins(); let _k = kept.enter(); f() };
        let far = |off: u64| l.alias_lower(va + off).expect("a stand-in");
        let (som_class, som_object) = (root(&l, SOM_CLASS_CLASS_DATA), root(&l, SOM_OBJECT_CLASS_DATA));
        ok(call(&l, SOM_ENVIRONMENT_NEW, &[]));
        let small = new_class(&l, som_class, "FarSmall", &[som_object], 16, &[]);
        let big = new_class(&l, som_class, "FarBigger", &[som_object], 1024, &[]);
        assert_eq!(during(&|| ok(call(&l, SOM_IS_OBJ, &[far(0x100)]))), 0);
        assert_eq!(made(), 0, "only asked about");
        // An object: kept, then known by the longer run a bigger class
        // needs there, the shorter one gone.
        let first = during(&|| ok(call(&l, 3329, &[small, far(0x1000)])));
        assert_eq!((made(), l.alias_address(first)), (1, Some(va + 0x1000)));
        let obj = during(&|| ok(call(&l, 3329, &[big, far(0x1000)])));
        assert_eq!((l.alias_address(first), l.alias_address(obj + 0x300)), (None, Some(va + 0x1300)));
        assert!(!l.shared.som.lock_or_recover().instances.contains(&first), "one object, one word");
        assert_eq!(during(&|| ok(call(&l, SOM_IS_OBJ, &[far(0x1000)]))), 1, "found again");
        let one_object = made();
        // A class's ClassData, let go of with the class.
        during(&|| { l.shared.som.lock_or_recover().classes.get_mut(&small).unwrap().class_data = far(0x200); 0 });
        assert_eq!(made(), one_object + 1);
        l.som_free_classes(&[small]);
        assert_eq!(made(), one_object);
        // A somVaBuf the program placed.
        let vb = during(&|| l.som_va_buf_create(far(0x300), 64));
        assert_eq!((l.alias_address(vb), made()), (Some(va + 0x300), one_object + 1));
        during(&|| l.som_va_buf_destroy(far(0x300)));
        assert_eq!(made(), one_object);
        // An object whose class is given its block back, not freed.
        let other = during(&|| ok(call(&l, 3329, &[big, far(0x2000)])));
        assert!(made() > one_object && l.alias_address(other).is_some());
        during(&|| ok(call(&l, 3327, &[big, far(0x2000)])));
        assert_eq!(made(), one_object);
        // A class's ClassData replaced.
        during(&|| ok(call(&l, 3341, &[big, far(0x500)])));
        during(&|| ok(call(&l, 3341, &[big, far(0x600)])));
        assert_eq!(made(), one_object + 1, "the one it has now");
        during(&|| ok(call(&l, 3341, &[big, 0])));
        assert_eq!(made(), one_object);
        // The interface repository, replaced, and freed.
        let mgr = root(&l, SOM_CLASS_MGR_OBJECT);
        during(&|| ok(call(&l, 3414, &[mgr, far(0x400)])));
        assert_eq!(made(), one_object + 1);
        during(&|| ok(call(&l, 3414, &[mgr, 0])));
        assert_eq!(made(), one_object);
        let repository = during(&|| ok(call(&l, 3329, &[big, far(0x3000)])));
        during(&|| ok(call(&l, 3414, &[mgr, far(0x3000)])));
        during(&|| l.som_free_done(repository));
        assert_eq!((made(), l.shared.som.lock_or_recover().interface_repository), (one_object, 0));
        // Freed with its memory: no table still has its word, which may
        // now stand for another address.
        assert_eq!(l.ext_free_mem(l.ext_offset(va).unwrap()), NO_ERROR);
        assert_eq!(made(), 0);
        assert!(!l.shared.som.lock_or_recover().instances.contains(&obj));
    }

    /// The calls a SOM call makes into the program go on as the call: its
    /// stand-ins last until the last chain ends, or is left.
    #[test]
    fn a_chains_stand_ins_last_as_long_as_it_does() {
        use super::super::pm_hook::{CallChain, ChainEnd, ChainThen};
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        let kept = l.call_stand_ins();
        let word = { let _k = kept.enter(); l.alias_lower(va).unwrap() };
        let mut chain = CallChain::new(0, Vec::new(), false, ChainThen::ReturnRaised(word));
        chain.stand_ins = Some(kept);
        // The object freed meanwhile, by a method the chain called: the
        // word stays the chain's.
        l.release_object_stand_ins(word);
        let again = l.alias_lower(va).unwrap();
        assert_ne!(again, word);
        assert_eq!(l.finish_chain(&chain), ChainEnd::Return(word));
        assert_eq!(l.we_raise(word), va, "still there for the result");
        drop(chain);
        assert_eq!((l.alias_address(word), l.alias_address(again)), (None, Some(va)));
    }

    /// A string the program's `somLocateClassFile` or
    /// `SOMClassInitFuncName` returns may lie in the reservation area
    /// (round thirty-seven): the kernel goes on with its stand-in, not
    /// with the address's low half.
    #[test]
    fn a_routines_result_in_the_area_is_followed() {
        use crate::loader::constants::{NO_ERROR, PAG_COMMIT, PAG_READ, PAG_WRITE};
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { va = v; true }), NO_ERROR);
        l.write_bytes_at(GuestPtr::wide(va + 0x40), b"LOCATED.DLL\0").unwrap();
        let mut chain = CallChain::new(0, Vec::new(), false, ChainThen::ReturnLast);
        chain.returned_wide(va + 0x40, l.we_narrow(va + 0x40), false);
        assert_eq!(l.som_name(l.som_last(&chain)).as_deref(), Some("LOCATED.DLL"));
        // One below 4 GB, and none, are as they are.
        chain.returned_wide(0x9000, 0x9000, false);
        assert_eq!(l.som_last(&chain), 0x9000);
        chain.returned_wide(0, 0, false);
        assert_eq!(l.som_last(&chain), 0);
    }
}
