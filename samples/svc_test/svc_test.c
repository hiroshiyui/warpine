/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * svc_test.c - a service for the service manager's test (ADR-0186):
 *     svc_test NAME CODE [MS]
 * appends NAME and a line end to C:\SVCLOG.TXT, waits MS
 * milliseconds (300) and ends with exit code CODE.
 */
#define INCL_DOS
#include <os2.h>
#include <stdlib.h>
#include <string.h>

int main( int argc, char **argv )
{
    HFILE hf;
    ULONG action, n, pos;
    const char *name = argc > 1 ? argv[1] : "?";
    int code = argc > 2 ? atoi( argv[2] ) : 0;

    int tries;

    /* Opened alone, so two services' lines never mix; another one holding
       it is waited for. */
    for( tries = 0; tries < 100; tries++ ) {
        if( DosOpen( "C:\\SVCLOG.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                     OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL ) == 0 ) break;
        DosSleep( 20 );
    }
    if( tries < 100 ) {
        DosSetFilePtr( hf, 0, FILE_END, &pos );
        DosWrite( hf, (PVOID)name, strlen( name ), &n );
        DosWrite( hf, "\r\n", 2, &n );
        DosClose( hf );
    }
    DosSleep( argc > 3 ? atoi( argv[3] ) : 300 );
    return code;
}
