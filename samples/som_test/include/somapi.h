/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * somapi.h - what somidl's generated C bindings need beyond som.h, for the
 * Open Watcom samples (ADR-0122). The SDK's own somapi.h has the same, for
 * GCC and clang; the generated headers include it after som.h.
 *
 * Kept out of som.h because several samples declare some of these names
 * themselves (som_layout_test, som_build_test, som_ordinal_test).
 */
#ifndef WARPINE_SOMAPI_H
#define WARPINE_SOMAPI_H

#include <som.h>

typedef struct somMethodTabList {
    somMethodTab            *mtab;
    struct somMethodTabList *next;
} somMethodTabList, *somMethodTabs;

/* What somBuildClass takes (layout version 1, as somidl's bindings fill
 * it): a class's static methods and overrides, its parents and metaclass
 * by name (ADR-0073). */
typedef struct somStaticMethod_t {
    somMToken     *classData;       /* where its token goes */
    somId         *methodId;
    somId         *methodDescriptor;
    somMethodProc *method;
    somMethodProc *redispatchStub;
    somMethodProc *applyStub;
} somStaticMethod_t;
typedef struct somOverrideMethod_t {
    somId         *methodId;
    somMethodProc *method;
} somOverrideMethod_t;
typedef struct somStaticClassInfo {
    unsigned long        layoutVersion;
    unsigned long        numStaticMethods;
    unsigned long        numStaticOverrides;
    unsigned long        numNonInternalData;
    unsigned long        numProcMethods;
    unsigned long        numVarargsFuncs;
    unsigned long        majorVersion;
    unsigned long        minorVersion;
    unsigned long        instanceDataSize;
    unsigned long        maxMethods;
    unsigned long        numParents;
    somId                classId;
    somId                explicitMetaId;
    long                 implicitParentMeta;
    somId               *parents;
    void                *cds;            /* the class's ClassData */
    void                *ccds;           /* its CClassData */
    somStaticMethod_t   *smt;
    somOverrideMethod_t *omt;
    char                *nitReferenceBase;
    void                *nit;
    void                *pmt;
    void                *vft;
    void                *cif;
} somStaticClassInfo;

SOMEXTERN somMethodProc * SOMLINK somParentNumResolve( somMethodTabs parentMtabs, int parentNum, somMToken method );
SOMEXTERN SOMClass      * SOMLINK somBuildClass( long inheritVars, somStaticClassInfo *sci, long majorVersion, long minorVersion );
SOMEXTERN SOMClass      * SOMLINK SOMObjectNewClass( integer4 majorVersion, integer4 minorVersion );
SOMEXTERN SOMClass      * SOMLINK SOMClassNewClass( integer4 majorVersion, integer4 minorVersion );
SOMEXTERN SOMClass      * SOMLINK SOMClassMgrNewClass( integer4 majorVersion, integer4 minorVersion );
/* ---- Exceptions in an Environment (ADR-0122, stage S4) ----
 * A method declared with `raises` reports an exception by
 * somSetException( ev, USER_EXCEPTION, ex_<Name>, value ): value is the
 * exception's struct, from SOMMalloc, owned by the Environment until
 * somExceptionFree. The caller checks ev->_major. */
typedef enum exception_type { NO_EXCEPTION, USER_EXCEPTION, SYSTEM_EXCEPTION } exception_type;
SOMEXTERN void    SOMLINK somSetException( Environment *ev, exception_type major, zString exceptionName, void *params );
SOMEXTERN zString SOMLINK somExceptionId( Environment *ev );
SOMEXTERN void  * SOMLINK somExceptionValue( Environment *ev );
SOMEXTERN void    SOMLINK somExceptionFree( Environment *ev );
#define SOM_InitEnvironment( ev ) \
    ( (ev)->_major = NO_EXCEPTION, (ev)->exception_id = 0, (ev)->params = 0 )
#define SOM_UninitEnvironment( ev ) somExceptionFree( ev )

/* CORBA's any: a TypeCode and the value. Warpine has no TypeCode
 * implementation: a TypeCode is an opaque pointer. */
typedef void *TypeCode;
typedef struct any {
    TypeCode  _type;
    void     *_value;
} any;

/* The ancestors class `cls`'s initializers visit, in that order, instead
 * of its parents (`directinitclasses`; `n` somIds): 0 for success. */
SOMEXTERN long          SOMLINK WrpSomSetDirectInitClasses( SOMClass *cls, long n, somId *names );


/* A parent's implementation of a method: in the `n`th parent's table of a
 * class's <Class>CClassData.parentMtab. */
#define SOM_ParentNumResolve( cls, n, mtabs, m ) \
    ((somTD_##cls##_##m) somParentNumResolve( (mtabs), (n), cls##ClassData.m ))
#define SOMMethodDebug( c, m ) SOM_MethodDebug( c, m )

/* Apply stubs (ADR-0126): the record somidl's bindings register with
 * each method, so the kernel can call it by name (somDispatch). */
#define SOM_VA_SIZE( t ) ( ( sizeof( t ) + 3 ) & ~3 )
/* An apply stub's arguments and the next one of type t (widened): the
 * words of a va_list, which the stub steps through (the SDK's somapi.h has
 * a WE program's System V form too, ADR-0189). */
typedef char *somApplyArgs;
#define SOM_APPLY_ARG( ap, t ) ( (ap) += SOM_VA_SIZE( t ), *(t *)( (ap) - SOM_VA_SIZE( t ) ) )
typedef void SOMLINK somApplyStub( void *retVal, somMethodProc *method, somApplyArgs args );
#define SOM_APPLY_INFO_MAGIC 0x53504157UL   /* "WAPS" */
typedef struct somApplyInfo {
    unsigned long magic;
    somApplyStub *stub;
} somApplyInfo;

#endif
