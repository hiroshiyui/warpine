/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * main.c - som_idl_test: classes declared in IDL, bound by somidl's C
 * emitters (ADR-0122), built by GCC or clang and run on Warpine's SOM
 * kernel. Each check is written as "som_idl_test: <name>: ok" or
 * "... FAIL", then "som_idl_test: done <passed>/<total>".
 */
#include <os2.h>
#include "counter.h"
#include <stdio.h>
#include <string.h>

extern char counter_trail[32];
static int passed, total;

/* A dynamic method added to Counter at run time (ADR-0126 addendum): its
 * procedure, and the apply stub as the SOM Programming Reference describes
 * it (receiver, retValue, method procedure, the caller's va_list holding
 * the receiver and the arguments). */
static long SOMLINK thrice( SOMObject *self, long x ) { (void)self; return 3 * x; }
static void SOMLINK thrice_apply( SOMObject *receiver, void *retVal, somMethodProc *method, va_list ap )
{
    SOMObject *self = va_arg( ap, SOMObject * );
    long       x = va_arg( ap, long );
    (void)receiver;
    *(long *)retVal = ( (long (SOMLINK *)( SOMObject *, long ))method )( self, x );
}

static void check( const char *name, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "som_idl_test: %s: %s\n", name, ok ? "ok" : "FAIL" );
}

int main( void )
{
    Environment *ev = somGetGlobalEnvironment();
    Counter     *c;
    Doubler     *d;
    long         calls = -1;

    c = CounterNew();
    check( "CounterNew makes a Counter", c != 0 && strcmp( _somGetClassName( c ), "Counter" ) == 0 );
    check( "its initializer ran", strcmp( counter_trail, "C" ) == 0 );
    check( "instance data: the initial total", _peek( c, ev, &calls ) == 100 && calls == 0 );
    check( "an introduced method with an argument", _add( c, ev, 5 ) == 105 );
    check( "an out argument", _peek( c, ev, &calls ) == 105 && calls == 1 );
    _reset( c, ev );
    check( "a method without arguments", _peek( c, ev, &calls ) == 0 );
    check( "the class's version", _somCheckVersion( _Counter, 1, 2 ) && !_somCheckVersion( _Counter, 1, 3 ) );
    {   /* Round nine W5: the class's ClassData structure (the 2.0 Toolkit's
         * SOMCLS.H), the one somBuildClass filled, then one set again. */
        somClassDataStructure *cds = _somGetClassData( _Counter ), other;
        check( "somGetClassData: its ClassData", (void *)cds == (void *)&CounterClassData
               && cds->classObject == _Counter );
        other.classObject = _Counter;
        _somSetClassData( _Counter, &other );
        check( "somSetClassData: the one set", _somGetClassData( _Counter ) == &other );
        _somSetClassData( _Counter, cds );
        check( "somSetClassData: set back", _somGetClassData( _Counter ) == cds );
    }
    counter_trail[0] = '\0';
    _somFree( c );
    check( "somFree ran its destructor", strcmp( counter_trail, "c" ) == 0 );

    counter_trail[0] = '\0';
    d = DoublerNew();
    check( "a derived class: Counter's initializer first", strcmp( counter_trail, "CD" ) == 0 );
    check( "its parent is Counter", _somGetParent( _Doubler ) == _Counter );
    check( "an override calling its parent's", _add( d, ev, 5 ) == 110 );
    check( "the parent's data in a derived object", _peek( d, ev, &calls ) == 110 && calls == 1 );
    check( "the derived class's own data", _twice( d, ev ) == 1 );
    check( "Counter's method through Doubler's object", Counter_add( d, ev, 1 ) == 112 );
    counter_trail[0] = '\0';
    _somFree( d );
    check( "destructors: Doubler's, then Counter's", strcmp( counter_trail, "dc" ) == 0 );

    /* Stage S3: two parents, directinitclasses, an init method. */
    {
        Both *b, *copy;
        counter_trail[0] = '\0';
        b = BothNew();
        check( "two parents: directinitclasses order (Tagged, then Counter)", strcmp( counter_trail, "TCB" ) == 0 );
        check( "the first parent's method and data", _add( b, ev, 1 ) == 101 );
        check( "the second parent's method and data", _tag( b, ev ) == 42 );
        check( "its own data", _start( b, ev ) == -1 );
        check( "Both descends from both", _somIsA( b, _Counter ) && _somIsA( b, _Tagged ) );
        counter_trail[0] = '\0';
        copy = (Both *)_somNewNoInit( _Both );
        Both_withStart( copy, ev, 0, 7 );
        check( "an init method: the ancestors' initializers, then its own", strcmp( counter_trail, "TCW" ) == 0 );
        check( "the init method's argument", _start( copy, ev ) == 7 );
        _somDefaultCopyInit( copy, 0, b );
        check( "somDefaultCopyInit copies the instance", _start( copy, ev ) == -1 && _peek( copy, ev, &calls ) == 101 );
        _add( b, ev, 9 );
        check( "somDefaultAssign returns the object", _somDefaultAssign( copy, 0, b ) == (SOMObject *)copy );
        check( "... with the other's data", _peek( copy, ev, &calls ) == 110 );
        _somFree( copy );
        _somFree( b );
    }

    /* Stage S4: exceptions, a union, an any. */
    {
        Gauge        *g = GaugeNew();
        Gauge_Reading r;
        any           a;
        check( "no exception: the value", _set( g, ev, 5 ) == 5 && ev->_major == NO_EXCEPTION );
        _set( g, ev, 500 );
        check( "a raised exception: USER_EXCEPTION", ev->_major == USER_EXCEPTION );
        check( "... its id", somExceptionId( ev ) && strcmp( somExceptionId( ev ), ex_TooBig ) == 0 );
        check( "... its value", ((TooBig *)somExceptionValue( ev ))->limit == 100 );
        somExceptionFree( ev );
        check( "somExceptionFree clears it", ev->_major == NO_EXCEPTION && somExceptionId( ev ) == 0 );
        _set( g, ev, -3 );
        check( "an interface's exception: its scoped id", strcmp( somExceptionId( ev ), "Gauge::Negative" ) == 0
               && ((Gauge_Negative *)somExceptionValue( ev ))->value == -3 );
        SOM_UninitEnvironment( ev );
        r = _read( g, ev, 2 );
        check( "a union: the discriminator and its arm", r._d == 2 && r._u.scaled == 2.5 );
        a = _boxed( g, ev );
        check( "an any: its value", *(long *)a._value == 5 );
        _somFree( g );
    }

    /* Dynamic dispatch (ADR-0126): somDispatch by name, from a varargs
       call and from a somVaBuf, somClassDispatch, somApply (an apply stub
       somidl wrote, and a root method), somDispatchL, somDispatchD (a
       double result, SDK guest code over somDispatch), the va_list's
       target, and floating point through a va_list. */
    {
        Counter    *k = CounterNew();
        Doubler    *dd = DoublerNew();
        Calc       *m = CalcNew();
        somId       addId = somIdFromString( "add" ), mixId = somIdFromString( "mix" );
        somId       nameId = somIdFromString( "somGetName" ), noneId = somIdFromString( "noSuchMethod" );
        long        r = 0, n = 7;
        double      dr = 0, dc = 2.0;
        short       sa = 3;
        float       fb = 0.5f;
        string      name = 0;
        somVaBuf    vb;
        va_list     args;
        somMethodData md;
        SOMClass   *cc;

        check( "somDispatch (varargs): add", _somDispatch( k, (somToken *)&r, addId, k, ev, 5L ) && r == 105 );
        vb = somVaBuf_create( 0, 0 );
        check( "somVaBuf_create", vb != 0 );
        somVaBuf_add( vb, (char *)&k, tk_pointer );
        somVaBuf_add( vb, (char *)&ev, tk_pointer );
        check( "somVaBuf_add", somVaBuf_add( vb, (char *)&n, tk_long ) == 1 );
        somVaBuf_get_valist( vb, &args );
        check( "somvalistGetTarget", somvalistGetTarget( args ) == (unsigned long)k );
        check( "somDispatch (va_list): add", SOMObject_somDispatch( k, &r, addId, args ) && r == 112 );
        somVaBuf_get_valist( vb, &args );
        check( "somDispatchL: add", SOMObject_somDispatchL( k, addId, 0, args ) == 119 );
        check( "somGetMethodData(add)", _somGetMethodData( _Counter, addId, &md ) );
        somVaBuf_get_valist( vb, &args );
        check( "somApply: an apply stub somidl wrote", somApply( (SOMObject *)k, (somToken *)&r, &md, args ) && r == 126 );
        somVaBuf_get_valist( vb, &args );
        somvalistSetTarget( args, (unsigned long)dd );
        check( "somvalistSetTarget: the target changes", somvalistGetTarget( args ) == (unsigned long)dd );
        check( "somDispatch on the new target (Doubler's add)", SOMObject_somDispatch( dd, &r, addId, args ) && r == 114 );
        check( "somClassDispatch as Counter: Counter's add", _somClassDispatch( dd, _Counter, (somToken *)&r, addId, dd, ev, 1L )
               && r == 115 );
        check( "an unknown method: FALSE", !_somDispatch( k, (somToken *)&r, noneId, k, ev ) );
        somVaBuf_destroy( vb );

        /* Round twenty-nine: the result's place, the method's data and
           the arguments in memory anywhere (a WE program's in the
           reservation area, which has no 32-bit address; ADR-0213). */
        {
            char *far = 0;
            ULONG where = sizeof( void * ) == 8 ? WRP_OBJ_AREA : 0;
            if( DosAllocMem( (PPVOID)&far, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE | where ) == 0 ) {
                Counter       *k2 = CounterNew();
                long          *fr = (long *)( far + 0xFFC );            /* across two pages */
                somMethodData *fmd = (somMethodData *)( far + 0x100 );
                va_list       *fargs = (va_list *)( far + 0x200 );
                somVaBuf       fvb = somVaBuf_create( far + 0x300, 128 );
                *fr = 0;
                check( "somDispatch through an apply stub: its result's place anywhere",
                       _somDispatch( k2, (somToken *)fr, addId, k2, ev, 5L ) && *fr == 105 );
                somVaBuf_add( fvb, (char *)&k2, tk_pointer );
                somVaBuf_add( fvb, (char *)&ev, tk_pointer );
                somVaBuf_add( fvb, (char *)&n, tk_long );
                somVaBuf_get_valist( fvb, fargs );
                check( "somApply: its result's place, method data and arguments anywhere",
                       _somGetMethodData( _Counter, addId, fmd ) && somApply( (SOMObject *)k2, (somToken *)fr, fmd, *fargs )
                       && *fr == 112 );
                somVaBuf_destroy( fvb );
                _somFree( k2 );
                DosFreeMem( far );
            } else {
                check( "DosAllocMem for the dispatch calls' memory", 0 );
            }
        }

        check( "a short, a float and a double, a double result",
               _somDispatch( m, (somToken *)&dr, mixId, m, ev, sa, fb, dc ) && dr == 3.5 );
        vb = somVaBuf_create( 0, 0 );
        somVaBuf_add( vb, (char *)&m, tk_pointer );
        somVaBuf_add( vb, (char *)&ev, tk_pointer );
        somVaBuf_add( vb, (char *)&sa, tk_short );
        somVaBuf_add( vb, (char *)&fb, tk_float );
        somVaBuf_add( vb, (char *)&dc, tk_double );
        somVaBuf_get_valist( vb, &args );
        dr = 0;
        check( "... from a somVaBuf (widened)", SOMObject_somDispatch( m, &dr, mixId, args ) && dr == 3.5 );
        somVaBuf_get_valist( vb, &args );
        check( "somDispatchD: the double returned", SOMObject_somDispatchD( m, mixId, 0, args ) == 3.5 );
        somVaBuf_destroy( vb );
        check( "somDispatchD (varargs)", _somDispatchD( m, mixId, 0, m, ev, sa, fb, dc ) == 3.5 );
        check( "somDispatchD of an unknown method: 0.0", _somDispatchD( m, noneId, 0, m, ev ) == 0.0 );

        /* A dynamic method: found by name only, inherited by Doubler,
           which was made before it was added. */
        {
            somId        thriceId = somIdFromString( "thrice" );
            somMethodPtr mp = 0;
            _somAddDynamicMethod( _Counter, thriceId, 0, (somMethodProc *)thrice, (somMethodProc *)thrice_apply );
            check( "somAddDynamicMethod: somRespondsTo", _somRespondsTo( k, thriceId ) );
            check( "  somFindMethod finds it, FALSE (not static)",
                   !_somFindMethod( _Counter, thriceId, &mp ) && mp == (somMethodPtr)thrice );
            check( "  somDispatch through its apply stub", _somDispatch( k, (somToken *)&r, thriceId, k, 21L ) && r == 63 );
            check( "  on a subclass too", _somDispatch( dd, (somToken *)&r, thriceId, dd, 5L ) && r == 15 );
            /* Counter gets a dynamic "twice"; Doubler keeps its static one. */
            _somAddDynamicMethod( _Counter, somIdFromString( "twice" ), 0, (somMethodProc *)thrice,
                                  (somMethodProc *)thrice_apply );
            check( "  a dynamic method of a name a subclass has statically: on the class",
                   _somDispatch( k, (somToken *)&r, somIdFromString( "twice" ), k, 7L ) && r == 21 );
            check( "  the subclass's static method wins",
                   _somDispatch( dd, (somToken *)&r, somIdFromString( "twice" ), dd, ev ) && r == _twice( dd, ev ) );
        }

        /* The reference's example: somGetName through somApply. */
        cc = _Counter;
        check( "somGetMethodData(somGetName)", _somGetMethodData( _somGetClass( cc ), nameId, &md ) );
        vb = somVaBuf_create( 0, 0 );
        somVaBuf_add( vb, (char *)&cc, tk_ulong );
        somVaBuf_get_valist( vb, &args );
        check( "somApply: a root method", somApply( (SOMObject *)cc, (somToken *)&name, &md, args )
               && name && strcmp( name, "Counter" ) == 0 );
        somVaBuf_destroy( vb );
        _somFree( k );
        _somFree( dd );
        _somFree( m );
    }

    /* The class manager (SOM Programming Reference): the registered
       classes, the interface repository, somSubstituteClass and
       somMergeInto. Last: after the substitution CounterNew makes
       Doublers. */
    {
        SOMClassSequence all = __get_somRegisteredClasses( SOMClassMgrObject );
        SOMClassMgr     *mgr2;
        Counter         *k;
        unsigned long    i;
        int              seen = 0;
        for( i = 0; i < all._length; i++ ) {
            if( all._buffer[i] == _Counter || all._buffer[i] == _Doubler ) seen++;
        }
        check( "_get_somRegisteredClasses: Counter and Doubler among them", seen == 2 );
        SOMFree( all._buffer );
        check( "_get_somInterfaceRepository: none", __get_somInterfaceRepository( SOMClassMgrObject ) == 0 );
        check( "somSubstituteClass: not an immediate child, refused",
               _somSubstituteClass( SOMClassMgrObject, "Doubler", "Counter" ) != 0 );
        check( "somSubstituteClass: a class not registered, refused",
               _somSubstituteClass( SOMClassMgrObject, "Counter", "Nowhere" ) != 0 );
        check( "SOM_SubstituteClass(Counter, Doubler)", SOM_SubstituteClass( Counter, Doubler ) == 0 );
        check( "somFindClass(Counter) gives Doubler",
               _somFindClass( SOMClassMgrObject, somIdFromString( "Counter" ), 0, 0 ) == _Doubler );
        k = CounterNew();
        check( "CounterNew makes a Doubler", _somGetClass( k ) == _Doubler );
        _somMergeInto( SOMClassMgrObject, (SOMObject *)k );
        check( "somMergeInto: a target that is no class manager changes nothing",
               _somGetClass( SOMClassMgrObject ) != _Doubler );
        _somFree( k );
        mgr2 = (SOMClassMgr *)_somNew( SOMClassMgrClassData.classObject );
        _somMergeInto( SOMClassMgrObject, (SOMObject *)mgr2 );
        check( "somMergeInto: the new class manager is SOMClassMgrObject", SOMClassMgrObject == mgr2 );
        check( "... and finds the classes",
               _somFindClass( mgr2, somIdFromString( "Doubler" ), 0, 0 ) == _Doubler );
    }

    printf( "som_idl_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
