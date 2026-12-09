/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * exepack_test.c - a program and a DLL whose pages hold what packed pages
 * (EXEPACK, ADR-0176) are made of: runs of one byte, repeated text,
 * pseudo-random words and code. Run as linked, it shows the data the
 * loader must give back; tests/integration.rs packs both files with
 * `lx-link --exepack 1` and `--exepack 2 --repack` and runs them again,
 * so each check passes only if every packed page expands exactly.
 *
 * Prints "exepack_test: <check>: ok|FAIL" lines and
 * "exepack_test: done <passed>/<total>". Only DosWrite.
 */
#define INCL_DOS
#include <os2.h>
#include <string.h>

/* From exepkdll.dll. */
const char * APIENTRY ExpPhrase(void);
unsigned char APIENTRY ExpRun(ULONG i);
ULONG APIENTRY ExpAnswer(void);

#define R4(x)   x x x x
#define R16(x)  R4(R4(x))
#define R64(x)  R4(R16(x))
#define R256(x) R4(R64(x))

#define PHRASE "OS/2 Warp "
#define NOISE_SEED 20260209UL

/* Back-references: one phrase 256 times. */
static const char phrase[] = R256(PHRASE);

/* Runs: 1024 bytes of 0x90, 512 of zeros, 1024 of 0xA5, then a 1, so
 * the zeros are inside the page, not at its end. */
/* (Object-like macros: an argument with commas would be split.) */
#define A4    0x90, 0x90, 0x90, 0x90,
#define A16   A4 A4 A4 A4
#define A64   A16 A16 A16 A16
#define A256  A64 A64 A64 A64
#define A1024 A256 A256 A256 A256
#define Z4    0x00, 0x00, 0x00, 0x00,
#define Z16   Z4 Z4 Z4 Z4
#define Z64   Z16 Z16 Z16 Z16
#define Z256  Z64 Z64 Z64 Z64
#define Z1024 Z256 Z256 Z256 Z256
#define C4    0xA5, 0xA5, 0xA5, 0xA5,
#define C16   C4 C4 C4 C4
#define C64   C16 C16 C16 C16
#define C256  C64 C64 C64 C64
#define C1024 C256 C256 C256 C256
static unsigned char runs[] = {
    A1024 Z256 Z256 C1024 1
};

/* Pseudo-random words (the C library's classic LCG from NOISE_SEED). */
static const ULONG noise[256] = {
    0x5B6F8F56UL, 0x9EB06BD7UL, 0x51439CC4UL, 0x3725A7ADUL, 0x90ED4AE2UL, 0x4EA5EE73UL,
    0xAB3FC130UL, 0xF22211A9UL, 0x0B99332EUL, 0xE166FECFUL, 0xFD97C05CUL, 0x59611F65UL,
    0x9309543AUL, 0x517EB8EBUL, 0x000E8648UL, 0x96C94CE1UL, 0x20287A06UL, 0xED0DF8C7UL,
    0x21A9BEF4UL, 0xB22CD61DUL, 0x7DC23092UL, 0x59675A63UL, 0x9A1DD660UL, 0xE445B719UL,
    0x65CEC3DEUL, 0x346B39BFUL, 0x25F9F88CUL, 0x1D71ABD5UL, 0x277F3FEAUL, 0x6FA3B2DBUL,
    0x59941178UL, 0x3C2E3051UL, 0xA20970B6UL, 0x4120A1B7UL, 0x36B4CD24UL, 0x2F54808DUL,
    0x2033E242UL, 0x4613A253UL, 0x71039790UL, 0x00159889UL, 0x60A1E08EUL, 0x332C10AFUL,
    0x8D329CBCUL, 0x7FB63445UL, 0xD6DF779AUL, 0x2EB308CBUL, 0xC6EAC8A8UL, 0x150ACFC1UL,
    0xF12D7366UL, 0xB06766A7UL, 0x6977C754UL, 0xE5B3A6FDUL, 0xEF0D5FF2UL, 0x8319C643UL,
    0x073404C0UL, 0x5718B5F9UL, 0x948D893EUL, 0x4408839FUL, 0xBBB4ACECUL, 0xA325B8B5UL,
    0xC654FB4AUL, 0x7BFBBABBUL, 0x64B5ABD8UL, 0xFCC62B31UL, 0xDA6F8216UL, 0x2E214797UL,
    0x7DC5AD84UL, 0x8021496DUL, 0x29D9A9A2UL, 0x78A8C633UL, 0x0AB21DF0UL, 0xEA960F69UL,
    0x2ECCBDEEUL, 0xA31F928FUL, 0xBCB3291CUL, 0xD6773925UL, 0x3BCACAFAUL, 0xB68CC8ABUL,
    0x3E57BB08UL, 0xF68742A1UL, 0x976A9CC6UL, 0x7B4D4487UL, 0x52317FB4UL, 0x8D3467DDUL,
    0x88E3BF52UL, 0x78AFA223UL, 0x3040E320UL, 0x1B94A4D9UL, 0xA15A7E9EUL, 0x52503D7FUL,
    0x4E21114CUL, 0x0421B595UL, 0x4DEBE6AAUL, 0x9F35329BUL, 0x7DF3F638UL, 0x9D351611UL,
    0x7E79C376UL, 0x16AA5D77UL, 0x100E3DE4UL, 0xEF44024DUL, 0xED36A102UL, 0xAEDD5A13UL,
    0x63635450UL, 0x1ADB7649UL, 0x52F1CB4EUL, 0x0939846FUL, 0x10B1657CUL, 0x225C2E05UL,
    0x94234E5AUL, 0x4883F88BUL, 0x9C6D5D68UL, 0x9376A581UL, 0xB2B7F626UL, 0x2CB79267UL,
    0x5B6EE814UL, 0x4C6718BDUL, 0x109D4EB2UL, 0x10A0EE03UL, 0xF65C7180UL, 0x58F183B9UL,
    0x4F0DA3FEUL, 0x253A675FUL, 0xB7D725ACUL, 0xA31DA275UL, 0xD69C020AUL, 0x06C81A7BUL,
    0x9166F098UL, 0xF3B2F0F1UL, 0xD40034D6UL, 0x87B3E357UL, 0x83267E44UL, 0x7E74AB2DUL,
    0x35A2C862UL, 0x4D295DF3UL, 0xD22F3AB0UL, 0xF61DCD29UL, 0xF5E908AEUL, 0x9971E64FUL,
    0x39C551DCUL, 0xE41D12E5UL, 0xBE4101BAUL, 0x6010986BUL, 0x0343AFC8UL, 0xC010F861UL,
    0xAEED7F86UL, 0x7F9E5047UL, 0xB0C80074UL, 0x0303B99DUL, 0xD7920E12UL, 0xBD65A9E3UL,
    0xA69EAFE0UL, 0x32675299UL, 0xAC7EF95EUL, 0xDEBF013FUL, 0xFF6EEA0CUL, 0x9ED17F55UL,
    0x84BD4D6AUL, 0xFC2C725BUL, 0x77269AF8UL, 0x5277BBD1UL, 0xECDAD636UL, 0xEA35D937UL,
    0x18A66EA4UL, 0x6B6B440DUL, 0x5A761FC2UL, 0x5404D1D3UL, 0x1A2DD110UL, 0xDD951409UL,
    0x8C8A760EUL, 0xE3C0B82FUL, 0x1486EE3CUL, 0x5871E7C5UL, 0xA47BE51AUL, 0x94AAA84BUL,
    0x80F2B228UL, 0xCC8E3B41UL, 0xC3E338E6UL, 0x0AF97E27UL, 0x29D4C8D4UL, 0xCCC24A7DUL,
    0xBB19FD72UL, 0x8D75D5C3UL, 0xFA1F9E40UL, 0xC72E1179UL, 0x14867EBEUL, 0xFCD60B1FUL,
    0x57805E6CUL, 0xD1F54C35UL, 0x88A7C8CAUL, 0xE4DA3A3BUL, 0xF34AF558UL, 0x87BB76B1UL,
    0xA6E1A796UL, 0x83283F17UL, 0xBE260F04UL, 0x2FDFCCEDUL, 0x3F08A722UL, 0x5FE7B5B3UL,
    0x6A771770UL, 0x2E794AE9UL, 0xD7AE136EUL, 0xD41DFA0FUL, 0xA98E3A9CUL, 0x7812ACA5UL,
    0x3D2BF87AUL, 0x99CA282BUL, 0x0F926488UL, 0x85266E21UL, 0xF5712246UL, 0x41C11C07UL,
    0x4A2D4134UL, 0x015ACB5DUL, 0x248D1CD2UL, 0x2B4971A3UL, 0x15F73CA0UL, 0x327DC059UL,
    0x2DFC341EUL, 0x597784FFUL, 0x1EA382CCUL, 0xD3410915UL, 0x1EB3742AUL, 0x4249721BUL,
    0xB5EBFFB8UL, 0xDDB62191UL, 0xABECA8F6UL, 0x738314F7UL, 0x0D3D5F64UL, 0x818A45CDUL,
    0x52B25E82UL, 0xA94A0993UL, 0x5E230DD0UL, 0x420271C9UL, 0xE42BE0CEUL, 0xB281ABEFUL,
    0x2D7336FCUL, 0xF7B76185UL, 0x8AA93BDAUL, 0x3EE7180BUL, 0x953AC6E8UL, 0x32119101UL,
    0x136F3BA6UL, 0x72ED29E7UL, 0x41696994UL, 0x34853C3DUL, 0x09436C32UL, 0xDD587D83UL,
    0x8B3D8B00UL, 0x8B8E5F39UL, 0xEBB8197EUL, 0x2A9B6EDFUL, 0xDF70572CUL, 0xF56CB5F5UL,
    0x8F384F8AUL, 0xB1F219FBUL, 0x5B21BA18UL, 0x1A9FBC71UL,
};

static int passed = 0, total = 0;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int good)
{
    total++;
    if (good) passed++;
    say("exepack_test: ");
    say(what);
    say(good ? ": ok\r\n" : ": FAIL\r\n");
}

/* Code over more than one page: 32 functions, each its own value. */
#define F(n) static ULONG f##n(ULONG x) { return x * 7 + n; }
F(0) F(1) F(2) F(3) F(4) F(5) F(6) F(7) F(8) F(9) F(10) F(11) F(12) F(13) F(14) F(15)
F(16) F(17) F(18) F(19) F(20) F(21) F(22) F(23) F(24) F(25) F(26) F(27) F(28) F(29) F(30) F(31)
static ULONG (*const funcs[32])(ULONG) = {
    f0, f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, f11, f12, f13, f14, f15,
    f16, f17, f18, f19, f20, f21, f22, f23, f24, f25, f26, f27, f28, f29, f30, f31
};

static int phrase_is_whole(const char *p)
{
    ULONG i, len = strlen(PHRASE);
    if (strlen(p) != 256 * len) return 0;
    for (i = 0; i < 256; i++)
        if (memcmp(p + i * len, PHRASE, len) != 0) return 0;
    return 1;
}

static int runs_are_whole(void)
{
    ULONG i;
    for (i = 0; i < sizeof runs; i++) {
        unsigned char want = i < 1024 ? 0x90 : i < 1536 ? 0 : i < 2560 ? 0xA5 : 1;
        if (runs[i] != want) return 0;
    }
    return sizeof runs == 2561;
}

static int noise_is_whole(void)
{
    ULONG i, x = NOISE_SEED;
    for (i = 0; i < 256; i++) {
        x = x * 1103515245UL + 12345UL;
        if (noise[i] != x) return 0;
    }
    return 1;
}

int main(void)
{
    ULONG i, sum = 0, want = 0;

    check("repeated text", phrase_is_whole(phrase));
    check("runs of one byte, zeros between", runs_are_whole());
    check("pseudo-random words", noise_is_whole());
    runs[2000] = 0x11;
    check("the data stays writable", runs[2000] == 0x11 && runs[1999] == 0xA5);
    for (i = 0; i < 32; i++) {
        sum += funcs[i](i);
        want += i * 7 + i;
    }
    check("code on every page runs", sum == want);
    check("the DLL's repeated text", phrase_is_whole(ExpPhrase()));
    check("the DLL's runs", ExpRun(0) == 0x3C && ExpRun(1499) == 0x3C && ExpRun(1500) == 0x7E && ExpRun(2999) == 0x7E);
    check("the DLL's code", ExpAnswer() == 4242);
    {
        char buf[48], *p = buf;
        const char *head = "exepack_test: done ";
        ULONG n;
        while (*head) *p++ = *head++;
        n = passed; if (n >= 10) *p++ = (char)('0' + n / 10); *p++ = (char)('0' + n % 10);
        *p++ = '/';
        n = total; if (n >= 10) *p++ = (char)('0' + n / 10); *p++ = (char)('0' + n % 10);
        *p++ = '\r'; *p++ = '\n'; *p = 0;
        say(buf);
    }
    return passed == total ? 0 : 1;
}
