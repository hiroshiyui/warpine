/* SPDX-License-Identifier: GPL-3.0-or-later */
/* operatdf.c - OperationDef (ADR-0145): an operation's result, mode and
 * contexts; its description gathers its parameters' and its exceptions'
 * descriptions, from objects kept until Repository's release_cache. The
 * code is Warpine's own. */
#include <string.h>
#include "operatdf.ih"
#include "irint.h"

static void free_contexts( _IDL_SEQUENCE_ContextIdentifier *c )
{
    unsigned long i;
    for( i = 0; i < c->_length; i++ ) SOMFree( c->_buffer[i] );
    SOMFree( c->_buffer );
    memset( c, 0, sizeof( *c ) );
}

SOM_Scope void SOMLINK opdf__set_result( OperationDef *somSelf, Environment *ev, TypeCode result )
{
    OperationDefData *somThis = OperationDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->result );
    somThis->result = wrp_ir_tc_dup( result );
}

SOM_Scope void SOMLINK opdf__set_contexts( OperationDef *somSelf, Environment *ev, _IDL_SEQUENCE_ContextIdentifier c )
{
    OperationDefData *somThis = OperationDefGetData( somSelf );
    unsigned long i;
    (void)ev;
    free_contexts( &somThis->contexts );
    somThis->contexts._buffer = (ContextIdentifier *)SOMMalloc( ( c._length + 1 ) * sizeof( ContextIdentifier ) );
    if( somThis->contexts._buffer == NULL ) return;
    for( i = 0; i < c._length; i++ ) somThis->contexts._buffer[i] = wrp_ir_strdup( c._buffer[i] );
    somThis->contexts._maximum = somThis->contexts._length = c._length;
}

SOM_Scope Description SOMLINK opdf_describe( OperationDef *somSelf, Environment *ev )
{
    OperationDefData *somThis = OperationDefGetData( somSelf );
    Description d = wrp_ir_description( "OperationDescription", sizeof( OperationDescription ) );
    OperationDescription *x = (OperationDescription *)d.value._value;
    _IDL_SEQUENCE_Contained params;
    const IrRec *r;
    unsigned long i;
    if( x == NULL ) return( d );
    x->name = Contained__get_name( somSelf, ev );
    x->id = Contained__get_id( somSelf, ev );
    x->defined_in = Contained__get_defined_in( somSelf, ev );
    x->result = somThis->result;
    x->mode = somThis->mode;
    x->contexts = somThis->contexts;
    /* The parameters, in order. */
    params = Container_contents( somSelf, ev, "ParameterDef", 1 );
    x->parameter._buffer = (ParameterDescription *)SOMMalloc( ( params._length + 1 ) * sizeof( ParameterDescription ) );
    for( i = 0; i < params._length; i++ ) {
        Description pd = Contained_describe( params._buffer[i], ev );
        wrp_ir_cache( (SOMObject *)params._buffer[i] );
        if( x->parameter._buffer && pd.value._value ) {
            x->parameter._buffer[x->parameter._length++] = *(ParameterDescription *)pd.value._value;
        }
        SOMFree( pd.value._value );
    }
    x->parameter._maximum = x->parameter._length;
    SOMFree( params._buffer );
    /* The exceptions it raises, from its record. */
    r = wrp_ir_find( x->id );
    if( r != NULL ) {
        IrCur c = { r, 0, 0 };
        unsigned long n;
        wrp_ir_skip_tc( &c );
        wrp_ir_word( &c );
        for( n = wrp_ir_word( &c ), i = 0; i < n && !c.bad; i++ ) wrp_ir_string( &c );
        n = wrp_ir_word( &c );
        x->exceptions._buffer = (ExceptionDescription *)SOMMalloc( ( n + 1 ) * sizeof( ExceptionDescription ) );
        for( i = 0; i < n && !c.bad && x->exceptions._buffer; i++ ) {
            const IrRec *e = wrp_ir_find( wrp_ir_string( &c ) );
            SOMObject *o = e && e->kind == IR_EXCEPTION ? wrp_ir_object( e ) : NULL;
            Description ed;
            if( o == NULL ) continue;
            wrp_ir_cache( o );
            ed = Contained_describe( (Contained *)o, ev );
            if( ed.value._value ) x->exceptions._buffer[x->exceptions._length++] = *(ExceptionDescription *)ed.value._value;
            SOMFree( ed.value._value );
        }
        x->exceptions._maximum = x->exceptions._length;
    }
    return( d );
}

SOM_Scope void SOMLINK opdf_somDestruct( OperationDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    OperationDefData *somThis = OperationDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _OperationDef );
    wrp_ir_tc_free( somThis->result );
    free_contexts( &somThis->contexts );
    SOM_DestructEnd( ctrl, doFree );
}
