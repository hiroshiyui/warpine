/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pkgversion.h - which of two package versions is the newer (ADR-0232),
 * as Warpine's own compare_versions says it. Include after <stdlib.h>. */
#ifndef WARPINE_PKGVERSION_H
#define WARPINE_PKGVERSION_H

/* Whether package version `a` is newer than `b`: compared number by
 * number, a missing one being 0 (ADR-0232). Both are from manifests, so
 * digits and dots. */
static int newer_version( const char *a, const char *b )
{
    while( *a || *b ) {
        char         *end_a, *end_b;
        unsigned long x = strtoul( a, &end_a, 10 ), y = strtoul( b, &end_b, 10 );
        if( x != y ) return( x > y );
        a = *end_a == '.' ? end_a + 1 : "";
        b = *end_b == '.' ? end_b + 1 : "";
    }
    return( 0 );
}

#endif
