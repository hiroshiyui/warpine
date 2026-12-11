/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * som_ir_test - the SOM Interface Repository (ADR-0145): the descriptions
 * of zoo.idl (zoo.ir) and of the SOM root classes (the SDK's som.ir),
 * read through Repository as SOMIR lists them (CONFIG.SYS's SET SOMIR):
 * lookups by id and by name, contents, inherited contents, descriptions,
 * modifiers, constants, the class manager's somInterfaceRepository and
 * somLocateClassFile (the dllname modifier), and a definition both files
 * hold seen once. Prints ok / FAIL lines.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <som.h>
#include <repostry.h>
#include <moduledf.h>
#include <intfacdf.h>
#include <operatdf.h>
#include <constdef.h>
#include <typedef.h>

static int passed, total;

static void check( int ok, const char *what )
{
    total++;
    if( ok ) passed++;
    printf( "%s %s\n", ok ? "ok" : "FAIL", what );
}

static int is_named( SOMObject *o, const char *cls, const char *name, Environment *ev )
{
    return( o != NULL && strcmp( SOMObject_somGetClassName( o ), cls ) == 0
            && strcmp( Contained__get_name( (Contained *)o, ev ), name ) == 0 );
}

static void free_all( _IDL_SEQUENCE_Contained *s )
{
    unsigned long i;
    for( i = 0; i < s->_length; i++ ) SOMObject_somFree( s->_buffer[i] );
    SOMFree( s->_buffer );
}

/* A repository file (Warpine's format, src/somidl/ir.rs) of module
 * records: each { name, id, defined_in } as offsets into `strings`. */
static void write_modules( const char *path, const unsigned long (*mods)[3], unsigned long n, const char *strings,
                           unsigned long nstrings )
{
    unsigned long head[6], rec[6], i;
    FILE *f = fopen( path, "wb" );
    if( f == NULL ) return;
    memcpy( head, "WRPIR\x1a\0\0", 8 );
    head[2] = 1;                       /* version */
    head[3] = n;                       /* records */
    head[4] = 6 * 4 + n * 6 * 4;       /* where the strings start */
    head[5] = nstrings;
    fwrite( head, 4, 6, f );
    for( i = 0; i < n; i++ ) {
        rec[0] = 6;                    /* words */
        rec[1] = 1;                    /* a module */
        rec[2] = mods[i][0];
        rec[3] = mods[i][1];
        rec[4] = mods[i][2];
        rec[5] = 0;                    /* modifiers */
        fwrite( rec, 4, 6, f );
    }
    fwrite( strings, 1, nstrings, f );
    fclose( f );
}

/* A file's bytes, read back (at most cap). */
static unsigned long read_all( const char *path, unsigned char *buf, unsigned long cap )
{
    unsigned long n = 0;
    FILE *f = fopen( path, "rb" );
    if( f == NULL ) return( 0 );
    n = (unsigned long)fread( buf, 1, cap, f );
    fclose( f );
    return( n );
}

static void write_bytes( const char *path, const unsigned char *buf, unsigned long len )
{
    FILE *f = fopen( path, "wb" );
    if( f == NULL ) return;
    fwrite( buf, 1, len, f );
    fclose( f );
}

/* Code review 2026-12-04: malformed files whose modules contain each
 * other (C:\LOOP.IR) or themselves (C:\SELF.IR) made lookup_name recurse
 * without end. CONFIG.SYS lists both; the program writes them first. */
static int loops_mode( void )
{
    static const char loop_strings[] = "\0A\0::A\0B\0::B";        /* A 1, ::A 3, B 7, ::B 9 */
    static const unsigned long loop[2][3] = { { 1, 3, 9 }, { 7, 9, 3 } };
    static const char self_strings[] = "\0S\0::S";                /* S 1, ::S 3 */
    static const unsigned long self[1][3] = { { 1, 3, 3 } };
    Environment *ev = somGetGlobalEnvironment();
    Repository *repo;
    SOMObject *a;
    _IDL_SEQUENCE_Contained seq;
    write_modules( "C:\\LOOP.IR", loop, 2, loop_strings, sizeof( loop_strings ) );
    write_modules( "C:\\SELF.IR", self, 1, self_strings, sizeof( self_strings ) );
    /* Stored data is untrusted input (ADR-0191 rule 9): a well-formed
     * file of module C cut short, and one of module D whose record count
     * runs past its end. */
    {
        static const char c_strings[] = "\0C\0::C", d_strings[] = "\0D\0::D";
        static const unsigned long one[1][3] = { { 1, 3, 0 } };
        unsigned char buf[256];
        unsigned long len;
        write_modules( "C:\\CUT.IR", one, 1, c_strings, sizeof( c_strings ) );
        len = read_all( "C:\\CUT.IR", buf, sizeof( buf ) );
        if( len > 3 ) write_bytes( "C:\\CUT.IR", buf, len - 3 );
        write_modules( "C:\\JUNK.IR", one, 1, d_strings, sizeof( d_strings ) );
        len = read_all( "C:\\JUNK.IR", buf, sizeof( buf ) );
        if( len > 16 ) { buf[12] = buf[13] = buf[14] = 0xFF; buf[15] = 0x7F; write_bytes( "C:\\JUNK.IR", buf, len ); }
    }
    repo = RepositoryNew();
    a = (SOMObject *)Repository_lookup_id( repo, ev, "::A" );
    check( is_named( a, "ModuleDef", "A", ev ), "loops: module A of a file whose modules hold each other" );
    if( a ) {
        seq = Container_lookup_name( (Container *)a, ev, "A", -1, "all", FALSE );
        check( seq._length == 1, "loops: lookup_name through the cycle ends, A found once" );
        free_all( &seq );
        seq = Container_lookup_name( (Container *)a, ev, "nothing", 1000000, "all", FALSE );
        check( seq._length == 0, "loops: lookup_name a million levels deep ends" );
        free_all( &seq );
        SOMObject_somFree( a );
    }
    check( Repository_lookup_id( repo, ev, "::S" ) == NULL, "loops: a file with a module holding itself refused" );
    check( Repository_lookup_id( repo, ev, "::C" ) == NULL, "loops: a file cut short refused" );
    check( Repository_lookup_id( repo, ev, "::D" ) == NULL, "loops: a file whose record count runs past its end refused" );
    printf( "som_ir_test: loops done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}

int main( int argc, char **argv )
{
    Environment *ev = somGetGlobalEnvironment();
    SOMClassMgr *mgr = somEnvironmentNew();
    Repository *repo;
    SOMObject *o, *other;
    InterfaceDef *animal;
    _IDL_SEQUENCE_Contained seq;
    _IDL_SEQUENCE_RepositoryId bases;
    _IDL_SEQUENCE_Container in;
    _IDL_SEQUENCE_ContainerDescription cds;
    Description d;
    string mod;
    unsigned long i;

    if( argc > 1 && strcmp( argv[1], "loops" ) == 0 ) return( loops_mode() );

    /* No repository until the program has the class. */
    check( __get_somInterfaceRepository( mgr ) == NULL, "somInterfaceRepository is NULL without the class" );
    repo = RepositoryNew();
    check( repo != NULL, "RepositoryNew" );
    other = (SOMObject *)__get_somInterfaceRepository( mgr );
    check( other != NULL && other != (SOMObject *)repo
           && strcmp( SOMObject_somGetClassName( other ), "Repository" ) == 0,
           "somInterfaceRepository makes a Repository once the class is made" );
    if( other ) SOMObject_somFree( other );

    /* somLocateClassFile reads the class's dllname modifier. */
    mod = _somLocateClassFile( mgr, somIdFromString( "Zoo::Animal" ), 0, 0 );
    check( mod != NULL && strcmp( mod, "zoo.dll" ) == 0, "somLocateClassFile: Animal's dllname, zoo.dll" );
    SOMFree( mod );
    mod = _somLocateClassFile( mgr, somIdFromString( "Zoo::Bird" ), 0, 0 );
    check( mod != NULL && strcmp( mod, "Zoo::Bird" ) == 0, "somLocateClassFile: without one, the class's name" );
    SOMFree( mod );

    /* An interface by its RepositoryId. */
    animal = (InterfaceDef *)Repository_lookup_id( repo, ev, "::Zoo::Animal" );
    check( is_named( animal, "InterfaceDef", "Animal", ev ), "lookup_id finds ::Zoo::Animal, an InterfaceDef" );
    if( animal == NULL ) goto done;
    check( strcmp( Contained__get_id( animal, ev ), "::Zoo::Animal" ) == 0
           && strcmp( Contained__get_defined_in( animal, ev ), "::Zoo" ) == 0, "its id and defined_in" );
    bases = InterfaceDef__get_base_interfaces( animal, ev );
    check( bases._length == 1 && strcmp( bases._buffer[0], "::SOMObject" ) == 0, "its base interface is ::SOMObject" );
    check( TypeCode_kind( InterfaceDef__get_instanceData( animal, ev ), ev ) == tk_struct
           && TypeCode_param_count( InterfaceDef__get_instanceData( animal, ev ), ev ) == 3,
           "its instance data: a struct of one member" );
    check( Contained__get_somModifiers( animal, ev )._length >= 3, "its SOM modifiers" );
    check( Repository_lookup_id( repo, ev, "::Zoo::Nowhere" ) == NULL, "lookup_id of an unknown id: NULL" );

    /* Modifiers by id. */
    mod = Repository_lookup_modifier( repo, ev, "::Zoo::Animal", "dllname" );
    check( mod != NULL && strcmp( mod, "zoo.dll" ) == 0, "lookup_modifier: dllname = zoo.dll" );
    SOMFree( mod );
    mod = Repository_lookup_modifier( repo, ev, "::Zoo::Animal::feed", "method" );
    check( mod != NULL && *mod == '\0', "lookup_modifier: a modifier without a value is \"\"" );
    SOMFree( mod );
    check( Repository_lookup_modifier( repo, ev, "::Zoo::Animal", "nothing" ) == NULL, "lookup_modifier of none: NULL" );

    /* Contents: the operations (an attribute's accessors too). */
    seq = Container_contents( animal, ev, "OperationDef", TRUE );
    check( seq._length == 5, "Animal holds 5 operations (feed, sleep and the accessors)" );
    free_all( &seq );
    seq = Container_contents( animal, ev, "AttributeDef", TRUE );
    check( seq._length == 2 && is_named( (SOMObject *)seq._buffer[0], "AttributeDef", "name", ev ), "and 2 attributes" );
    if( seq._length == 2 ) {
        check( AttributeDef__get_mode( seq._buffer[1], ev ) == AttributeDef_READONLY, "kind is readonly" );
        check( TypeCode_kind( AttributeDef__get_type( seq._buffer[1], ev ), ev ) == tk_enum, "of an enum type" );
    }
    free_all( &seq );

    /* Inherited contents: Bird's own, then Animal's and SOMObject's. */
    o = (SOMObject *)Repository_lookup_id( repo, ev, "::Zoo::Bird" );
    seq = Container_contents( (Container *)o, ev, "OperationDef", TRUE );
    check( seq._length == 1 && is_named( (SOMObject *)seq._buffer[0], "OperationDef", "fly", ev ), "Bird's own operation: fly" );
    free_all( &seq );
    seq = Container_contents( (Container *)o, ev, "OperationDef", FALSE );
    check( seq._length > 6, "with inherited ones: Animal's and SOMObject's (from som.ir)" );
    free_all( &seq );
    if( o ) SOMObject_somFree( o );

    /* An operation's description. */
    seq = Container_lookup_name( animal, ev, "feed", 1, "OperationDef", TRUE );
    check( seq._length == 1, "lookup_name finds feed" );
    if( seq._length == 1 ) {
        OperationDescription *od;
        d = Contained_describe( seq._buffer[0], ev );
        od = (OperationDescription *)d.value._value;
        check( strcmp( d.name, "OperationDescription" ) == 0 && od != NULL, "describe: an OperationDescription" );
        if( od ) {
            check( TypeCode_kind( od->result, ev ) == tk_long && od->mode == OperationDef_NORMAL, "a long result, normal" );
            check( od->contexts._length == 1 && strcmp( od->contexts._buffer[0], "ZOO" ) == 0, "its context ZOO" );
            check( od->parameter._length == 3
                   && od->parameter._buffer[0].mode == ParameterDef_IN
                   && od->parameter._buffer[1].mode == ParameterDef_INOUT
                   && od->parameter._buffer[2].mode == ParameterDef_OUT, "three parameters: in, inout, out" );
            check( od->parameter._length == 3 && TypeCode_kind( od->parameter._buffer[0].type, ev ) == tk_long
                   && TypeCode_kind( od->parameter._buffer[1].type, ev ) == tk_struct
                   && TypeCode_kind( od->parameter._buffer[2].type, ev ) == tk_string, "of long (Count), struct and string" );
            check( od->exceptions._length == 1 && strcmp( od->exceptions._buffer[0].name, "Escaped" ) == 0
                   && TypeCode_kind( od->exceptions._buffer[0].type, ev ) == tk_struct, "it raises Escaped" );
            SOMFree( od->parameter._buffer );
            SOMFree( od->exceptions._buffer );
        }
        SOMFree( d.value._value );
        in = Contained_within( seq._buffer[0], ev );
        check( in._length == 1 && is_named( (SOMObject *)in._buffer[0], "InterfaceDef", "Animal", ev ), "within: Animal" );
        for( i = 0; i < in._length; i++ ) SOMObject_somFree( in._buffer[i] );
        SOMFree( in._buffer );
    }
    free_all( &seq );
    seq = Container_lookup_name( animal, ev, "sleep", 1, "OperationDef", TRUE );
    check( seq._length == 1 && OperationDef__get_mode( seq._buffer[0], ev ) == OperationDef_ONEWAY, "sleep is oneway" );
    free_all( &seq );

    /* describe_interface: operations and attributes, inherited too. */
    {
        FullInterfaceDescription f = InterfaceDef_describe_interface( animal, ev );
        check( strcmp( f.name, "Animal" ) == 0 && f.operation._length > 5 && f.attributes._length == 2,
               "describe_interface: Animal's operations (with SOMObject's) and attributes" );
        SOMFree( f.operation._buffer );
        SOMFree( f.attributes._buffer );
        Repository_release_cache( repo, ev );
    }

    /* Names searched from the repository, at every level. */
    seq = Container_lookup_name( repo, ev, "Tag", -1, "TypeDef", FALSE );
    check( seq._length == 1 && TypeCode_kind( TypeDef__get_type( seq._buffer[0], ev ), ev ) == tk_struct,
           "lookup_name of Tag, at all levels: a struct TypeDef" );
    free_all( &seq );
    seq = Container_lookup_name( repo, ev, "Tag", 1, "all", FALSE );
    check( seq._length == 0, "but not at the first level" );
    free_all( &seq );
    seq = Container_lookup_name( repo, ev, "SOMObject", 1, "InterfaceDef", TRUE );
    check( seq._length == 1, "SOMObject, in both files, is found once" );
    free_all( &seq );

    /* Constants. */
    o = (SOMObject *)Repository_lookup_id( repo, ev, "::Zoo::LEGS" );
    check( is_named( o, "ConstantDef", "LEGS", ev ) && *(long *)ConstantDef__get_value( (ConstantDef *)o, ev )._value == 4,
           "the constant LEGS is 4" );
    if( o ) SOMObject_somFree( o );
    o = (SOMObject *)Repository_lookup_id( repo, ev, "::Zoo::HOME" );
    check( o != NULL && strcmp( *(string *)ConstantDef__get_value( (ConstantDef *)o, ev )._value, "Ark" ) == 0,
           "the constant HOME is \"Ark\"" );
    if( o ) SOMObject_somFree( o );

    /* A module's described contents, limited in number. */
    o = (SOMObject *)Repository_lookup_id( repo, ev, "::Zoo" );
    check( is_named( o, "ModuleDef", "Zoo", ev ), "the module Zoo" );
    cds = Container_describe_contents( (Container *)o, ev, "all", TRUE, 3 );
    check( cds._length == 3 && strcmp( cds._buffer[0].name, "TypeDescription" ) == 0
           && is_named( (SOMObject *)cds._buffer[0].contained_object, "TypeDef", "Count", ev ),
           "describe_contents: three, the first the TypeDef Count" );
    for( i = 0; i < cds._length; i++ ) {
        SOMFree( cds._buffer[i].value._value );
        SOMObject_somFree( cds._buffer[i].contained_object );
    }
    SOMFree( cds._buffer );
    if( o ) SOMObject_somFree( o );
    seq = Container_contents( repo, ev, "ModuleDef", TRUE );
    check( seq._length == 1 && is_named( (SOMObject *)seq._buffer[0], "ModuleDef", "Zoo", ev ), "the repository's one module" );
    free_all( &seq );

    SOMObject_somFree( animal );
done:
    SOMObject_somFree( repo );
    printf( "som_ir_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
