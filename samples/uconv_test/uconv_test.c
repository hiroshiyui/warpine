/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * uconv_test.c — Verify UCONV.DLL Unicode conversion APIs.
 *
 * Loads UCONV.DLL dynamically via DosLoadModule so that the test binary
 * does not require a UCONV import library at link time.
 *
 * Tests:
 *  1. DosLoadModule("UCONV") — must succeed
 *  2. DosQueryProcAddr — resolve ordinals 1–4 and 10 (Open Watcom libconv.lib)
 *  3. UniCreateUconvObject("IBM-437") — create conversion object
 *  4. UniUconvToUcs — convert ASCII bytes to UCS-2
 *  5. UniUconvFromUcs — convert UCS-2 back to bytes (round-trip)
 *  5b. both stop at a full buffer, advanced past what they converted
 *  6. UniCreateUconvObject("IBM-850") — second codepage
 *  7. UniMapCpToUcsCp(437) — returns UCS-2 name string
 *  8. UniFreeUconvObject — release both objects
 *  9. DosFreeModule("UCONV") — release DLL
 */

#define INCL_DOS
#include <os2.h>
#include <string.h>

typedef unsigned short UniChar;
typedef void *UCONV_OBJECT;

/* Function-pointer typedefs for UCONV.DLL ordinals */
typedef ULONG (APIENTRY *PFN_UniCreate)(UniChar *ucsName, UCONV_OBJECT *uobj);
typedef ULONG (APIENTRY *PFN_UniFree)(UCONV_OBJECT uobj);
typedef ULONG (APIENTRY *PFN_UniToUcs)(UCONV_OBJECT uobj,
                                        void **inbuf,    ULONG *inbytesleft,
                                        UniChar **outbuf, ULONG *outcharsleft,
                                        ULONG *nonident);
typedef ULONG (APIENTRY *PFN_UniFromUcs)(UCONV_OBJECT uobj,
                                          UniChar **inbuf,  ULONG *incharsleft,
                                          void **outbuf,    ULONG *outbytesleft,
                                          ULONG *nonident);
typedef ULONG (APIENTRY *PFN_UniMapCp)(ULONG codepage, UniChar *ucsName, ULONG n);
typedef ULONG (APIENTRY *PFN_UniStrToUcs)(UCONV_OBJECT uobj, UniChar *ucsbuf, char *str, int size);
typedef ULONG (APIENTRY *PFN_UniStrFromUcs)(UCONV_OBJECT uobj, char *outbuf, UniChar *ucsstr, int size);
typedef ULONG (APIENTRY *PFN_UniQueryObj)(UCONV_OBJECT uobj, void *attr, ULONG size, char *first, char *other, void *udc);
typedef ULONG (APIENTRY *PFN_UniSetObj)(UCONV_OBJECT uobj, void *attr);

/* uconv_attribute_t (<uconv.h>), version 0: 60 bytes. */
typedef struct {
    ULONG          version;
    char           mb_min_len, mb_max_len, usc_min_len, usc_max_len;
    unsigned short esid;
    char           options, state;
    unsigned short endian_source, endian_target;
    ULONG          displaymask, converttype;
    unsigned short subchar_len, subuni_len;
    char           subchar[16];
    UniChar        subuni[8];
} UCONV_ATTR;

static ULONG dummy;

static void print(const char *msg) {
    ULONG len = 0;
    const char *p = msg;
    while (*p++) len++;
    DosWrite(1, (PVOID)msg, len, &dummy);
}

static void print_num(ULONG val) {
    char buf[12];
    int i = 11;
    buf[i--] = 0;
    if (val == 0) { buf[i--] = '0'; }
    else { while (val > 0) { buf[i--] = '0' + (val % 10); val /= 10; } }
    print(&buf[i + 1]);
}

static void check(const char *label, int pass, int *passed, int *failed) {
    print("  ");
    print(label);
    if (pass) { print(" OK\r\n"); (*passed)++; }
    else       { print(" FAILED\r\n"); (*failed)++; }
}

/* Build a null-terminated UCS-2 string from an ASCII literal */
static void ascii_to_ucs2(const char *ascii, UniChar *ucs, int maxlen) {
    int i;
    for (i = 0; ascii[i] && i < maxlen - 1; i++)
        ucs[i] = (UniChar)(unsigned char)ascii[i];
    ucs[i] = 0;
}

int main(void) {
    int passed = 0, failed = 0;
    APIRET rc;
    HMODULE hmodUconv = NULLHANDLE;
    char errBuf[80];
    PFN pfn;
    PFN_UniCreate   pUniCreate  = NULL;
    PFN_UniFree     pUniFree    = NULL;
    PFN_UniToUcs    pUniToUcs   = NULL;
    PFN_UniFromUcs  pUniFromUcs = NULL;
    PFN_UniMapCp    pUniMapCp   = NULL;
    UCONV_OBJECT obj437 = NULL, obj850 = NULL;
    UniChar ucsName[32];

    print("=== UCONV.DLL Unicode Conversion Test ===\r\n\r\n");

    /* ── Test 1: DosLoadModule ── */
    print("Test 1: DosLoadModule(\"UCONV\")\r\n");
    memset(errBuf, 0, sizeof(errBuf));
    rc = DosLoadModule(errBuf, sizeof(errBuf), "UCONV", &hmodUconv);
    print("  rc="); print_num(rc); print("\r\n");
    check("DosLoadModule(UCONV) returns 0", rc == 0, &passed, &failed);
    if (rc != 0) {
        print("  FATAL: cannot load UCONV.DLL — aborting\r\n");
        DosExit(EXIT_PROCESS, 1);
    }

    /* ── Test 2: DosQueryProcAddr for ordinals 1,2,3,4,10 (Open Watcom libconv.lib) ── */
    print("\r\nTest 2: DosQueryProcAddr — resolve UCONV ordinals\r\n");
    rc = DosQueryProcAddr(hmodUconv, 1, NULL, &pfn);
    pUniCreate = (PFN_UniCreate)pfn;
    check("Ordinal 1 (UniCreateUconvObject) resolved", rc == 0 && pfn != NULL, &passed, &failed);

    rc = DosQueryProcAddr(hmodUconv, 2, NULL, &pfn);
    pUniToUcs = (PFN_UniToUcs)pfn;
    check("Ordinal 2 (UniUconvToUcs) resolved", rc == 0 && pfn != NULL, &passed, &failed);

    rc = DosQueryProcAddr(hmodUconv, 3, NULL, &pfn);
    pUniFromUcs = (PFN_UniFromUcs)pfn;
    check("Ordinal 3 (UniUconvFromUcs) resolved", rc == 0 && pfn != NULL, &passed, &failed);

    rc = DosQueryProcAddr(hmodUconv, 4, NULL, &pfn);
    pUniFree = (PFN_UniFree)pfn;
    check("Ordinal 4 (UniFreeUconvObject) resolved", rc == 0 && pfn != NULL, &passed, &failed);

    rc = DosQueryProcAddr(hmodUconv, 10, NULL, &pfn);
    pUniMapCp = (PFN_UniMapCp)pfn;
    check("Ordinal 10 (UniMapCpToUcsCp) resolved", rc == 0 && pfn != NULL, &passed, &failed);

    if (!pUniCreate || !pUniFree || !pUniToUcs || !pUniFromUcs) {
        print("  FATAL: required UCONV ordinals missing — aborting\r\n");
        DosFreeModule(hmodUconv);
        DosExit(EXIT_PROCESS, 1);
    }

    /* ── Test 3: UniCreateUconvObject("IBM-437") ── */
    print("\r\nTest 3: UniCreateUconvObject(\"IBM-437\")\r\n");
    ascii_to_ucs2("IBM-437", ucsName, 32);
    rc = pUniCreate(ucsName, &obj437);
    print("  rc="); print_num(rc); print("\r\n");
    check("UniCreateUconvObject(IBM-437) returns 0", rc == 0, &passed, &failed);
    check("obj437 handle is non-NULL", obj437 != NULL, &passed, &failed);

    /* ── Test 3b: UniCreateUconvObject("") — the process codepage (437 in
     *    the tests): its 0x81 is U+00FC ── */
    print("\r\nTest 3b: UniCreateUconvObject(\"\") — the process codepage\r\n");
    {
        UCONV_OBJECT objProc = NULL;
        char inBuf[] = "\x81";
        UniChar outBuf[4];
        void *inPtr = inBuf;
        UniChar *outPtr = outBuf;
        ULONG inLeft = 1;
        ULONG outLeft = 4;
        ULONG nonIdent = 0;
        ucsName[0] = 0;
        rc = pUniCreate(ucsName, &objProc);
        check("UniCreateUconvObject(\"\") returns 0", rc == 0 && objProc != NULL, &passed, &failed);
        if (objProc) {
            rc = pUniToUcs(objProc, &inPtr, &inLeft, &outPtr, &outLeft, &nonIdent);
            check("the process codepage's 0x81 is U+00FC", rc == 0 && outBuf[0] == 0x00FC, &passed, &failed);
            pUniFree(objProc);
        }
    }

    /* ── Test 4: UniUconvToUcs — ASCII "Hello" → UCS-2 ── */
    print("\r\nTest 4: UniUconvToUcs — \"Hello\" (CP437) → UCS-2\r\n");
    if (obj437) {
        char inBuf[] = "Hello";
        UniChar outBuf[10];
        void *inPtr = inBuf;
        UniChar *outPtr = outBuf;
        ULONG inLeft = 5;
        ULONG outLeft = 10;
        ULONG nonIdent = 0;
        int i;

        memset(outBuf, 0, sizeof(outBuf));
        rc = pUniToUcs(obj437, &inPtr, &inLeft, &outPtr, &outLeft, &nonIdent);
        print("  rc="); print_num(rc);
        print("  inLeft="); print_num(inLeft);
        print("  outLeft="); print_num(outLeft); print("\r\n");
        check("UniUconvToUcs returns 0", rc == 0, &passed, &failed);
        check("All 5 input bytes consumed (inLeft==0)", inLeft == 0, &passed, &failed);
        check("5 UCS-2 chars produced (outLeft==5)", outLeft == 5, &passed, &failed);
        check("UCS-2 'H' == 0x0048", outBuf[0] == 0x0048, &passed, &failed);
        check("UCS-2 'e' == 0x0065", outBuf[1] == 0x0065, &passed, &failed);
        check("UCS-2 'o' == 0x006F", outBuf[4] == 0x006F, &passed, &failed);

        print("  UCS-2 values: ");
        for (i = 0; i < 5; i++) {
            print_num(outBuf[i]);
            print(" ");
        }
        print("\r\n");
    }

    /* ── Test 5: UniUconvFromUcs — UCS-2 'H','i' → CP437 bytes (round-trip) ── */
    print("\r\nTest 5: UniUconvFromUcs — UCS-2 'H','i' → CP437 bytes\r\n");
    if (obj437) {
        UniChar inBuf[3] = { 0x0048, 0x0069, 0 }; /* "Hi" */
        char outBuf[10];
        UniChar *inPtr = inBuf;
        void *outPtr = outBuf;
        ULONG inLeft = 2;
        ULONG outLeft = 10;
        ULONG nonIdent = 0;

        memset(outBuf, 0, sizeof(outBuf));
        rc = pUniFromUcs(obj437, &inPtr, &inLeft, &outPtr, &outLeft, &nonIdent);
        print("  rc="); print_num(rc);
        print("  inLeft="); print_num(inLeft);
        print("  outLeft="); print_num(outLeft); print("\r\n");
        check("UniUconvFromUcs returns 0", rc == 0, &passed, &failed);
        check("Both UCS-2 chars consumed (inLeft==0)", inLeft == 0, &passed, &failed);
        check("2 bytes produced (outLeft==8)", outLeft == 8, &passed, &failed);
        check("Output byte 0 is 'H' (0x48)", (unsigned char)outBuf[0] == 0x48, &passed, &failed);
        check("Output byte 1 is 'i' (0x69)", (unsigned char)outBuf[1] == 0x69, &passed, &failed);
    }

    /* ── Test 5b: a conversion streams (code review 2026-12-08): a full
       buffer stops it part-way, with the pointers and counts advanced past
       what was converted, and the caller goes on from there. ── */
    print("\r\nTest 5b: UniUconvToUcs / UniUconvFromUcs stop part-way\r\n");
    if (obj437) {
        char inBuf[] = "Hello";
        UniChar outBuf[8];
        char back[8];
        void *inPtr = inBuf;
        UniChar *outPtr = outBuf;
        UniChar *ucsPtr = outBuf;
        void *backPtr = back;
        ULONG inLeft = 5, outLeft = 3, nonIdent = 0;

        rc = pUniToUcs(obj437, &inPtr, &inLeft, &outPtr, &outLeft, &nonIdent);
        check("UniUconvToUcs with room for 3 returns ULS_BUFFERFULL", rc == 0x20412, &passed, &failed);
        check("-> 3 bytes taken, 2 left", inLeft == 2 && (char *)inPtr == inBuf + 3, &passed, &failed);
        check("-> 3 UniChars made, no room left", outLeft == 0 && outPtr == outBuf + 3, &passed, &failed);
        outLeft = 5;
        rc = pUniToUcs(obj437, &inPtr, &inLeft, &outPtr, &outLeft, &nonIdent);
        check("-> going on converts the rest", rc == 0 && inLeft == 0 && outLeft == 3 && outBuf[4] == 'o', &passed, &failed);
        inLeft = 5;
        outLeft = 2;
        rc = pUniFromUcs(obj437, &ucsPtr, &inLeft, &backPtr, &outLeft, &nonIdent);
        check("UniUconvFromUcs with room for 2 returns ULS_BUFFERFULL", rc == 0x20412, &passed, &failed);
        check("-> 2 UniChars taken, 2 bytes made", inLeft == 3 && ucsPtr == outBuf + 2 && (char *)backPtr == back + 2
              && back[0] == 'H' && back[1] == 'e', &passed, &failed);
    }

    /* ── Test 6: UniCreateUconvObject("IBM-850") ── */
    print("\r\nTest 6: UniCreateUconvObject(\"IBM-850\")\r\n");
    ascii_to_ucs2("IBM-850", ucsName, 32);
    rc = pUniCreate(ucsName, &obj850);
    print("  rc="); print_num(rc); print("\r\n");
    check("UniCreateUconvObject(IBM-850) returns 0", rc == 0, &passed, &failed);
    check("obj850 handle is non-NULL", obj850 != NULL, &passed, &failed);

    /* ── Test 7: UniMapCpToUcsCp ── */
    print("\r\nTest 7: UniMapCpToUcsCp(437) — get UCS-2 codepage name\r\n");
    if (pUniMapCp) {
        UniChar nameBuf[32];
        memset(nameBuf, 0, sizeof(nameBuf));
        rc = pUniMapCp(437, nameBuf, 32);
        print("  rc="); print_num(rc); print("\r\n");
        check("UniMapCpToUcsCp(437) returns 0", rc == 0, &passed, &failed);
        /* The returned UCS-2 name must be non-empty */
        check("Returned name is non-empty", nameBuf[0] != 0, &passed, &failed);
        {
            /* Print the ASCII portion of the UCS-2 name */
            int i;
            char ascii[32];
            for (i = 0; i < 31 && nameBuf[i]; i++)
                ascii[i] = (nameBuf[i] < 0x80) ? (char)nameBuf[i] : '?';
            ascii[i] = 0;
            print("  CP437 UCS-2 name (ASCII): "); print(ascii); print("\r\n");
        }
    }

    /* ── Test 7b: the string and attribute calls (libconv.lib 7, 8, 11, 12) ── */
    print("\r\nTest 7b: UniStrToUcs / UniStrFromUcs / UniQueryUconvObject / UniSetUconvObject\r\n");
    if (obj850) {
        PFN_UniStrToUcs pToUcs = NULL;
        PFN_UniStrFromUcs pFromUcs = NULL;
        PFN_UniQueryObj pQuery = NULL;
        PFN_UniSetObj pSet = NULL;
        UniChar ucs[8];
        char back[8], first[256];
        UCONV_ATTR attr;
        DosQueryProcAddr(hmodUconv, 12, NULL, &pfn); pToUcs = (PFN_UniStrToUcs)pfn;
        DosQueryProcAddr(hmodUconv, 11, NULL, &pfn); pFromUcs = (PFN_UniStrFromUcs)pfn;
        DosQueryProcAddr(hmodUconv, 7, NULL, &pfn); pQuery = (PFN_UniQueryObj)pfn;
        DosQueryProcAddr(hmodUconv, 8, NULL, &pfn); pSet = (PFN_UniSetObj)pfn;
        check("Ordinals 7, 8, 11, 12 resolved", pToUcs && pFromUcs && pQuery && pSet, &passed, &failed);
        if (pToUcs && pFromUcs && pQuery && pSet) {
            check("UniStrToUcs(\"A\\x82\") returns 0", pToUcs(obj850, ucs, "A\x82", 8) == 0, &passed, &failed);
            check("UniStrToUcs gives A, e-acute, NUL", ucs[0] == 0x41 && ucs[1] == 0xE9 && ucs[2] == 0, &passed, &failed);
            check("UniStrFromUcs returns 0", pFromUcs(obj850, back, ucs, sizeof(back)) == 0, &passed, &failed);
            check("UniStrFromUcs gives the bytes back", back[0] == 'A' && (unsigned char)back[1] == 0x82 && back[2] == 0, &passed, &failed);
            check("UniStrFromUcs with no room: not 0", pFromUcs(obj850, back, ucs, 1) != 0, &passed, &failed);
            memset(&attr, 0, sizeof(attr));
            check("UniQueryUconvObject returns 0", pQuery(obj850, &attr, sizeof(attr), first, NULL, NULL) == 0, &passed, &failed);
            check("IBM-850 is single-byte", attr.mb_min_len == 1 && attr.mb_max_len == 1 && first['A'] == 1, &passed, &failed);
            attr.subchar_len = 1;
            attr.subchar[0] = '#';
            check("UniSetUconvObject returns 0", pSet(obj850, &attr) == 0, &passed, &failed);
            memset(&attr, 0, sizeof(attr));
            pQuery(obj850, &attr, sizeof(attr), NULL, NULL, NULL);
            check("the substitution character is kept", attr.subchar_len == 1 && attr.subchar[0] == '#', &passed, &failed);
        }
    }

    /* ── Test 8: UniFreeUconvObject ── */
    print("\r\nTest 8: UniFreeUconvObject — release both objects\r\n");
    if (obj437) {
        rc = pUniFree(obj437);
        print("  UniFreeUconvObject(obj437) rc="); print_num(rc); print("\r\n");
        check("UniFreeUconvObject(obj437) returns 0", rc == 0, &passed, &failed);
        obj437 = NULL;
    }
    if (obj850) {
        rc = pUniFree(obj850);
        print("  UniFreeUconvObject(obj850) rc="); print_num(rc); print("\r\n");
        check("UniFreeUconvObject(obj850) returns 0", rc == 0, &passed, &failed);
        obj850 = NULL;
    }

    /* ── Test 9: DosFreeModule ── */
    print("\r\nTest 9: DosFreeModule(UCONV)\r\n");
    rc = DosFreeModule(hmodUconv);
    print("  rc="); print_num(rc); print("\r\n");
    check("DosFreeModule(UCONV) returns 0", rc == 0, &passed, &failed);

    /* ── Summary ── */
    print("\r\n=== Results ===\r\n");
    print("Passed: "); print_num(passed); print("\r\n");
    print("Failed: "); print_num(failed); print("\r\n");
    if (failed == 0) print("\r\nAll tests PASSED!\r\n");
    else             print("\r\nSome tests FAILED!\r\n");

    {
        ULONG bytesRead;
        char ch;
        print("\r\nPress ENTER to exit...\r\n");
        DosRead(0, &ch, 1, &bytesRead);
    }

    DosExit(EXIT_PROCESS, failed > 0 ? 1 : 0);
    return 0;
}
