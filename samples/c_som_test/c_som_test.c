/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * c_som_test.c - SOM from GCC or clang with the SDK's som.h (ADR-0122)
 *
 * The SDK's headers reach the kernel's data exports through
 * WrpSomDataExport (SOMClassMgrObject, the root classes' ClassData, the
 * runtime variables), and its initializer protocol runs each class's own
 * somDefaultInit once, ancestors first, and its somDestruct in the
 * reverse order:
 *   - a diamond (Base; Left and Right from it; Bottom from both), every
 *     class with its own initializer and destructor;
 *   - Heir, which has none of its own: Left's, inherited, hands the walk
 *     to the root;
 *   - Combo, from Plain and Mixin, gets Mixin's by the merge rule: the
 *     root's walk still gives SOMObject's somInit its turn.
 * Then the entries the SOM Programming Reference documents: somRenew in
 * the caller's memory, somGetMethodIndex / somGetMethodData /
 * somGetMemberToken, somCastObj / somResetObj, somGetInitFunction,
 * somMainProgram and the SOM_Test / SOM_Assert macros.
 * An object in memory above 4 GB in a WE program (DosAllocMem with
 * OBJ_ANY; round nine W1): somRenew gives it back there, and its class's
 * own initializer, which Warpine calls, sees it there too.
 * Last, TypeCodes (ADR-0128): sizes and alignments against this
 * compiler's own, parameters as an any, the Bounds exception, copies,
 * constants and TypeCode_print's text.
 * The routines a program replaces (round thirty-seven, both widths):
 * SOMOutCharRoutine, SOMError, SOMMalloc / SOMFree, SOMClassInitFuncName,
 * SOMLoadModule / SOMDeleteModule with a module handle of the token's
 * whole width (which the kernel's own SOMDeleteModule does not know), and
 * a class that overrides somDumpSelfInt or, of the class
 * manager, somLocateClassFile; what they give back lies in OBJ_ANY memory.
 * Sizes no heap has, those that read as an address among them, call
 * SOMError and give NULL (round forty-one).
 * Each check is written as "c_som_test: <name>: ok" or "... FAIL", then
 * "c_som_test: done <passed>/<total>".
 */
#define INCL_DOSMEMMGR
#include <os2.h>
#include <som.h>
#include <stdio.h>
#include <string.h>

/* More than the stand-ins a WE program's process has (65536); a 32-bit
 * one has none. */
#define MANY ( sizeof( void * ) == 8 ? 70000 : 1000 )

static int  passed, total;
static char trail[64];

static void check( const char *name, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "c_som_test: %s: %s\n", name, ok ? "ok" : "FAIL" );
}

static void step( char c )
{
    size_t n = strlen( trail );
    if( n + 1 < sizeof( trail ) ) { trail[n] = c; trail[n + 1] = '\0'; }
}

static SOMClass *Base, *Left, *Right, *Bottom, *Heir, *Plain, *Mixin, *Combo;

/* The object the last class's own initializer was called for. */
static SOMObject *seen_self;

/* Each class's own initializer and destructor: note the class, around the
 * protocol's calls to its ancestors. */
#define CLASS_INIT( fn, cls, letter ) \
    static void SOMLINK fn##Init( SOMObject *somSelf, somInitCtrl *ctrl ) \
    { \
        SOM_InitBegin( ctrl, cls ); \
        seen_self = somSelf; \
        step( letter ); \
        SOM_InitEnd(); \
    } \
    static void SOMLINK fn##Destruct( SOMObject *somSelf, octet doFree, somDestructCtrl *ctrl ) \
    { \
        SOM_DestructBegin( ctrl, doFree, cls ); \
        step( (char)( letter + 'a' - 'A' ) ); \
        SOM_DestructEnd( ctrl, doFree ); \
    }

CLASS_INIT( base, Base, 'B' )
CLASS_INIT( left, Left, 'L' )
CLASS_INIT( right, Right, 'R' )
CLASS_INIT( bottom, Bottom, 'M' )
CLASS_INIT( mixin, Mixin, 'X' )

/* TypeCode_print's text, caught through somSetOutChar. */
static char printed[256];

static int SOMLINK catch_char( char c )
{
    size_t n = strlen( printed );
    if( n + 1 < sizeof( printed ) ) { printed[n] = c; printed[n + 1] = '\0'; }
    return( 1 );
}

struct node { long count; struct node *next; };
struct mixed { char a; double b; short c; };
struct tagged { short _d; union { char a; double d; } _u; };

static void typecode_checks( void )
{
    Environment *ev = somGetGlobalEnvironment();
    TypeCode     node, mixed, tagged, color, copy, ptr;
    any          p;

    /* The Reference's example: nested calls, the outer one owns them. */
    node = TypeCodeNew( tk_struct, "node", "count", TypeCodeNew( tk_long ),
                        "next", TypeCodeNew( tk_pointer, TypeCodeNew( tk_self, "node" ) ), NULL );
    check( "TypeCodeNew: a self-referential struct",
           node && TypeCode_kind( node, ev ) == tk_struct && TypeCode_param_count( node, ev ) == 5 );
    check( "TypeCode_size / _alignment: struct node as this compiler lays it out",
           TypeCode_size( node, ev ) == (long)sizeof( struct node )
           && TypeCode_alignment( node, ev ) == (short)__alignof__( struct node ) );
    mixed = TypeCodeNew( tk_struct, "mixed", "a", TC_char, "b", TC_double, "c", TC_short, NULL );
    check( "TypeCode_size: char, double, short with padding",
           TypeCode_size( mixed, ev ) == (long)sizeof( struct mixed )
           && TypeCode_alignment( mixed, ev ) == (short)__alignof__( struct mixed ) );
    tagged = TypeCodeNew( tk_union, "tagged", TC_short,
                          TCREGULAR_CASE, 1L, "a", TC_char,
                          TCDEFAULT_CASE, 0L, "d", TC_double, NULL );
    check( "TypeCode_size: a union with its discriminator",
           TypeCode_param_count( tagged, ev ) == 8 && TypeCode_size( tagged, ev ) == (long)sizeof( struct tagged ) );
    check( "TypeCode_size: any and a sequence",
           TypeCode_size( TC_any, ev ) == (long)sizeof( any )
           && TypeCode_size( TypeCodeNew( tk_sequence, TC_long, 0L ), ev ) == (long)sizeof( SOMClassSequence ) );

    /* A parameter as an any: a string's address. */
    color = TypeCodeNew( tk_enum, "color", "red", "green", NULL );
    p = TypeCode_parameter( color, ev, 2 );
    check( "TypeCode_parameter: TC_string and the enumerator's name",
           ev->_major == NO_EXCEPTION && TypeCode_equal( p._type, ev, TC_string )
           && strcmp( *(string *)p._value, "green" ) == 0 );
    p = TypeCode_parameter( color, ev, 3 );
    check( "TypeCode_parameter: out of range raises TypeCode::Bounds",
           ev->_major == USER_EXCEPTION && strcmp( somExceptionId( ev ), ex_TypeCode_Bounds ) == 0
           && p._type == NULL );
    somExceptionFree( ev );

    /* A copy equals its original until its alignment changes, and
     * outlives it. */
    copy = TypeCode_copy( node, ev );
    check( "TypeCode_copy / _equal", copy && copy != node && TypeCode_equal( copy, ev, node ) );
    TypeCode_setAlignment( copy, ev, 16 );
    check( "TypeCode_setAlignment: the alignment counts in _equal",
           TypeCode_alignment( copy, ev ) == 16 && !TypeCode_equal( copy, ev, node ) );
    TypeCode_free( node, ev );
    check( "TypeCode_free: the copy lives on", TypeCode_size( copy, ev ) == (long)sizeof( struct node ) );

    /* Constants are shared and survive TypeCode_free. */
    TypeCode_free( TC_long, ev );
    check( "TC_ constants: shared, not freed", TC_long == TC_long && TypeCode_kind( TC_long, ev ) == tk_long );

    /* TypeCode_print writes the TypeCodeNew call that makes it. */
    ptr = TypeCodeNew( tk_pointer, TypeCodeNew( tk_string, 0L ) );
    somSetOutChar( catch_char );
    TypeCode_print( ptr, ev );
    somSetOutChar( 0 );
    check( "TypeCode_print: as a TypeCodeNew call",
           strcmp( printed, "TypeCodeNew (tk_pointer, TypeCodeNew (tk_string, 0))\n" ) == 0 );
    TypeCode_free( ptr, ev );
    TypeCode_free( copy, ev );
    TypeCode_free( mixed, ev );
    TypeCode_free( tagged, ev );
    TypeCode_free( color, ev );
}

/* A class of SOMClass named `name`, with `n` parents, and its own
 * initializer and destructor when given. */
static SOMClass *make( const char *name, SOMClass **parents, int n,
                       somMethodProc *init, somMethodProc *destruct )
{
    SOMClass        *cls = _somNew( SOMClassClassData.classObject );
    SOMClassSequence seq;
    seq._maximum = seq._length = n;
    seq._buffer = parents;
    _somInitMIClass( cls, 0, (zString)name, seq, 4, 4, 0, 1, 0 );
    if( init ) _somOverrideSMethod( cls, somIdFromString( "somDefaultInit" ), init );
    if( destruct ) _somOverrideSMethod( cls, somIdFromString( "somDestruct" ), destruct );
    _somClassReady( cls );
    return( cls );
}

static const char *run( SOMClass *cls )
{
    SOMObject *obj;
    trail[0] = '\0';
    obj = _somNew( cls );
    step( '|' );
    _somFree( obj );
    return( trail );
}

/* somConstructClass (round eight W6, both widths): the class init
 * routine is called once, with the parent class and the metaclass; a
 * class whose data structure holds its class object is built. */
static somClassDataStructure constructed;
static SOMClass *init_parent, *init_meta;
static int init_calls;

static void SOMLINK constructInit( SOMClass *parentClass, SOMClass *metaClass )
{
    init_calls++;
    init_parent = parentClass;
    init_meta = metaClass;
    constructed.classObject = parentClass;
}

/* The one method of the class somBuildClass makes from static class
 * information held anywhere (round twenty-nine). */
static long SOMLINK weigh( SOMObject *somSelf )
{
    (void)somSelf;
    return( 77 );
}
typedef long SOMLINK weigh_proc( SOMObject * );
struct built_class_data { SOMClass *classObject; somMToken weigh; };

static void kernel_checks( void )
{
    SOMClass *object = SOMObjectClassData.classObject, *meta = SOMClassClassData.classObject;
    zString argv[3];

    argv[0] = "c_som_test";
    argv[1] = "-somx";
    argv[2] = "-somw";
    somCheckArgs( 3, argv );
    check( "somCheckArgs: -somw sets SOM_WarnLevel, -somx nothing",
           SOM_WarnLevel == 1 && SOM_TraceLevel == 0 && SOM_AssertLevel == 0 );
    SOM_WarnLevel = 0;
    somConstructClass( constructInit, object, meta, &constructed );
    check( "somConstructClass: the init routine with the parent class and the metaclass",
           init_calls == 1 && init_parent == object && init_meta == meta && constructed.classObject == object );
    somConstructClass( constructInit, object, meta, &constructed );
    check( "somConstructClass: a built class is left alone", init_calls == 1 );
}

/* ---- The routines a program replaces -------------------------------- */
#define MODULE_TOKEN ( sizeof( somToken ) > 4 ? (somToken)(size_t)0x1234567890ULL : (somToken)0x123456 )
#define LOAD_MAJOR 2
#define LOAD_MINOR 3

static char *given;             /* memory anywhere, for what they give back */
static int dump_calls, dump_ok;
static SOMObject *dump_object;
static int error_calls, error_ok, error_line;
static size_t malloc_size;
static void *freed;
static int load_calls, load_ok, delete_calls, locate_calls, locate_ok;
static somToken deleted;
static SOMClassMgr *own_mgr;

static void SOMLINK dump_int( SOMObject *somSelf, long level )
{
    dump_calls++;
    dump_ok = somSelf == dump_object && level == 3;
}

static void SOMLINK catch_error( int code, zString file, int line )
{
    error_calls++;
    error_ok = code > 20000 && code % 10 == 9 && file != 0 && strcmp( file, __FILE__ ) == 0 && line == error_line;
}

static void * SOMLINK own_malloc( size_t size ) { malloc_size = size; return( given + 0x100 ); }

/* Counts the errors that say the runtime has no memory. */
#define OUT_OF_MEMORY 20099
static int memory_errors, other_errors;
static void SOMLINK count_error( int code, zString file, int line )
{
    (void)file; (void)line;
    if( code == OUT_OF_MEMORY ) memory_errors++; else other_errors++;
}

static void size_checks( void )
{
    somTD_SOMError *old_error = SOMError;
    size_t past = sizeof( size_t ) > 4 ? (size_t)0x100000030ULL : (size_t)0xC0000030UL;
    SOMClass *object = SOMObjectClassData.classObject;
    char *block = (char *)SOMMalloc( 16 );

    SOMError = count_error;
    check( "SOMMalloc of 1 GB: NULL and SOMError", SOMMalloc( 0x40000000 ) == 0 && memory_errors == 1 );
    check( "... and of a size whose low half would fit", SOMMalloc( past ) == 0 && memory_errors == 2 );
    check( "SOMCalloc, by its count and by its size", SOMCalloc( 0x40000000, 1 ) == 0 && SOMCalloc( 1, past ) == 0 && memory_errors == 4 );
    strcpy( block, "kept" );
    check( "SOMRealloc: the block stays as it was",
           SOMRealloc( block, 0x40000000 ) == 0 && SOMRealloc( block, past ) == 0 && memory_errors == 6 && strcmp( block, "kept" ) == 0 );
    check( "somAllocate", SOM_Resolve( object, SOMClass, somAllocate )( object, (long)past ) == 0 && memory_errors == 7 && other_errors == 0 );
    {
        size_t further = sizeof( size_t ) > 4 ? (size_t)0x200000030ULL : (size_t)0xC0000030UL;
        somToken result = (somToken)block;
        _somDispatch( object, &result, somIdFromString( "somAllocate" ), object, (long)further );
        check( "... and by somDispatch", result == 0 && memory_errors == 8 );
    }
    if( sizeof( size_t ) > 4 ) {
        somTD_SOMMalloc *old_malloc = SOMMalloc;
        void *p;
        malloc_size = 0;
        SOMMalloc = own_malloc;
        p = SOM_Resolve( object, SOMClass, somAllocate )( object, (long)past );
        SOMMalloc = old_malloc;
        check( "... which asks the program's own SOMMalloc for no less", p == 0 && malloc_size == 0 && memory_errors == 9 );
    } else {
        check( "... which asks the program's own SOMMalloc for no less (WE only)", 1 );
    }
    {
        /* Round fifty-two: somBuildClass took both sizes for another. */
        static somStaticClassInfo sci;
        static struct { SOMClass *classObject; } data;
        static char  *names[2] = { "TooBig", "SOMObject" };
        static somId  ids[2];
        int           before = other_errors;
        SOMClass     *over, *low;
        ids[0] = (somId)&names[0];
        ids[1] = (somId)&names[1];
        sci.layoutVersion = 1;
        sci.numParents = 1;
        sci.classId = ids[0];
        sci.parents = &ids[1];
        sci.cds = (void *)&data;
        sci.instanceDataSize = ( 16UL << 20 ) + 1;
        over = somBuildClass( -1, &sci, 1, 0 );
        sci.instanceDataSize = (unsigned long)past;
        low = somBuildClass( -1, &sci, 1, 0 );
        check( "somBuildClass: over 16 MB of data, and a size whose low half would fit, refused",
               over == 0 && low == 0 && data.classObject == 0 && other_errors == before + 2 );
    }
    SOMError = old_error;
    SOMFree( block );
    {
        /* Values whose low half another call would take: 48 bytes of data,
         * the class's first method, its first byte of data. */
        SOMClass *cls = _somNew( SOMClassClassData.classObject );
        size_t wide = sizeof( size_t ) > 4 ? (size_t)0x100000000ULL : (size_t)0xC0000000UL;
        somId id = 0;
        _somInitClass( cls, "Huge", object, (long)past, 0, 1, 0 );
        _somInitClass( cls, "Huge", object, 16, 0, 1, 0 );
        _somClassReady( cls );
        check( "somInitClass: more data than a class may have is refused", _somGetInstancePartSize( cls ) == 16 );
        check( "an index, an offset or a version too wide is none the class has",
               _somGetNthMethodInfo( cls, 0, &id ) != 0 && _somGetNthMethodInfo( cls, (long)wide, &id ) == 0
               && _somGetMemberToken( cls, 0, _somGetInstanceToken( cls ) ) != 0
               && _somGetMemberToken( cls, (long)wide, _somGetInstanceToken( cls ) ) == 0
               && _somCheckVersion( cls, 1, 0 ) && !_somCheckVersion( cls, (long)( wide + 1 ), 0 ) );
    }
    check( "the kernel's SOMDeleteModule: a handle it never gave is ERROR_INVALID_HANDLE", SOMDeleteModule( MODULE_TOKEN ) == 6 );
}

static void   SOMLINK own_free( void *p )       { freed = p; }

static zString SOMLINK own_init_name( void )
{
    strcpy( given, "OwnInit" );
    return( given );
}

/* Makes the class asked for, as its module's initialization would; the
 * strings are read after the handle is written, which lies beside them. */
static int SOMLINK own_load( zString className, zString fileName, zString functionName,
                             long majorVersion, long minorVersion, somToken *modHandle )
{
    SOMClass *parent = SOMObjectClassData.classObject, *cls;
    load_calls++;
    *modHandle = MODULE_TOKEN;
    load_ok = strcmp( className, "Located" ) == 0 && strcmp( fileName, "LOCATED.DLL" ) == 0
              && strcmp( functionName, "OwnInit" ) == 0 && majorVersion == LOAD_MAJOR && minorVersion == LOAD_MINOR;
    cls = _somNew( SOMClassClassData.classObject );
    _somInitClass( cls, "Located", parent, 0, 0, LOAD_MAJOR, LOAD_MINOR );
    _somClassReady( cls );
    return( 0 );
}

static int SOMLINK own_delete( somToken modHandle ) { delete_calls++; deleted = modHandle; return( 0 ); }

static zString SOMLINK own_locate( SOMClassMgr *somSelf, somId classId, long majorVersion, long minorVersion )
{
    locate_calls++;
    locate_ok = somSelf == own_mgr && strcmp( *classId, "Located" ) == 0
                && majorVersion == LOAD_MAJOR && minorVersion == LOAD_MINOR;
    strcpy( given + 0x40, "LOCATED.DLL" );
    return( given + 0x40 );
}

static void replaced_checks( void )
{
    somTD_SOMMalloc            *old_malloc = SOMMalloc;
    somTD_SOMFree              *old_free = SOMFree;
    somTD_SOMError             *old_error = SOMError;
    somTD_SOMOutCharRoutine    *old_out = SOMOutCharRoutine;
    somTD_SOMClassInitFuncName *old_name = SOMClassInitFuncName;
    somTD_SOMLoadModule        *old_load = SOMLoadModule;
    somTD_SOMDeleteModule      *old_delete = SOMDeleteModule;
    SOMClass *object = SOMObjectClassData.classObject, *manager = SOMClassMgrClassData.classObject, *cls;
    void     *p = 0;

    if( DosAllocMem( &p, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY ) != 0 ) {
        check( "DosAllocMem for the replaced routines", 0 );
        return;
    }
    given = p;

    cls = _somNew( SOMClassClassData.classObject );
    _somInitClass( cls, "Dumper", object, 0, 0, 1, 0 );
    _somOverrideSMethod( cls, somIdFromString( "somDumpSelfInt" ), (somMethodProc *)dump_int );
    _somClassReady( cls );
    dump_object = _somNew( cls );
    printed[0] = '\0';
    SOMOutCharRoutine = catch_char;
    _somDumpSelf( dump_object, 3 );
    SOMOutCharRoutine = old_out;
    check( "SOMOutCharRoutine: the program's gets somDumpSelf's text",
           strstr( printed, "An instance of class Dumper" ) != 0 );
    check( "somDumpSelfInt: a class's own, with the object and the level", dump_calls == 1 && dump_ok );
    printed[0] = '\0';
    _somFree( dump_object );

    SOMError = catch_error;
    error_line = __LINE__ + 1;
    SOM_Test( total < 0 );
    SOMError = old_error;
    check( "SOMError: the program's, with the code, the file and the line", error_calls == 1 && error_ok );

    SOMMalloc = own_malloc;
    SOMFree = own_free;
    p = SOM_Resolve( cls, SOMClass, somAllocate )( cls, 48 );
    SOM_Resolve( cls, SOMClass, somDeallocate )( cls, p );
    SOMMalloc = old_malloc;
    SOMFree = old_free;
    check( "SOMMalloc: the program's, its block whole from somAllocate", p == given + 0x100 && malloc_size >= 48 );
    check( "SOMFree: the program's, with that block", freed == p );

    /* A class manager that finds the file itself, and the program's own
     * way of loading and unloading it. */
    cls = _somNew( SOMClassClassData.classObject );
    _somInitClass( cls, "OwnMgr", manager, 0, 0, 1, 0 );
    _somOverrideSMethod( cls, somIdFromString( "somLocateClassFile" ), (somMethodProc *)own_locate );
    _somClassReady( cls );
    own_mgr = (SOMClassMgr *)_somNew( cls );
    SOMClassInitFuncName = own_init_name;
    SOMLoadModule = own_load;
    SOMDeleteModule = own_delete;
    check( "SOMClassInitFuncName: the program's name", strcmp( _somGetInitFunction( SOMClassMgrObject ), "OwnInit" ) == 0 );
    cls = _somFindClass( own_mgr, somIdFromString( "Located" ), LOAD_MAJOR, LOAD_MINOR );
    check( "somLocateClassFile: a class manager's own is asked for the file", locate_calls == 1 && locate_ok );
    check( "SOMLoadModule: the program's, with the names and versions beside its handle",
           load_calls == 1 && load_ok && cls != 0 && strcmp( _somGetName( cls ), "Located" ) == 0 );
    if( cls ) _somUnloadClassFile( SOMClassMgrObject, cls );
    check( "SOMDeleteModule: the program's, with the module's handle whole", delete_calls == 1 && deleted == MODULE_TOKEN );
    SOMClassInitFuncName = old_name;
    SOMLoadModule = old_load;
    SOMDeleteModule = old_delete;
    DosFreeMem( given );
}

#define ONE( p ) ( one[0] = (p), one )
#define TWO( p, q ) ( two[0] = (p), two[1] = (q), two )

int main( void )
{
    SOMClass *one[1], *two[2], *object;

    /* The data exports, through WrpSomDataExport. */
    check( "somEnvironmentNew is SOMClassMgrObject", somEnvironmentNew() == SOMClassMgrObject );
    object = SOMObjectClassData.classObject;
    check( "SOMObjectClassData", object != 0 && strcmp( _somGetName( object ), "SOMObject" ) == 0 );
    check( "SOMClassClassData", strcmp( _somGetClassName( SOMClassClassData.classObject ), "SOMClass" ) == 0 );
    check( "SOM_TraceLevel", SOM_TraceLevel == 0 );
    kernel_checks();
    /* Before any somSetOutChar, which gives this thread its own routine. */
    replaced_checks();
    size_checks();

    Base   = make( "Base", ONE( object ), 1, (somMethodProc *)baseInit, (somMethodProc *)baseDestruct );
    Left   = make( "Left", ONE( Base ), 1, (somMethodProc *)leftInit, (somMethodProc *)leftDestruct );
    Right  = make( "Right", ONE( Base ), 1, (somMethodProc *)rightInit, (somMethodProc *)rightDestruct );
    Bottom = make( "Bottom", TWO( Left, Right ), 2, (somMethodProc *)bottomInit, (somMethodProc *)bottomDestruct );
    Heir   = make( "Heir", ONE( Left ), 1, 0, 0 );
    Plain  = make( "Plain", ONE( object ), 1, 0, 0 );
    Mixin  = make( "Mixin", ONE( object ), 1, (somMethodProc *)mixinInit, (somMethodProc *)mixinDestruct );
    Combo  = make( "Combo", TWO( Plain, Mixin ), 2, 0, 0 );

    check( "Base: its own, then its own destructor", strcmp( run( Base ), "B|b" ) == 0 );
    check( "Left: Base first, destroyed last", strcmp( run( Left ), "BL|lb" ) == 0 );
    check( "the diamond: each class once, ancestors first", strcmp( run( Bottom ), "BLRM|mrlb" ) == 0 );
    check( "Heir: Left's inherited one hands over to the root", strcmp( run( Heir ), "BL|lb" ) == 0 );
    check( "Combo: Mixin's by the merge rule, the root walks", strcmp( run( Combo ), "X|x" ) == 0 );
    check( "Plain: nothing of its own, nothing to run", strcmp( run( Plain ), "|" ) == 0 );

    /* The Reference's other entries. */
    {
        static long   buffer[4];
        SOMObject    *made, *cast;
        somMethodData md;
        somId         id = somIdFromString( "somInit" );
        long          index;

        trail[0] = '\0';
        made = _somRenew( Base, buffer );
        check( "somRenew: in the caller's memory, initialized",
               made == (SOMObject *)buffer && strcmp( trail, "B" ) == 0 && somIsObj( made ) );
        check( "somRenewNoInit: no initializer",
               _somRenewNoInit( Base, buffer ) == (SOMObject *)buffer && strcmp( trail, "B" ) == 0 );
        index = _somGetMethodIndex( Base, id );
        check( "somGetMethodIndex / somGetNthMethodInfo",
               index >= 0 && strcmp( somStringFromId( _somGetNthMethodInfo( Base, index, 0 ) ), "somInit" ) == 0 );
        check( "somGetMethodData: the token and procedure",
               _somGetMethodData( Base, id, &md ) && md.mToken == SOMObjectClassData.somInit
               && md.method == somResolve( made, SOMObjectClassData.somInit ) );
        check( "somGetMemberToken: Base's first word",
               somDataResolve( made, _somGetMemberToken( Base, 0, _somGetInstanceToken( Base ) ) )
               == somDataResolve( made, _somGetInstanceToken( Base ) ) );
        cast = _somNew( Bottom );
        check( "somCastObj: the object answers as Left",
               _somCastObj( cast, Left ) && _somGetClass( cast ) == Left );
        check( "somResetObj: as Bottom again", _somResetObj( cast ) && _somGetClass( cast ) == Bottom );
        _somFree( cast );
        {
            SOMClassSequence parents = _somGetParents( Bottom );
            somOffsets offsets = __get_somInstanceDataOffsets( Bottom );
            SOMClassSequence none = _somGetParents( SOMObjectClassData.classObject );
            check( "somGetParents: left to right (a sequence by value)",
                   parents._length == 2 && parents._buffer[0] == Left && parents._buffer[1] == Right );
            check( "somGetParents: none for SOMObject", none._length == 0 );
            check( "_get_somInstanceDataOffsets: Bottom's own data last",
                   offsets._length >= 2 && offsets._buffer[offsets._length - 1].cls == Bottom
                   && offsets._buffer[offsets._length - 1].offset > 0 );
            check( "somGetRelatedClasses: no affinity group without a class file",
                   _somGetRelatedClasses( SOMClassMgrObject, Base ) == NULL );
            SOMFree( parents._buffer );
            SOMFree( offsets._buffer );
        }
        {
            PVOID high = 0;
            if( DosAllocMem( &high, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY ) == 0 ) {
                SOMObject *renewed;
                trail[0] = '\0';
                seen_self = 0;
                renewed = _somRenew( Base, high );
                check( "somRenew in OBJ_ANY memory: the object where it was put", renewed == (SOMObject *)high );
                check( "... its class's initializer sees it there", seen_self == (SOMObject *)high && strcmp( trail, "B" ) == 0 );
                DosFreeMem( high );
            } else {
                check( "DosAllocMem( OBJ_ANY )", 0 );
            }
        }
        /* Round twenty-six (ADR-0213 stage 5d): a SOM call's memory where
         * the program has it. In a WE program the block is in the
         * reservation area (WRP_OBJ_AREA), which has no 32-bit address;
         * in a 32-bit one it is any memory, and the answers are the same. */
        {
            char *far = 0;
            ULONG where = sizeof( void * ) == 8 ? WRP_OBJ_AREA : 0;
            if( DosAllocMem( (PPVOID)&far, 0x10000, PAG_COMMIT | PAG_READ | PAG_WRITE | where ) == 0 ) {
                SOMClass        **parents = (SOMClass **)( far + 0x100 );
                char             *name = far + 0x200, *sub = far + 0x280;
                SOMObject        *big = (SOMObject *)( far + 0x1000 ), *low, *made, *deep;
                SOMClass         *Big = _somNew( SOMClassClassData.classObject );
                SOMClass         *Deep = _somNew( SOMClassClassData.classObject );
                SOMClassSequence  seq;
                somId             id;
                char             *at_far, *at_low;

                /* Its name and its parents read from there. */
                strcpy( name, "BigFar" );
                strcpy( sub, "DeepFar" );
                parents[0] = Base;
                seq._maximum = seq._length = 1;
                seq._buffer = parents;
                _somInitMIClass( Big, 0, name, seq, 1024, 8, 0, 1, 0 );
                _somClassReady( Big );
                parents[0] = Big;
                _somInitMIClass( Deep, 0, sub, seq, 512, 8, 0, 1, 0 );
                _somClassReady( Deep );
                check( "a class named and derived from memory anywhere",
                       strcmp( _somGetName( Big ), "BigFar" ) == 0 && _somDescendedFrom( Deep, Base )
                       && _somGetInstanceSize( Deep ) >= 1536 );

                /* An object longer than a page's part, placed there. */
                trail[0] = '\0';
                seen_self = 0;
                made = _somRenew( Big, big );
                check( "somRenew: a long object where it was put, initialized there",
                       made == big && seen_self == big && strcmp( trail, "B" ) == 0 && somIsObj( big )
                       && _somGetClass( big ) == Big && _somIsA( big, Base ) );
                low = _somNew( Deep );
                deep = _somRenew( Deep, far + 0x4000 );
                at_far = (char *)somDataResolve( deep, _somGetInstanceToken( Deep ) );
                at_low = (char *)somDataResolve( low, _somGetInstanceToken( Deep ) );
                check( "somDataResolve: the same place in an object anywhere",
                       deep == (SOMObject *)( far + 0x4000 ) && at_low - (char *)low >= 1024
                       && at_far - (char *)deep == at_low - (char *)low );
                at_far[0] = 'x';
                at_far[511] = 'y';
                check( "somRenewNoInitNoZero: the object's bytes left as they are",
                       _somRenewNoInitNoZero( Deep, deep ) == deep && at_far[0] == 'x' && at_far[511] == 'y'
                       && _somGetClass( deep ) == Deep );
                _somFree( low );

                /* A string there as an id. */
                strcpy( far + 0x300, "somInit" );
                id = somIdFromString( far + 0x300 );
                check( "somIdFromString: a string anywhere",
                       id != 0 && strcmp( somStringFromId( id ), "somInit" ) == 0 && _somGetMethodIndex( Base, id ) >= 0 );

                /* A somVaBuf whose header and arguments are there. */
                {
                    long     *n = (long *)( far + 0x400 );
                    va_list  *args = (va_list *)( far + 0x500 );
                    somVaBuf  vb = somVaBuf_create( far + 0x600, 64 );
                    *n = 0x12345678;
                    check( "somVaBuf: its header, an argument and the va_list anywhere",
                           vb == (somVaBuf)( far + 0x600 ) && somVaBuf_add( vb, (char *)&big, tk_pointer ) == 1
                           && somVaBuf_add( vb, (char *)n, tk_long ) == 1
                           && ( somVaBuf_get_valist( vb, args ), somvalistGetTarget( *args ) == (unsigned long)big ) );
                    somvalistSetTarget( *args, (unsigned long)deep );
                    check( "somvalistSetTarget / GetTarget: an object anywhere, whole",
                           somvalistGetTarget( *args ) == (unsigned long)deep );
                    somVaBuf_destroy( vb );
                }

                /* A string there, printed. */
                strcpy( far + 0x700, "from afar" );
                printed[0] = '\0';
                somSetOutChar( catch_char );
                somPrintf( "<%s>", far + 0x700 );
                somSetOutChar( 0 );
                check( "somPrintf: a string anywhere", strcmp( printed, "<from afar>" ) == 0 );
                printed[0] = '\0';

                /* Round twenty-nine: the calls round twenty-six left to
                 * indirect tests, their memory there too. */
                {
                    Environment   *fev = (Environment *)( far + 0x2000 );
                    void          *value = SOMMalloc( 8 );
                    somToken      *fret = (somToken *)( far + 0x2FFC );     /* across two pages */
                    somMethodData *fmd = (somMethodData *)( far + 0x2100 );
                    va_list       *fargs = (va_list *)( far + 0x2200 );
                    somVaBuf       fvb = somVaBuf_create( far + 0x2300, 64 );
                    somId          nameId = somIdFromString( "somGetClassName" );
                    any           *fp = (any *)( far + 0x2500 );
                    TypeCode       pt;

                    memset( fev, 0, sizeof( *fev ) );
                    strcpy( far + 0x2400, "::Far::Failure" );
                    somSetException( fev, USER_EXCEPTION, far + 0x2400, value );
                    check( "somSetException: an Environment and a name anywhere",
                           fev->_major == USER_EXCEPTION && strcmp( somExceptionId( fev ), "::Far::Failure" ) == 0
                           && somExceptionValue( fev ) == value );
                    somExceptionFree( fev );
                    check( "somExceptionFree: cleared there", fev->_major == NO_EXCEPTION );

                    *fret = 0;
                    check( "somDispatch of a root method: its result's place anywhere",
                           _somDispatch( big, fret, nameId, big ) && *fret && strcmp( (char *)*fret, "BigFar" ) == 0 );
                    somVaBuf_add( fvb, (char *)&big, tk_pointer );
                    somVaBuf_get_valist( fvb, fargs );
                    *fret = 0;
                    check( "somApply of one: its method data and arguments there too",
                           _somGetMethodData( Big, nameId, fmd ) && somApply( big, fret, fmd, *fargs )
                           && *fret && strcmp( (char *)*fret, "BigFar" ) == 0 );
                    somVaBuf_destroy( fvb );

                    strcpy( far + 0x2600, "FarPoint" );
                    strcpy( far + 0x2610, "x" );
                    strcpy( far + 0x2620, "y" );
                    pt = TypeCodeNew( tk_struct, far + 0x2600, far + 0x2610, TypeCodeNew( tk_long ),
                                      far + 0x2620, TypeCodeNew( tk_short ), NULL );
                    *fp = TypeCode_parameter( pt, fev, 3 );
                    check( "TypeCodeNew / TypeCode_parameter: names anywhere, an Environment there",
                           pt && fev->_major == NO_EXCEPTION && TypeCode_param_count( pt, fev ) == 5
                           && TypeCode_equal( fp->_type, fev, TC_string ) && strcmp( *(string *)fp->_value, "y" ) == 0 );
                    *fp = TypeCode_parameter( pt, fev, 9 );
                    check( "TypeCode_parameter: its exception raised in an Environment anywhere",
                           fev->_major == USER_EXCEPTION && strcmp( somExceptionId( fev ), ex_TypeCode_Bounds ) == 0 );
                    somExceptionFree( fev );
                    TypeCode_free( pt, fev );
                }
                {
                    /* A class from static class information held there:
                     * the structure, its ids and their strings, its
                     * parents' list, its method table and class data. */
                    somStaticClassInfo       *sci = (somStaticClassInfo *)( far + 0x3000 );
                    somStaticMethod_t        *smt = (somStaticMethod_t *)( far + 0x3200 );
                    struct built_class_data  *cds = (struct built_class_data *)( far + 0x3300 );
                    char                    **strings = (char **)( far + 0x3400 );
                    somId                    *ids = (somId *)( far + 0x3440 );
                    SOMClass                 *Built;
                    SOMObject                *one_built;

                    strcpy( far + 0x3500, "BuiltFar" );
                    strcpy( far + 0x3510, "SOMObject" );
                    strcpy( far + 0x3520, "weigh" );
                    strings[0] = far + 0x3500;
                    strings[1] = far + 0x3510;
                    strings[2] = far + 0x3520;
                    ids[0] = (somId)&strings[0];
                    ids[1] = (somId)&strings[1];
                    ids[2] = (somId)&strings[2];
                    memset( sci, 0, sizeof( *sci ) );
                    memset( smt, 0, sizeof( *smt ) );
                    memset( cds, 0, sizeof( *cds ) );
                    sci->layoutVersion = 1;
                    sci->numStaticMethods = 1;
                    sci->majorVersion = 1;
                    sci->instanceDataSize = 8;
                    sci->maxMethods = 1;
                    sci->numParents = 1;
                    sci->classId = ids[0];
                    sci->parents = &ids[1];
                    sci->cds = cds;
                    sci->smt = smt;
                    smt->classData = &cds->weigh;
                    smt->methodId = &ids[2];
                    smt->method = (somMethodProc *)weigh;
                    Built = somBuildClass( -1, sci, 1, 0 );
                    check( "somBuildClass: its static class information anywhere",
                           Built != 0 && cds->classObject == Built && cds->weigh != 0
                           && strcmp( _somGetName( Built ), "BuiltFar" ) == 0 && _somDescendedFrom( Built, object ) );
                    one_built = Built ? _somNew( Built ) : 0;
                    check( "... its method resolved by the token written there",
                           one_built && ( (weigh_proc *)somResolve( one_built, cds->weigh ) )( one_built ) == 77 );
                    if( one_built ) _somFree( one_built );
                }
                /* Round forty-six: more addresses inside one block than
                 * Warpine has stand-ins for (65536): what a call was
                 * given is let go of when it returns, what SOM keeps
                 * (the object there, its class data) is not. */
                {
                    char *many = 0;
                    if( DosAllocMem( (PPVOID)&many, MANY * 8, PAG_COMMIT | PAG_READ | PAG_WRITE | where ) == 0 ) {
                        char **ids = (char **)many;     /* each a somId: the place of a string's pointer */
                        ULONG  i, same = 0, asked = 0;
                        for( i = 0; i < MANY; i++ ) ids[i] = (char *)"somInit";
                        for( i = 0; i < MANY; i += 2 )
                            if( somCompareIds( (somId)&ids[i], (somId)&ids[i + 1] ) == 1 ) same++;   /* a refused call's code is not 1 */
                        check( "somCompareIds: every id of a block, each at its address", same == MANY / 2 );
                        /* No bus is open: the handle is what is wrong,
                         * never the strings. */
                        for( i = 0; i < MANY; i += 2 )
                            if( WrpBusReplyError( 0, 0, (PCSZ)&ids[i], (PCSZ)&ids[i + 1] ) == ERROR_INVALID_HANDLE ) asked++;
                        check( "WrpBusReplyError: as many addresses", asked == MANY / 2 );
                        DosFreeMem( many );
                    } else {
                        check( "DosAllocMem for many ids", 0 );
                    }
                    check( "... and the objects there are what they were",
                           somIsObj( big ) && _somGetClass( big ) == Big && strcmp( _somGetClassName( big ), "BigFar" ) == 0
                           && somIsObj( deep ) && _somIsA( deep, Big )
                           && (char *)somDataResolve( deep, _somGetInstanceToken( Deep ) ) == at_far && at_far[0] == 'x' );
                }
                DosFreeMem( far );
            } else {
                check( "DosAllocMem for the SOM calls' memory", 0 );
            }
        }
        check( "somGetInitFunction", strcmp( _somGetInitFunction( SOMClassMgrObject ), "SOMInitModule" ) == 0 );
        check( "somMainProgram", SOM_MainProgram() == SOMClassMgrObject );
        SOM_Test( total > 0 );
        SOM_TestC( 0 );
        SOM_Assert( 1, 20012 );
        check( "SOM_Test / SOM_TestC / SOM_Assert: quiet at the default levels", 1 );
        typecode_checks();
        somEnvironmentEnd();
    }

    printf( "c_som_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
