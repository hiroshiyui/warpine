/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * som.h - SOM for C programs built with GCC or clang (ADR-0122)
 *
 * Written for Warpine from IBM's public SOM documentation (the System
 * Object Model Programming Reference and Guide; the root classes' release
 * orders as ADR-0072 records them); nothing is copied from IBM's headers.
 * It declares the kernel (somapi.h), the binding macros and Warpine's
 * initializer protocol (somcdev.h), and the root classes SOMObject,
 * SOMClass and SOMClassMgr: their ClassData (tokens in IBM's release
 * order), method types and the _method( obj, ... ) macros.
 */
#ifndef WARPINE_SOM_H
#define WARPINE_SOM_H

#include <somapi.h>
/* SOM sources expect som.h to bring in the string functions. */
#include <string.h>

/* ---- IDL sequences: sequence(T) is a struct of _maximum, _length and a
 * buffer of T. ---- */
#define sequence( type ) _IDL_SEQUENCE_##type
#define SOM_SEQUENCE_OF( type ) \
    typedef struct { unsigned long _maximum; unsigned long _length; type *_buffer; } _IDL_SEQUENCE_##type

/* ---- The root classes' ClassData (tokens in IBM's release order, ADR-0072)
 * and the class manager ---- */
struct SOMObjectClassDataStructure {
    SOMClass *classObject;
    somMToken somInit, somUninit, somFree, somDefaultVCopyInit, somGetClassName,
              somGetClass, somIsA, somRespondsTo, somIsInstanceOf, somGetSize,
              somDumpSelf, somDumpSelfInt, somPrintSelf, somDefaultConstVCopyInit,
              somDispatchV, somDispatchL, somDispatchA, somDispatchD, somDispatch,
              somClassDispatch, somCastObj, somResetObj, somDefaultInit,
              somDestruct, somPrivate1, somPrivate2, somDefaultCopyInit,
              somDefaultConstCopyInit, somDefaultAssign, somDefaultConstAssign,
              somDefaultVAssign, somDefaultConstVAssign;
};
#define SOMObjectClassData WRP_SOM_DATA( struct SOMObjectClassDataStructure, 14 )

struct SOMClassClassDataStructure {
    SOMClass *classObject;
    somMToken somNew, somRenew, somInitClass, somClassReady, somGetName,
              somGetParent, somDescendedFrom, somCheckVersion, somFindMethod,
              somFindMethodOk, somSupportsMethod, somGetNumMethods,
              somGetInstanceSize, somGetInstanceOffset, somGetInstancePartSize,
              somGetMethodIndex, somGetNumStaticMethods, somGetPClsMtab,
              somGetClassMtab, somAddStaticMethod, somOverrideSMethod,
              somAddDynamicMethod, somcPrivate0, somGetApplyStub, somFindSMethod,
              somFindSMethodOk, somGetMethodDescriptor, somGetNthMethodInfo,
              somSetClassData, somGetClassData, somNewNoInit, somRenewNoInit,
              somGetInstanceToken, somGetMemberToken, somcPrivate1,
              somGetMethodData, somOverrideMtab, somGetMethodToken, somGetParents,
              somGetPClsMtabs, somInitMIClass, somGetVersionNumbers,
              somLookupMethod, _get_somInstanceDataOffsets, somRenewNoZero,
              somRenewNoInitNoZero, somAllocate, somDeallocate, somGetRdStub,
              somGetNthMethodData, somcPrivate2, somcPrivate3,
              _get_somDirectInitClasses, somcPrivate5, somcPrivate6, somcPrivate7,
              somcPrivate8, somcPrivate9, somcPrivate10, somcPrivate11,
              somcPrivate12, somDefinedMethod, somcPrivate13, somcPrivate14,
              somcPrivate15, somcPrivate16, somcPrivate17, somcPrivate18,
              somcPrivate19, somcPrivate20, _get_somDataAlignment, somcPrivate21,
              somcPrivate22, somcPrivate23, somcPrivate24, somcPrivate25;
};
#define SOMClassClassData WRP_SOM_DATA( struct SOMClassClassDataStructure, 3 )

struct SOMClassMgrClassDataStructure {
    SOMClass *classObject;
    somMToken somFindClsInFile, somFindClass, somClassFromId, somRegisterClass,
              somUnregisterClass, somLocateClassFile, somLoadClassFile,
              somUnloadClassFile, somGetInitFunction, somMergeInto,
              somGetRelatedClasses, somSubstituteClass,
              _get_somInterfaceRepository, _set_somInterfaceRepository,
              _get_somRegisteredClasses, somBeginPersistentClasses,
              somEndPersistentClasses, somcmPrivate1, somcmPrivate2,
              somRegisterClassLibrary, somJoinAffinityGroup,
              somUnregisterClassLibrary;
};
#define SOMClassMgrClassData WRP_SOM_DATA( struct SOMClassMgrClassDataStructure, 6 )

/* <Class>CClassData: parentMtab, then the instance-data token. */
struct SOMObjectCClassDataStructure   { somMethodTabs parentMtab; somDToken instanceDataToken; };
struct SOMClassCClassDataStructure    { somMethodTabs parentMtab; somDToken instanceDataToken; };
struct SOMClassMgrCClassDataStructure { somMethodTabs parentMtab; somDToken instanceDataToken; };
#define SOMClassCClassData    WRP_SOM_DATA( struct SOMClassCClassDataStructure, 2 )
#define SOMClassMgrCClassData WRP_SOM_DATA( struct SOMClassMgrCClassDataStructure, 5 )
#define SOMObjectCClassData   WRP_SOM_DATA( struct SOMObjectCClassDataStructure, 13 )

/* SOMObject */
typedef void      SOMLINK somTP_SOMObject_somInit( SOMObject * );
typedef void      SOMLINK somTP_SOMObject_somUninit( SOMObject * );
typedef void      SOMLINK somTP_SOMObject_somFree( SOMObject * );
typedef SOMClass *SOMLINK somTP_SOMObject_somGetClass( SOMObject * );
typedef zString   SOMLINK somTP_SOMObject_somGetClassName( SOMObject * );
typedef integer4  SOMLINK somTP_SOMObject_somGetSize( SOMObject * );
typedef int       SOMLINK somTP_SOMObject_somIsA( SOMObject *, SOMClass * );
typedef int       SOMLINK somTP_SOMObject_somIsInstanceOf( SOMObject *, SOMClass * );
typedef int       SOMLINK somTP_SOMObject_somRespondsTo( SOMObject *, somId );
typedef SOMObject *SOMLINK somTP_SOMObject_somPrintSelf( SOMObject * );
typedef void      SOMLINK somTP_SOMObject_somDumpSelf( SOMObject *, long );
typedef void      SOMLINK somTP_SOMObject_somDumpSelfInt( SOMObject *, long );
/* SOM 2.1 initializers and destructors; the control block is Warpine's
 * (somapi.h), 0 from somNew / somFree. */
typedef void      SOMLINK somTP_SOMObject_somDefaultInit( SOMObject *, somInitCtrl * );
typedef void      SOMLINK somTP_SOMObject_somDestruct( SOMObject *, octet, somDestructCtrl * );
typedef somTP_SOMObject_somInit         *somTD_SOMObject_somInit;
typedef somTP_SOMObject_somUninit       *somTD_SOMObject_somUninit;
typedef somTP_SOMObject_somFree         *somTD_SOMObject_somFree;
typedef somTP_SOMObject_somGetClass     *somTD_SOMObject_somGetClass;
typedef somTP_SOMObject_somGetClassName *somTD_SOMObject_somGetClassName;
typedef somTP_SOMObject_somGetSize      *somTD_SOMObject_somGetSize;
typedef somTP_SOMObject_somIsA          *somTD_SOMObject_somIsA;
typedef somTP_SOMObject_somIsInstanceOf *somTD_SOMObject_somIsInstanceOf;
typedef somTP_SOMObject_somRespondsTo   *somTD_SOMObject_somRespondsTo;
typedef somTP_SOMObject_somPrintSelf    *somTD_SOMObject_somPrintSelf;
typedef somTP_SOMObject_somDumpSelf     *somTD_SOMObject_somDumpSelf;
typedef somTP_SOMObject_somDumpSelfInt  *somTD_SOMObject_somDumpSelfInt;
typedef somTP_SOMObject_somDefaultInit  *somTD_SOMObject_somDefaultInit;
typedef somTP_SOMObject_somDestruct     *somTD_SOMObject_somDestruct;
/* The copy and assign initializers: without a control block, SOMObject's
 * copy the whole instance shallowly (Warpine's default, ADR-0122). */
typedef void       SOMLINK somTP_SOMObject_somDefaultCopyInit( SOMObject *, somInitCtrl *, SOMObject * );
typedef SOMObject *SOMLINK somTP_SOMObject_somDefaultAssign( SOMObject *, somAssignCtrl *, SOMObject * );
typedef somTP_SOMObject_somDefaultCopyInit *somTD_SOMObject_somDefaultCopyInit;
typedef somTP_SOMObject_somDefaultAssign   *somTD_SOMObject_somDefaultAssign;
/* somCastObj: the object answers as an ancestor until somResetObj. */
typedef boolean    SOMLINK somTP_SOMObject_somCastObj( SOMObject *, SOMClass * );
typedef boolean    SOMLINK somTP_SOMObject_somResetObj( SOMObject * );
typedef somTP_SOMObject_somCastObj  *somTD_SOMObject_somCastObj;
typedef somTP_SOMObject_somResetObj *somTD_SOMObject_somResetObj;
/* Dispatch method resolution (ADR-0126): the method named methodId, its
 * arguments in ap (the target object first), its result to retValue. The
 * somDispatchX forms call somDispatch; somDispatchD is guest code below
 * (a double comes back in the FPU, which Warpine's kernel cannot load). */
typedef boolean    SOMLINK somTP_SOMObject_somDispatch( SOMObject *, somToken *, somId, va_list );
typedef boolean    SOMLINK somTP_SOMObject_somClassDispatch( SOMObject *, SOMClass *, somToken *, somId, va_list );
typedef void       SOMLINK somTP_SOMObject_somDispatchV( SOMObject *, somId, somId, va_list );
typedef long       SOMLINK somTP_SOMObject_somDispatchL( SOMObject *, somId, somId, va_list );
typedef void      *SOMLINK somTP_SOMObject_somDispatchA( SOMObject *, somId, somId, va_list );
typedef double     SOMLINK somTP_SOMObject_somDispatchD( SOMObject *, somId, somId, va_list );
typedef somTP_SOMObject_somDispatch      *somTD_SOMObject_somDispatch;
typedef somTP_SOMObject_somClassDispatch *somTD_SOMObject_somClassDispatch;
typedef somTP_SOMObject_somDispatchV     *somTD_SOMObject_somDispatchV;
typedef somTP_SOMObject_somDispatchL     *somTD_SOMObject_somDispatchL;
typedef somTP_SOMObject_somDispatchA     *somTD_SOMObject_somDispatchA;
typedef somTP_SOMObject_somDispatchD     *somTD_SOMObject_somDispatchD;

#define _somInit( o )           SOM_Resolve( o, SOMObject, somInit )( (SOMObject *)(o) )
#define _somUninit( o )         SOM_Resolve( o, SOMObject, somUninit )( (SOMObject *)(o) )
#define _somFree( o )           SOM_Resolve( o, SOMObject, somFree )( (SOMObject *)(o) )
#define _somGetClass( o )       SOM_Resolve( o, SOMObject, somGetClass )( (SOMObject *)(o) )
#define _somGetClassName( o )   SOM_Resolve( o, SOMObject, somGetClassName )( (SOMObject *)(o) )
#define _somGetSize( o )        SOM_Resolve( o, SOMObject, somGetSize )( (SOMObject *)(o) )
#define _somIsA( o, c )         SOM_Resolve( o, SOMObject, somIsA )( (SOMObject *)(o), (c) )
#define _somIsInstanceOf( o, c ) SOM_Resolve( o, SOMObject, somIsInstanceOf )( (SOMObject *)(o), (c) )
#define _somRespondsTo( o, id ) SOM_Resolve( o, SOMObject, somRespondsTo )( (SOMObject *)(o), (id) )
#define _somPrintSelf( o )      SOM_Resolve( o, SOMObject, somPrintSelf )( (SOMObject *)(o) )
#define _somDumpSelf( o, l )    SOM_Resolve( o, SOMObject, somDumpSelf )( (SOMObject *)(o), (l) )
#define _somDumpSelfInt( o, l ) SOM_Resolve( o, SOMObject, somDumpSelfInt )( (SOMObject *)(o), (l) )
#define _somDefaultInit( o, c ) SOM_Resolve( o, SOMObject, somDefaultInit )( (SOMObject *)(o), (c) )
#define _somDestruct( o, f, c ) SOM_Resolve( o, SOMObject, somDestruct )( (SOMObject *)(o), (f), (c) )
#define _somCastObj( o, c )     SOM_Resolve( o, SOMObject, somCastObj )( (SOMObject *)(o), (SOMClass *)(c) )
#define _somResetObj( o )       SOM_Resolve( o, SOMObject, somResetObj )( (SOMObject *)(o) )
#define _somDefaultCopyInit( o, c, from ) \
    SOM_Resolve( o, SOMObject, somDefaultCopyInit )( (SOMObject *)(o), (c), (SOMObject *)(from) )
#define _somDefaultAssign( o, c, from ) \
    SOM_Resolve( o, SOMObject, somDefaultAssign )( (SOMObject *)(o), (c), (SOMObject *)(from) )
/* The long names of SOM 2.x C bindings. */
#define SOMObject_somInit( o )         _somInit( o )
#define SOMObject_somUninit( o )       _somUninit( o )
#define SOMObject_somFree( o )         _somFree( o )
#define SOMObject_somGetClass( o )     _somGetClass( o )
#define SOMObject_somGetClassName( o ) _somGetClassName( o )
#define SOMObject_somIsA( o, c )       _somIsA( o, c )
#define SOMObject_somPrintSelf( o )    _somPrintSelf( o )
#define SOMObject_somDumpSelf( o, l )  _somDumpSelf( o, l )
/* va_list forms, and the varargs forms (the target object and the
 * method's arguments after methodId). */
#define SOMObject_somDispatch( o, r, id, ap ) \
    SOM_Resolve( o, SOMObject, somDispatch )( (SOMObject *)(o), (somToken *)(r), (id), (ap) )
#define SOMObject_somClassDispatch( o, c, r, id, ap ) \
    SOM_Resolve( o, SOMObject, somClassDispatch )( (SOMObject *)(o), (SOMClass *)(c), (somToken *)(r), (id), (ap) )
#define SOMObject_somDispatchV( o, id, d, ap ) SOM_Resolve( o, SOMObject, somDispatchV )( (SOMObject *)(o), (id), (d), (ap) )
#define SOMObject_somDispatchL( o, id, d, ap ) SOM_Resolve( o, SOMObject, somDispatchL )( (SOMObject *)(o), (id), (d), (ap) )
#define SOMObject_somDispatchA( o, id, d, ap ) SOM_Resolve( o, SOMObject, somDispatchA )( (SOMObject *)(o), (id), (d), (ap) )

/* SOMClass */
typedef SOMObject *SOMLINK somTP_SOMClass_somNew( SOMClass * );
typedef SOMObject *SOMLINK somTP_SOMClass_somNewNoInit( SOMClass * );
typedef zString    SOMLINK somTP_SOMClass_somGetName( SOMClass * );
typedef SOMClass  *SOMLINK somTP_SOMClass_somGetParent( SOMClass * );
typedef integer4   SOMLINK somTP_SOMClass_somGetInstanceSize( SOMClass * );
typedef somDToken  SOMLINK somTP_SOMClass_somGetInstanceToken( SOMClass * );
typedef int        SOMLINK somTP_SOMClass_somDescendedFrom( SOMClass *, SOMClass * );
typedef void       SOMLINK somTP_SOMClass_somInitClass( SOMClass *, zString, SOMClass *, integer4,
                                                        integer4, integer4, integer4 );
typedef somMToken  SOMLINK somTP_SOMClass_somAddStaticMethod( SOMClass *, somId, somId,
                                                              somMethodProc *, somMethodProc *,
                                                              somMethodProc * );
typedef void       SOMLINK somTP_SOMClass_somOverrideSMethod( SOMClass *, somId, somMethodProc * );
/* A dynamic method (ADR-0126 addendum), found by name only; its apply
 * stub is the Reference's: stub(receiver, retValue, methodPtr, va_list). */
typedef void       SOMLINK somTP_SOMClass_somAddDynamicMethod( SOMClass *, somId, somId,
                                                               somMethodProc *, somMethodProc * );
typedef void       SOMLINK somTP_SOMClass_somClassReady( SOMClass * );
typedef void       SOMLINK somTP_SOMClass_somDeallocate( SOMClass *, string );
typedef boolean    SOMLINK somTP_SOMClass_somCheckVersion( SOMClass *, long, long );
/* Objects in the caller's memory, and introspection. */
typedef SOMObject *SOMLINK somTP_SOMClass_somRenew( SOMClass *, somToken );
typedef somDToken  SOMLINK somTP_SOMClass_somGetMemberToken( SOMClass *, long, somDToken );
typedef long       SOMLINK somTP_SOMClass_somGetMethodIndex( SOMClass *, somId );
typedef somId      SOMLINK somTP_SOMClass_somGetNthMethodInfo( SOMClass *, long, somId * );
typedef boolean    SOMLINK somTP_SOMClass_somGetMethodData( SOMClass *, somId, somMethodData * );
typedef boolean    SOMLINK somTP_SOMClass_somGetNthMethodData( SOMClass *, long, somMethodData * );
/* The class's pointer to its <className>ClassData structure (IBM's OS/2 2.0
 * Toolkit SOMCLS.H; round nine W5). */
typedef void       SOMLINK somTP_SOMClass_somSetClassData( SOMClass *, somClassDataStructure * );
typedef somClassDataStructure * SOMLINK somTP_SOMClass_somGetClassData( SOMClass * );
typedef void       SOMLINK somTP_SOMClass_somInitMIClass( SOMClass *, long, zString, SOMClassSequence, long, long,
                                                          long, long, long );
typedef somTP_SOMClass_somNew              *somTD_SOMClass_somNew;
typedef somTP_SOMClass_somNewNoInit        *somTD_SOMClass_somNewNoInit;
typedef somTP_SOMClass_somGetName          *somTD_SOMClass_somGetName;
typedef somTP_SOMClass_somGetParent        *somTD_SOMClass_somGetParent;
typedef somTP_SOMClass_somGetInstanceSize  *somTD_SOMClass_somGetInstanceSize;
typedef somTP_SOMClass_somGetInstanceToken *somTD_SOMClass_somGetInstanceToken;
typedef somTP_SOMClass_somDescendedFrom    *somTD_SOMClass_somDescendedFrom;
typedef somTP_SOMClass_somInitClass        *somTD_SOMClass_somInitClass;
typedef somTP_SOMClass_somAddStaticMethod  *somTD_SOMClass_somAddStaticMethod;
typedef somTP_SOMClass_somOverrideSMethod  *somTD_SOMClass_somOverrideSMethod;
typedef somTP_SOMClass_somAddDynamicMethod *somTD_SOMClass_somAddDynamicMethod;
/* Name-lookup resolution: somFindMethod(Ok) load *m and return TRUE for a
 * static method, FALSE for a dynamic one (or none: *m NULL). */
typedef boolean    SOMLINK somTP_SOMClass_somFindMethod( SOMClass *, somId, somMethodPtr * );
typedef boolean    SOMLINK somTP_SOMClass_somFindMethodOk( SOMClass *, somId, somMethodPtr * );
typedef somTP_SOMClass_somFindMethod   *somTD_SOMClass_somFindMethod;
typedef somTP_SOMClass_somFindMethodOk *somTD_SOMClass_somFindMethodOk;
typedef somTP_SOMClass_somClassReady       *somTD_SOMClass_somClassReady;
typedef somTP_SOMClass_somDeallocate       *somTD_SOMClass_somDeallocate;
typedef somTP_SOMClass_somCheckVersion     *somTD_SOMClass_somCheckVersion;
typedef somTP_SOMClass_somRenew            *somTD_SOMClass_somRenew;
typedef somTP_SOMClass_somRenew            *somTD_SOMClass_somRenewNoInit;
typedef somTP_SOMClass_somRenew            *somTD_SOMClass_somRenewNoZero;
typedef somTP_SOMClass_somRenew            *somTD_SOMClass_somRenewNoInitNoZero;
typedef somTP_SOMClass_somGetMemberToken   *somTD_SOMClass_somGetMemberToken;
typedef somTP_SOMClass_somGetMethodIndex   *somTD_SOMClass_somGetMethodIndex;
typedef somTP_SOMClass_somGetNthMethodInfo *somTD_SOMClass_somGetNthMethodInfo;
typedef somTP_SOMClass_somGetMethodData    *somTD_SOMClass_somGetMethodData;
typedef somTP_SOMClass_somGetNthMethodData *somTD_SOMClass_somGetNthMethodData;
typedef somTP_SOMClass_somSetClassData     *somTD_SOMClass_somSetClassData;
typedef somTP_SOMClass_somGetClassData     *somTD_SOMClass_somGetClassData;
typedef somTP_SOMClass_somInitMIClass      *somTD_SOMClass_somInitMIClass;

#define _somNew( c )              SOM_Resolve( c, SOMClass, somNew )( (SOMClass *)(c) )
#define _somNewNoInit( c )        SOM_Resolve( c, SOMClass, somNewNoInit )( (SOMClass *)(c) )
#define _somGetName( c )          SOM_Resolve( c, SOMClass, somGetName )( (SOMClass *)(c) )
#define _somGetParent( c )        SOM_Resolve( c, SOMClass, somGetParent )( (SOMClass *)(c) )
#define _somGetInstanceSize( c )  SOM_Resolve( c, SOMClass, somGetInstanceSize )( (SOMClass *)(c) )
#define _somGetInstanceToken( c ) SOM_Resolve( c, SOMClass, somGetInstanceToken )( (SOMClass *)(c) )
#define _somDescendedFrom( c, p ) SOM_Resolve( c, SOMClass, somDescendedFrom )( (SOMClass *)(c), (p) )
#define _somInitClass( c, n, p, sz, mx, ma, mi ) \
    SOM_Resolve( c, SOMClass, somInitClass )( (SOMClass *)(c), (n), (p), (sz), (mx), (ma), (mi) )
#define _somAddStaticMethod( c, id, desc, m, rd, ap ) \
    SOM_Resolve( c, SOMClass, somAddStaticMethod )( (SOMClass *)(c), (id), (desc), (m), (rd), (ap) )
#define _somOverrideSMethod( c, id, m ) \
    SOM_Resolve( c, SOMClass, somOverrideSMethod )( (SOMClass *)(c), (id), (m) )
#define _somAddDynamicMethod( c, id, desc, m, ap ) \
    SOM_Resolve( c, SOMClass, somAddDynamicMethod )( (SOMClass *)(c), (id), (desc), (m), (ap) )
#define _somFindMethod( c, id, m ) \
    SOM_Resolve( c, SOMClass, somFindMethod )( (SOMClass *)(c), (id), (m) )
#define _somFindMethodOk( c, id, m ) \
    SOM_Resolve( c, SOMClass, somFindMethodOk )( (SOMClass *)(c), (id), (m) )
#define _somClassReady( c )       SOM_Resolve( c, SOMClass, somClassReady )( (SOMClass *)(c) )
#define _somInitMIClass( c, iv, n, ps, sz, al, mx, ma, mi ) \
    SOM_Resolve( c, SOMClass, somInitMIClass )( (SOMClass *)(c), (iv), (n), (ps), (sz), (al), (mx), (ma), (mi) )
#define _somRenew( c, p )             SOM_Resolve( c, SOMClass, somRenew )( (SOMClass *)(c), (somToken)(p) )
#define _somRenewNoInit( c, p )       SOM_Resolve( c, SOMClass, somRenewNoInit )( (SOMClass *)(c), (somToken)(p) )
#define _somRenewNoZero( c, p )       SOM_Resolve( c, SOMClass, somRenewNoZero )( (SOMClass *)(c), (somToken)(p) )
#define _somRenewNoInitNoZero( c, p ) SOM_Resolve( c, SOMClass, somRenewNoInitNoZero )( (SOMClass *)(c), (somToken)(p) )
#define _somGetMemberToken( c, off, t ) SOM_Resolve( c, SOMClass, somGetMemberToken )( (SOMClass *)(c), (off), (t) )
#define _somGetMethodIndex( c, id )   SOM_Resolve( c, SOMClass, somGetMethodIndex )( (SOMClass *)(c), (id) )
#define _somGetNthMethodInfo( c, n, d ) SOM_Resolve( c, SOMClass, somGetNthMethodInfo )( (SOMClass *)(c), (n), (d) )
#define _somGetMethodData( c, id, md ) SOM_Resolve( c, SOMClass, somGetMethodData )( (SOMClass *)(c), (id), (md) )
#define _somGetNthMethodData( c, n, md ) SOM_Resolve( c, SOMClass, somGetNthMethodData )( (SOMClass *)(c), (n), (md) )
#define _somSetClassData( c, cds ) SOM_Resolve( c, SOMClass, somSetClassData )( (SOMClass *)(c), (cds) )
#define _somGetClassData( c )     SOM_Resolve( c, SOMClass, somGetClassData )( (SOMClass *)(c) )
#define _somCheckVersion( c, ma, mi ) SOM_Resolve( c, SOMClass, somCheckVersion )( (SOMClass *)(c), (ma), (mi) )
#define _somDeallocate( c, p )    SOM_Resolve( c, SOMClass, somDeallocate )( (SOMClass *)(c), (string)(p) )

/* SOMClassMgr: a class by name, loaded from its file when it is not
 * there yet (the file: the class's name, or `file`). */
typedef SOMClass *SOMLINK somTP_SOMClassMgr_somFindClass( SOMClassMgr *, somId, long, long );
typedef SOMClass *SOMLINK somTP_SOMClassMgr_somFindClsInFile( SOMClassMgr *, somId, long, long, zString );
typedef zString   SOMLINK somTP_SOMClassMgr_somLocateClassFile( SOMClassMgr *, somId, long, long );
typedef SOMClass *SOMLINK somTP_SOMClassMgr_somLoadClassFile( SOMClassMgr *, somId, long, long, zString );
typedef somTP_SOMClassMgr_somFindClass       *somTD_SOMClassMgr_somFindClass;
/* The class registered under an id, never loading one; NULL for none. */
typedef SOMClass *SOMLINK somTP_SOMClassMgr_somClassFromId( SOMClassMgr *, somId );
typedef somTP_SOMClassMgr_somClassFromId     *somTD_SOMClassMgr_somClassFromId;
typedef somTP_SOMClassMgr_somFindClsInFile   *somTD_SOMClassMgr_somFindClsInFile;
typedef somTP_SOMClassMgr_somLocateClassFile *somTD_SOMClassMgr_somLocateClassFile;
typedef somTP_SOMClassMgr_somLoadClassFile   *somTD_SOMClassMgr_somLoadClassFile;
/* Forget a class; unload the module that made it (with its classes). */
typedef long SOMLINK somTP_SOMClassMgr_somUnregisterClass( SOMClassMgr *, SOMClass * );
typedef long SOMLINK somTP_SOMClassMgr_somUnloadClassFile( SOMClassMgr *, SOMClass * );
typedef somTP_SOMClassMgr_somUnregisterClass *somTD_SOMClassMgr_somUnregisterClass;
typedef somTP_SOMClassMgr_somUnloadClassFile *somTD_SOMClassMgr_somUnloadClassFile;
#define _somUnregisterClass( m, c ) \
    SOM_Resolve( m, SOMClassMgr, somUnregisterClass )( (SOMClassMgr *)(m), (SOMClass *)(c) )
#define _somUnloadClassFile( m, c ) \
    SOM_Resolve( m, SOMClassMgr, somUnloadClassFile )( (SOMClassMgr *)(m), (SOMClass *)(c) )
typedef zString SOMLINK somTP_SOMClassMgr_somGetInitFunction( SOMClassMgr * );
typedef somTP_SOMClassMgr_somGetInitFunction *somTD_SOMClassMgr_somGetInitFunction;
#define _somGetInitFunction( m ) SOM_Resolve( m, SOMClassMgr, somGetInitFunction )( (SOMClassMgr *)(m) )
typedef SOMClassArray SOMLINK somTP_SOMClassMgr_somGetRelatedClasses( SOMClassMgr *, SOMClass * );
typedef somTP_SOMClassMgr_somGetRelatedClasses *somTD_SOMClassMgr_somGetRelatedClasses;
#define _somGetRelatedClasses( m, c ) SOM_Resolve( m, SOMClassMgr, somGetRelatedClasses )( (SOMClassMgr *)(m), (c) )
/* Make the lookups by origClassName give newClassName, an immediate child
 * of it (both registered); 0, or a SOMERROR_* code. */
typedef long SOMLINK somTP_SOMClassMgr_somSubstituteClass( SOMClassMgr *, zString, zString );
typedef somTP_SOMClassMgr_somSubstituteClass *somTD_SOMClassMgr_somSubstituteClass;
#define _somSubstituteClass( m, o, n ) \
    SOM_Resolve( m, SOMClassMgr, somSubstituteClass )( (SOMClassMgr *)(m), (zString)(o), (zString)(n) )
/* Let target, another class manager, take over (SOMClassMgrObject too). */
typedef void SOMLINK somTP_SOMClassMgr_somMergeInto( SOMClassMgr *, SOMObject * );
typedef somTP_SOMClassMgr_somMergeInto *somTD_SOMClassMgr_somMergeInto;
#define _somMergeInto( m, t ) SOM_Resolve( m, SOMClassMgr, somMergeInto )( (SOMClassMgr *)(m), (SOMObject *)(t) )
/* The interface repository: Warpine has none (NULL). */
typedef SOMObject * SOMLINK somTP_SOMClassMgr__get_somInterfaceRepository( SOMClassMgr * );
typedef somTP_SOMClassMgr__get_somInterfaceRepository *somTD_SOMClassMgr__get_somInterfaceRepository;
#define __get_somInterfaceRepository( m ) SOM_Resolve( m, SOMClassMgr, _get_somInterfaceRepository )( (SOMClassMgr *)(m) )
typedef void SOMLINK somTP_SOMClassMgr__set_somInterfaceRepository( SOMClassMgr *, SOMObject * );
typedef somTP_SOMClassMgr__set_somInterfaceRepository *somTD_SOMClassMgr__set_somInterfaceRepository;
#define __set_somInterfaceRepository( m, r ) \
    SOM_Resolve( m, SOMClassMgr, _set_somInterfaceRepository )( (SOMClassMgr *)(m), (SOMObject *)(r) )
/* SOM_SubstituteClass(Old, New): make sure both classes exist (through the
 * _Old / _New macros the bindings define), then substitute New for Old. */
#define SOM_SubstituteClass( o, n ) \
    ( (void)_##o, (void)_##n, _somSubstituteClass( SOMClassMgrObject, #o, #n ) )

/* Methods returning a sequence by value. OS/2's _System passes the
 * caller's result buffer as a hidden first argument and the caller removes
 * it; i386 GCC and clang have the callee remove it instead. So the
 * procedure types name the buffer, and the macros pass it explicitly
 * (statement expressions, as GCC and clang both take). */
typedef SOMClassSequence * SOMLINK somTP_SOMClass_somGetParents( SOMClassSequence *, SOMClass * );
typedef somTP_SOMClass_somGetParents *somTD_SOMClass_somGetParents;
#define _somGetParents( c ) __extension__ ({ SOMClassSequence __somr; \
        SOM_Resolve( c, SOMClass, somGetParents )( &__somr, (SOMClass *)(c) ); __somr; })
typedef somOffsets * SOMLINK somTP_SOMClass__get_somInstanceDataOffsets( somOffsets *, SOMClass * );
typedef somTP_SOMClass__get_somInstanceDataOffsets *somTD_SOMClass__get_somInstanceDataOffsets;
#define __get_somInstanceDataOffsets( c ) __extension__ ({ somOffsets __somr; \
        SOM_Resolve( c, SOMClass, _get_somInstanceDataOffsets )( &__somr, (SOMClass *)(c) ); __somr; })
/* Every class registered in the process; free _buffer with SOMFree. */
typedef SOMClassSequence * SOMLINK somTP_SOMClassMgr__get_somRegisteredClasses( SOMClassSequence *, SOMClassMgr * );
typedef somTP_SOMClassMgr__get_somRegisteredClasses *somTD_SOMClassMgr__get_somRegisteredClasses;
#define __get_somRegisteredClasses( m ) __extension__ ({ SOMClassSequence __somr; \
        SOM_Resolve( m, SOMClassMgr, _get_somRegisteredClasses )( &__somr, (SOMClassMgr *)(m) ); __somr; })
#define _somFindClass( m, id, ma, mi ) \
    SOM_Resolve( m, SOMClassMgr, somFindClass )( (SOMClassMgr *)(m), (id), (ma), (mi) )
#define _somClassFromId( m, id ) \
    SOM_Resolve( m, SOMClassMgr, somClassFromId )( (SOMClassMgr *)(m), (id) )
#define _somFindClsInFile( m, id, ma, mi, f ) \
    SOM_Resolve( m, SOMClassMgr, somFindClsInFile )( (SOMClassMgr *)(m), (id), (ma), (mi), (f) )
#define _somLocateClassFile( m, id, ma, mi ) \
    SOM_Resolve( m, SOMClassMgr, somLocateClassFile )( (SOMClassMgr *)(m), (id), (ma), (mi) )
#define _somLoadClassFile( m, id, ma, mi, f ) \
    SOM_Resolve( m, SOMClassMgr, somLoadClassFile )( (SOMClassMgr *)(m), (id), (ma), (mi), (f) )

/* The other root methods the kernel implements (SOM Programming
 * Reference): their types and _method( obj, ... ) macros. */
typedef void         SOMLINK somTP_SOMClassMgr_somRegisterClass( SOMClassMgr *, SOMClass * );
typedef string       SOMLINK somTP_SOMClass_somAllocate( SOMClass *, long );
typedef somMethodPtr SOMLINK somTP_SOMClass_somFindSMethod( SOMClass *, somId );
typedef somMethodPtr SOMLINK somTP_SOMClass_somFindSMethodOk( SOMClass *, somId );
typedef somMethodPtr SOMLINK somTP_SOMClass_somLookupMethod( SOMClass *, somId );
typedef somMethodTab *SOMLINK somTP_SOMClass_somGetClassMtab( SOMClass * );
typedef long         SOMLINK somTP_SOMClass_somGetInstanceOffset( SOMClass * );
typedef long         SOMLINK somTP_SOMClass_somGetInstancePartSize( SOMClass * );
typedef somId        SOMLINK somTP_SOMClass_somGetMethodDescriptor( SOMClass *, somId );
typedef somMToken    SOMLINK somTP_SOMClass_somGetMethodToken( SOMClass *, somId );
typedef long         SOMLINK somTP_SOMClass_somGetNumMethods( SOMClass * );
typedef long         SOMLINK somTP_SOMClass_somGetNumStaticMethods( SOMClass * );
typedef void         SOMLINK somTP_SOMClass_somGetVersionNumbers( SOMClass *, long *, long * );
typedef boolean      SOMLINK somTP_SOMClass_somSupportsMethod( SOMClass *, somId );
typedef somTP_SOMClassMgr_somRegisterClass    *somTD_SOMClassMgr_somRegisterClass;
typedef somTP_SOMClass_somAllocate            *somTD_SOMClass_somAllocate;
typedef somTP_SOMClass_somFindSMethod         *somTD_SOMClass_somFindSMethod;
typedef somTP_SOMClass_somFindSMethodOk       *somTD_SOMClass_somFindSMethodOk;
typedef somTP_SOMClass_somLookupMethod        *somTD_SOMClass_somLookupMethod;
typedef somTP_SOMClass_somGetClassMtab        *somTD_SOMClass_somGetClassMtab;
typedef somTP_SOMClass_somGetInstanceOffset   *somTD_SOMClass_somGetInstanceOffset;
typedef somTP_SOMClass_somGetInstancePartSize *somTD_SOMClass_somGetInstancePartSize;
typedef somTP_SOMClass_somGetMethodDescriptor *somTD_SOMClass_somGetMethodDescriptor;
typedef somTP_SOMClass_somGetMethodToken      *somTD_SOMClass_somGetMethodToken;
typedef somTP_SOMClass_somGetNumMethods       *somTD_SOMClass_somGetNumMethods;
typedef somTP_SOMClass_somGetNumStaticMethods *somTD_SOMClass_somGetNumStaticMethods;
typedef somTP_SOMClass_somGetVersionNumbers   *somTD_SOMClass_somGetVersionNumbers;
typedef somTP_SOMClass_somSupportsMethod      *somTD_SOMClass_somSupportsMethod;
#define _somRegisterClass( m, c )      SOM_Resolve( m, SOMClassMgr, somRegisterClass )( (SOMClassMgr *)(m), (SOMClass *)(c) )
#define _somAllocate( c, n )           SOM_Resolve( c, SOMClass, somAllocate )( (SOMClass *)(c), (n) )
#define _somFindSMethod( c, id )       SOM_Resolve( c, SOMClass, somFindSMethod )( (SOMClass *)(c), (id) )
#define _somFindSMethodOk( c, id )     SOM_Resolve( c, SOMClass, somFindSMethodOk )( (SOMClass *)(c), (id) )
#define _somLookupMethod( c, id )      SOM_Resolve( c, SOMClass, somLookupMethod )( (SOMClass *)(c), (id) )
#define _somGetClassMtab( c )          SOM_Resolve( c, SOMClass, somGetClassMtab )( (SOMClass *)(c) )
#define _somGetInstanceOffset( c )     SOM_Resolve( c, SOMClass, somGetInstanceOffset )( (SOMClass *)(c) )
#define _somGetInstancePartSize( c )   SOM_Resolve( c, SOMClass, somGetInstancePartSize )( (SOMClass *)(c) )
#define _somGetMethodDescriptor( c, id ) SOM_Resolve( c, SOMClass, somGetMethodDescriptor )( (SOMClass *)(c), (id) )
#define _somGetMethodToken( c, id )    SOM_Resolve( c, SOMClass, somGetMethodToken )( (SOMClass *)(c), (id) )
#define _somGetNumMethods( c )         SOM_Resolve( c, SOMClass, somGetNumMethods )( (SOMClass *)(c) )
#define _somGetNumStaticMethods( c )   SOM_Resolve( c, SOMClass, somGetNumStaticMethods )( (SOMClass *)(c) )
#define _somGetVersionNumbers( c, ma, mi ) SOM_Resolve( c, SOMClass, somGetVersionNumbers )( (SOMClass *)(c), (ma), (mi) )
#define _somSupportsMethod( c, id )    SOM_Resolve( c, SOMClass, somSupportsMethod )( (SOMClass *)(c), (id) )
/* The copy initializers and assignments that take a const or volatile
 * source: as somDefaultCopyInit / somDefaultAssign. */
typedef somTP_SOMObject_somDefaultCopyInit *somTD_SOMObject_somDefaultConstCopyInit;
typedef somTP_SOMObject_somDefaultCopyInit *somTD_SOMObject_somDefaultVCopyInit;
typedef somTP_SOMObject_somDefaultCopyInit *somTD_SOMObject_somDefaultConstVCopyInit;
typedef somTP_SOMObject_somDefaultAssign   *somTD_SOMObject_somDefaultConstAssign;
typedef somTP_SOMObject_somDefaultAssign   *somTD_SOMObject_somDefaultVAssign;
typedef somTP_SOMObject_somDefaultAssign   *somTD_SOMObject_somDefaultConstVAssign;

/* The binding macros and Warpine's initializer protocol, which uses the
 * method types above. */

#include <somcdev.h>

/* The varargs forms of somDispatch and somClassDispatch (ADR-0126): the
 * target object and the method's arguments after methodId. */
#ifdef __GNUC__
#define WRP_SOM_UNUSED __attribute__((__unused__))
#else
#define WRP_SOM_UNUSED
#endif
static WRP_SOM_UNUSED boolean somva_SOMObject_somDispatch( SOMObject *somSelf, somToken *retValue, somId methodId, ... )
{
    boolean r;
    va_list ap;
    va_start( ap, methodId );
    r = SOMObject_somDispatch( somSelf, retValue, methodId, ap );
    va_end( ap );
    return( r );
}
static WRP_SOM_UNUSED boolean somva_SOMObject_somClassDispatch( SOMObject *somSelf, SOMClass *clsObj, somToken *retValue,
                                                 somId methodId, ... )
{
    boolean r;
    va_list ap;
    va_start( ap, methodId );
    r = SOMObject_somClassDispatch( somSelf, clsObj, retValue, methodId, ap );
    va_end( ap );
    return( r );
}
#define _somDispatch      somva_SOMObject_somDispatch
#define _somClassDispatch somva_SOMObject_somClassDispatch

/* somDispatchD (ADR-0126 addendum): the double result of the method
 * named methodId, through somDispatch and the class's apply stub, which
 * stores it; 0.0 when somDispatch fails (no such method, or none it can
 * apply). Guest code, so the double is returned in the FPU as the i386
 * calling convention has it; the kernel's method-table entry for
 * somDispatchD stays unimplemented, so call it through these. The
 * descriptor is not used, as in somDispatchV / L / A. */
static WRP_SOM_UNUSED double WrpSOMObject_somDispatchD( SOMObject *somSelf, somId methodId, somId descriptor, va_list ap )
{
    double r = 0.0;
    (void)descriptor;
    if( !SOMObject_somDispatch( somSelf, (somToken *)&r, methodId, ap ) )
        return( 0.0 );
    return( r );
}
static WRP_SOM_UNUSED double somva_SOMObject_somDispatchD( SOMObject *somSelf, somId methodId, somId descriptor, ... )
{
    double r;
    va_list ap;
    va_start( ap, descriptor );
    r = WrpSOMObject_somDispatchD( somSelf, methodId, descriptor, ap );
    va_end( ap );
    return( r );
}
#define SOMObject_somDispatchD( o, id, d, ap ) WrpSOMObject_somDispatchD( (SOMObject *)(o), (id), (d), (ap) )
#define _somDispatchD     somva_SOMObject_somDispatchD

#endif
