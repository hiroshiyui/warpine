/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * irint.h - the Interface Repository's internals (ADR-0145): the store of
 * records read from the SOMIR files (irstore.c), and what the classes
 * share. The file format is the one somidl writes (src/somidl/ir.rs).
 */
#ifndef WRP_IRINT_H
#define WRP_IRINT_H

#include <som.h>
#include <somapi.h>
#include "containd.h"
#include "containr.h"

/* The record kinds of the file. */
#define IR_MODULE    1
#define IR_INTERFACE 2
#define IR_ATTRIBUTE 3
#define IR_OPERATION 4
#define IR_PARAMETER 5
#define IR_TYPEDEF   6
#define IR_CONSTANT  7
#define IR_EXCEPTION 8

/* A word of a SOMIR file: 32 bits, little-endian, in every program
 * (unsigned long is 64 bits in a WE program's LP64, ADR-0189). */
typedef unsigned int IrWord;

/* One object of the repository, its strings in its file's table. */
typedef struct IrRec {
    unsigned long kind;
    const char *name, *id, *defined_in;
    unsigned long nmods;
    const IrWord *mods;               /* (name, value) string offsets */
    const IrWord *data;               /* the kind's own words */
    unsigned long ndata;
    const char *strings;              /* its file's string table */
    unsigned long strings_len;
} IrRec;

/* A reader over a record's own words. */
typedef struct IrCur {
    const IrRec *rec;
    unsigned long at;
    int bad;
} IrCur;

unsigned long wrp_ir_word( IrCur *c );
const char   *wrp_ir_string( IrCur *c );
/* The next TypeCode, built (free it with TypeCode_free), or NULL. */
TypeCode      wrp_ir_tc( IrCur *c );
void          wrp_ir_skip_tc( IrCur *c );

/* The live record of an id (the right-most file's), or NULL. */
const IrRec  *wrp_ir_find( const char *id );
/* The live records an object of this id holds ("" for the repository),
 * in file order: *out from SOMMalloc (SOMFree it); their count. */
unsigned long wrp_ir_children( const char *id, const IrRec ***out );
/* The class name of a kind ("AttributeDef" …). */
const char   *wrp_ir_kind_name( unsigned long kind );

/* A new object for a record (NULL when it cannot be made). */
SOMObject    *wrp_ir_object( const IrRec *r );
/* An object made for a description: kept until release_cache. */
void          wrp_ir_cache( SOMObject *o );
void          wrp_ir_release_cache( void );
/* The kind of a description's any: a TypeCode kept for the process. */
TypeCode      wrp_ir_desc_tc( const char *name, long size );

/* Copies the _set_ methods make, from SOMMalloc (NULL for NULL). */
char         *wrp_ir_strdup( const char *s );
TypeCode      wrp_ir_tc_dup( TypeCode tc );
void          wrp_ir_tc_free( TypeCode tc );
/* A Description of `size` bytes: value._value from SOMMalloc. */
Description   wrp_ir_description( const char *name, long size );
/* The id of a Container: its own when it is Contained, else "" (the
 * Repository). */
const char   *wrp_ir_container_id( SOMObject *o, Environment *ev );

#endif
