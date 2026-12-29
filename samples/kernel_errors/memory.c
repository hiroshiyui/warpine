/* SPDX-License-Identifier: GPL-3.0-or-later */
/* memory.c - the errors of the calls on memory, shared memory and pools. */
#include <string.h>
#include "kernel_errors.h"

#define PAGE     4096UL
#define ACCESS   (PAG_READ | PAG_WRITE)
#define NAMED    "\\SHAREMEM\\ERRORS"
#define NO_NAME  "\\SEM32\\ERRORS"
#define NOBODY   30000
/* No program has as much below 4 GB, or as much shared memory. */
#define TOO_MUCH 0x7FFFF000UL
#define NO_FLAG  0x00800000UL
/* Past the memory of a program that is not given high memory. */
#define NOWHERE  ((PVOID)0xF0000000UL)

static void private_memory(void)
{
    PBYTE p = NULL, code = NULL;
    PVOID q;
    ULONG cb, flags;

    E(DosAllocMem, ERROR_INVALID_PARAMETER, "no bytes", DosAllocMem(&q, 0, PAG_COMMIT | ACCESS));
    E(DosAllocMem, ERROR_INVALID_PARAMETER, "no access", DosAllocMem(&q, PAGE, PAG_COMMIT));
    E(DosAllocMem, ERROR_INVALID_PARAMETER, "a flag it does not have", DosAllocMem(&q, PAGE, ACCESS | NO_FLAG));
    E(DosAllocMem, ERROR_NOT_ENOUGH_MEMORY, "more than there is", DosAllocMem(&q, TOO_MUCH, ACCESS));

    needs("DosAllocMem", DosAllocMem((PPVOID)&p, 3 * PAGE, ACCESS));
    needs("DosSetMem", DosSetMem(p, PAGE, PAG_COMMIT | PAG_DEFAULT));
    E(DosSetMem, ERROR_INVALID_PARAMETER, "no bytes", DosSetMem(p, 0, PAG_READ));
    E(DosSetMem, ERROR_INVALID_PARAMETER, "no access", DosSetMem(p, PAGE, 0));
    E(DosSetMem, ERROR_INVALID_PARAMETER, "committing and decommitting at once", DosSetMem(p, PAGE, PAG_COMMIT | PAG_DECOMMIT));
    E(DosSetMem, ERROR_ACCESS_DENIED, "committing a committed page", DosSetMem(p, PAGE, PAG_COMMIT | ACCESS));
    E(DosSetMem, ERROR_ACCESS_DENIED, "the access of a reserved page", DosSetMem(p + PAGE, PAGE, PAG_READ));
    E(DosSetMem, ERROR_ACCESS_DENIED, "decommitting a reserved page", DosSetMem(p + PAGE, PAGE, PAG_DECOMMIT));
    E(DosSetMem, ERROR_CROSSES_OBJECT_BOUNDARY, "past the block's end", DosSetMem(p + 2 * PAGE, 2 * PAGE, PAG_COMMIT | ACCESS));

    cb = 0;
    E(DosQueryMem, ERROR_INVALID_PARAMETER, "no bytes", DosQueryMem(p, &cb, &flags));
    cb = PAGE;
    E(DosQueryMem, ERROR_INVALID_ADDRESS, "past the program's memory", DosQueryMem(NOWHERE, &cb, &flags));
    E(DosQueryMemState, ERROR_INVALID_ADDRESS, "past the program's memory", DosQueryMemState(NOWHERE, &cb, &flags));
    cb = 0;
    E(DosQueryMemState, ERROR_INVALID_PARAMETER, "no bytes", DosQueryMemState(p, &cb, &flags));

    E(DosFreeMem, ERROR_INVALID_ADDRESS, "not the start of a block", DosFreeMem(p + PAGE));
    needs("DosFreeMem", DosFreeMem(p));
    E(DosFreeMem, ERROR_INVALID_ADDRESS, "a block that was freed", DosFreeMem(p));
    E(DosSetMem, ERROR_INVALID_ADDRESS, "a block that was freed", DosSetMem(p, PAGE, PAG_READ));
    /* The program's own objects are memory as any other. */
    code = (PBYTE)((ULONG_PTR)private_memory & ~(ULONG_PTR)(PAGE - 1));
    needs("DosSetMem on code", DosSetMem(code, PAGE, PAG_READ | PAG_EXECUTE));
    E(DosFreeMem, ERROR_INVALID_ADDRESS, "an object of the program", DosFreeMem(code));
}

static void shared_memory(ULONG me)
{
    PBYTE named = NULL, unnamed = NULL, given = NULL;
    PVOID q;

    E(DosAllocSharedMem, ERROR_INVALID_PARAMETER, "no bytes", DosAllocSharedMem(&q, NAMED, 0, ACCESS));
    E(DosAllocSharedMem, ERROR_INVALID_PARAMETER, "a name, and to be given", DosAllocSharedMem(&q, NAMED, PAGE, ACCESS | OBJ_GIVEABLE));
    E(DosAllocSharedMem, ERROR_INVALID_PARAMETER, "no name, and neither to be given nor got", DosAllocSharedMem(&q, NULL, PAGE, ACCESS));
    E(DosAllocSharedMem, ERROR_INVALID_NAME, "a name without \\SHAREMEM\\", DosAllocSharedMem(&q, NO_NAME, PAGE, ACCESS));
    E(DosAllocSharedMem, ERROR_NOT_ENOUGH_MEMORY, "more than there is", DosAllocSharedMem(&q, NAMED, TOO_MUCH, ACCESS));
    needs("DosAllocSharedMem named", DosAllocSharedMem((PPVOID)&named, NAMED, 2 * PAGE, PAG_COMMIT | ACCESS));
    E(DosAllocSharedMem, ERROR_ALREADY_EXISTS, "a name in use", DosAllocSharedMem(&q, NAMED, PAGE, ACCESS));
    needs("DosAllocSharedMem to be got", DosAllocSharedMem((PPVOID)&unnamed, NULL, 2 * PAGE, PAG_READ | OBJ_GETTABLE));
    needs("DosAllocSharedMem to be given", DosAllocSharedMem((PPVOID)&given, NULL, PAGE, PAG_COMMIT | PAG_READ | OBJ_GIVEABLE));

    E(DosGetNamedSharedMem, ERROR_FILE_NOT_FOUND, "no block of that name", DosGetNamedSharedMem(&q, NAMED ".NOT", PAG_READ));
    E(DosGetNamedSharedMem, ERROR_INVALID_NAME, "a name without \\SHAREMEM\\", DosGetNamedSharedMem(&q, NO_NAME, PAG_READ));
    E(DosGetNamedSharedMem, ERROR_INVALID_PARAMETER, "no access", DosGetNamedSharedMem(&q, NAMED, 0));

    E(DosGetSharedMem, ERROR_ACCESS_DENIED, "a block that is not to be got", DosGetSharedMem(given, PAG_READ));
    E(DosGetSharedMem, ERROR_ACCESS_DENIED, "to write a block that is only read", DosGetSharedMem(unnamed, ACCESS));
    E(DosGetSharedMem, ERROR_INVALID_PARAMETER, "no access", DosGetSharedMem(unnamed, 0));
    E(DosGetSharedMem, ERROR_INVALID_ADDRESS, "not the start of a block", DosGetSharedMem(unnamed + PAGE, PAG_READ));

    E(DosGiveSharedMem, ERROR_ACCESS_DENIED, "a block that is not to be given", DosGiveSharedMem(unnamed, me, PAG_READ));
    E(DosGiveSharedMem, ERROR_ACCESS_DENIED, "more access than the block has", DosGiveSharedMem(given, me, ACCESS));
    E(DosGiveSharedMem, ERROR_INVALID_PARAMETER, "no access", DosGiveSharedMem(given, me, 0));
    E(DosGiveSharedMem, ERROR_INVALID_PROCID, "no such process", DosGiveSharedMem(given, NOBODY, PAG_READ));
    E(DosGiveSharedMem, ERROR_INVALID_ADDRESS, "not the start of a block", DosGiveSharedMem(given + PAGE, me, PAG_READ));

    E(DosSetMem, ERROR_ACCESS_DENIED, "decommitting shared memory", DosSetMem(named, PAGE, PAG_DECOMMIT));
    E(DosSetMem, ERROR_ACCESS_DENIED, "to write shared memory that is only read", DosSetMem(given, PAGE, ACCESS));
    needs("DosSetMem on shared memory", DosSetMem(unnamed, PAGE, PAG_COMMIT | PAG_DEFAULT));
    needs("DosFreeMem", DosFreeMem(named));
    needs("DosFreeMem", DosFreeMem(unnamed));
    needs("DosFreeMem", DosFreeMem(given));
}

static void pools(void)
{
    PBYTE p = NULL;
    PVOID block, more;

    needs("DosAllocMem", DosAllocMem((PPVOID)&p, 3 * PAGE, ACCESS));
    E(DosSubSetMem, ERROR_INVALID_PARAMETER, "a pool under 72 bytes", DosSubSetMem(p, DOSSUB_INIT, 71));
    E(DosSubSetMem, ERROR_INVALID_PARAMETER, "no pool to join", DosSubSetMem(p, 0, PAGE));
    E(DosSubAllocMem, ERROR_DOSSUB_CORRUPTED, "no pool", DosSubAllocMem(p, &block, 8));
    E(DosSubFreeMem, ERROR_DOSSUB_CORRUPTED, "no pool", DosSubFreeMem(p, p + 64, 8));
    E(DosSubUnsetMem, ERROR_DOSSUB_CORRUPTED, "no pool", DosSubUnsetMem(p));
    needs("DosSubSetMem", DosSubSetMem(p, DOSSUB_INIT | DOSSUB_SPARSE_OBJ, 2 * PAGE));
    E(DosSubSetMem, ERROR_DOSSUB_BADFLAG, "a flag it does not have", DosSubSetMem(p, 0x100, PAGE));
    E(DosSubSetMem, ERROR_DOSSUB_BADFLAG, "larger, but not sparse as before", DosSubSetMem(p, DOSSUB_GROW, 3 * PAGE));
    E(DosSubSetMem, ERROR_DOSSUB_SHRINK, "a smaller size", DosSubSetMem(p, DOSSUB_GROW | DOSSUB_SPARSE_OBJ, PAGE));
    E(DosSubSetMem, ERROR_DOSSUB_OVERLAP, "a pool in a pool", DosSubSetMem(p + PAGE, DOSSUB_INIT, PAGE));
    E(DosSubAllocMem, ERROR_INVALID_PARAMETER, "no bytes", DosSubAllocMem(p, &block, 0));
    E(DosSubAllocMem, ERROR_DOSSUB_BADSIZE, "more than the pool", DosSubAllocMem(p, &block, 2 * PAGE));
    needs("DosSubAllocMem", DosSubAllocMem(p, &block, PAGE));
    /* Committed by the pool as it is given out. */
    memset(block, 1, PAGE);
    E(DosSubAllocMem, ERROR_DOSSUB_NOMEM, "no block that large is free", DosSubAllocMem(p, &more, PAGE));
    E(DosSubFreeMem, ERROR_INVALID_PARAMETER, "no bytes", DosSubFreeMem(p, block, 0));
    E(DosSubFreeMem, ERROR_INVALID_PARAMETER, "outside the pool", DosSubFreeMem(p, p + 2 * PAGE, 8));
    E(DosSubFreeMem, ERROR_DOSSUB_BADSIZE, "more than the pool", DosSubFreeMem(p, block, 2 * PAGE));
    needs("DosSubFreeMem", DosSubFreeMem(p, block, PAGE));
    E(DosSubFreeMem, ERROR_DOSSUB_OVERLAP, "a block that is free", DosSubFreeMem(p, block, PAGE));
    needs("DosSubUnsetMem", DosSubUnsetMem(p));
    needs("DosFreeMem", DosFreeMem(p));
}

void memory(void)
{
    PTIB tib;
    PPIB pib;

    DosGetInfoBlocks(&tib, &pib);
    private_memory();
    shared_memory(pib->pib_ulpid);
    pools();
}
