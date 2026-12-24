/* SPDX-License-Identifier: GPL-3.0-or-later
 * we_test_engine.c - an input method engine for the tests (ADR-0215): a WE
 * program that reads its requests on handle 0 and writes its answers on
 * handle 1, converting a few fixed words. It is no input method to use.
 *
 * Letters are composed; Space converts them and then chooses the next
 * candidate; a digit takes one of the nine on the chosen one's page, as does
 * a click on it, and commits; Enter commits, Esc gives up, Backspace takes a letter back. A
 * word it does not know stays as it was typed. For the tests:
 *   F1  commits how many keys it was asked about, so that a test can see
 *       which ones never reached it
 *   F7  tries what would take the typed text further (tries_to_tell) and
 *       commits what each try answered
 *   F8  tries to start itself again and commits what that answered
 *   F9  hangs, F10 ends, F11 answers nonsense, F12 answers in two parts
 *
 * The messages are described in src/input/proto.rs. An engine interface for
 * the SDK comes with a later stage of ADR-0215.
 */
#define INCL_DOS
#define INCL_WIN
#include <os2.h>
#include <string.h>
#include <stdio.h>
#include <sys/socket.h>

enum { HELLO = 1, FOCUS = 2, KEY = 3, ANSWER = 4, CHOOSE = 9 };
enum { VERSION = 2, FIELD_TEXT = 1 };
enum { RAW = 0, CONVERTED = 1, SELECTED = 2 };
enum { MAX_TYPED = 64, MAX_MESSAGE = 4096, PAGE = 9 };

struct word { const char *typed; int n; const char *candidates[12]; };
static const struct word WORDS[] = {
    { "nihon", 3, { "日本", "二本", "にほん" } },
    { "kyou", 3, { "今日", "京", "きょう" } },
    { "ka", 2, { "か", "カ" } },
    { "ki", 12, { "き", "キ", "木", "気", "機", "黄", "樹", "記", "季", "期", "帰", "器" } },
};

static char typed[MAX_TYPED + 1];
/* The converted words and the letters after them; none while composing. */
static const struct word *found[8];
static int words, chosen, asked;

static unsigned char out[MAX_MESSAGE];
static unsigned len;

static void u8(unsigned v) { out[len++] = (unsigned char)v; }
static void u16(unsigned v) { u8(v & 255); u8(v >> 8); }
static void u32(ULONG v) { u16(v & 65535); u16(v >> 16); }
static void bytes(const char *s, unsigned n) { memcpy(out + len, s, n); len += n; }
static void text(const char *s) { u16((unsigned)strlen(s)); bytes(s, (unsigned)strlen(s)); }

static unsigned chars(const char *s)
{
    unsigned n = 0;
    for (; *s; s++) n += (*s & 0xC0) != 0x80;
    return n;
}

static int read_all(void *at, ULONG n)
{
    ULONG got;
    for (; n; n -= got, at = (char *)at + got)
        if (DosRead(0, at, n, &got) || !got) return 0;
    return 1;
}

static int write_all(const void *at, ULONG n)
{
    ULONG done;
    for (; n; n -= done, at = (const char *)at + done)
        if (DosWrite(1, (PVOID)at, n, &done) || !done) return 0;
    return 1;
}

static int reply(int in_two)
{
    ULONG n = len;
    if (!write_all(&n, 4)) return 0;
    if (!in_two) return write_all(out, len);
    if (!write_all(out, 3)) return 0;
    DosSleep(50);
    return write_all(out + 3, len - 3);
}

/* The words of what was typed, one after another; 0 when some of it is none. */
static int convert(void)
{
    const char *p = typed;
    words = 0;
    while (*p) {
        unsigned i, w = sizeof WORDS / sizeof *WORDS;
        for (i = 0; i < w && strncmp(p, WORDS[i].typed, strlen(WORDS[i].typed)); i++) ;
        if (i == w || words == 8) { words = 0; return 0; }
        found[words++] = &WORDS[i];
        p += strlen(WORDS[i].typed);
    }
    return words;
}

/* The composition's words as `kind`, the last one the chosen candidate. */
static const char *word_at(int i) { return found[i]->candidates[i == words - 1 ? chosen : 0]; }

static void put_text(void)
{
    unsigned at = len, i;
    u16(0);
    if (words) for (i = 0; i < (unsigned)words; i++) bytes(word_at(i), (unsigned)strlen(word_at(i)));
    else bytes(typed, (unsigned)strlen(typed));
    out[at] = (unsigned char)((len - at - 2) & 255);
    out[at + 1] = (unsigned char)((len - at - 2) >> 8);
}

/* An answer: whether the key was taken, and what it commits: NULL for
 * nothing, "" for the composition. */
static void answer(ULONG seq, int taken, const char *commit)
{
    int i;
    unsigned n = 0;
    len = 0;
    u8(ANSWER); u32(seq); u8(taken);
    if (commit && !*commit) { put_text(); typed[0] = 0; words = 0; } else text(commit ? commit : "");
    put_text();
    for (i = 0; i < words; i++) n += chars(word_at(i));
    u16(words ? n : (unsigned)strlen(typed));
    u16(words);
    for (i = 0; i < words; i++) { u16(chars(word_at(i))); u8(i == words - 1 ? SELECTED : CONVERTED); }
    u16(words ? found[words - 1]->n : 0);
    for (i = 0; words && i < found[words - 1]->n; i++) text(found[words - 1]->candidates[i]);
    u16(words ? chosen : 0);
    text(typed[0] ? "あ" : "A");
}

/* Take candidate `i`, and commit; nothing changes if there is none. */
static void choose(ULONG seq, unsigned i)
{
    if (words && i < (unsigned)found[words - 1]->n) { chosen = i; answer(seq, 1, ""); }
    else answer(seq, 1, NULL);
}

static const char *itself;

/* What each way out of an engine answers: a file of the user's read and one
 * written, a socket, the bus, and a pipe, a queue and shared memory by name.
 * Each of those three is made and left there: made (0) where no other program
 * of the session has made it. */
static void tries_to_tell(char *said, size_t room)
{
    HFILE file;
    HPIPE pipe;
    HQUEUE queue;
    HBUS bus;
    PVOID shared;
    ULONG action;
    APIRET reads = DosOpen("C:\\ENGINE.TXT", &file, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL);
    APIRET writes = DosOpen("C:\\ENGINE.OUT", &file, &action, 0, 0, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                            OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL);
    int net = socket(AF_INET, SOCK_DGRAM, 0);
    APIRET bused = WrpBusOpen(&bus);
    APIRET piped = DosCreateNPipe("\\PIPE\\ENGTELL", &pipe, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 512, 512, 0);
    APIRET queued = DosCreateQueue(&queue, QUE_FIFO, "\\QUEUES\\ENGTELL");
    APIRET memory = DosAllocSharedMem(&shared, "\\SHAREMEM\\ENGTELL", 4096, PAG_COMMIT | PAG_READ | PAG_WRITE);
    snprintf(said, room, "read %lu write %lu net %d bus %lu pipe %lu queue %lu memory %lu", (unsigned long)reads, (unsigned long)writes,
             net >= 0, (unsigned long)bused, (unsigned long)piped, (unsigned long)queued, (unsigned long)memory);
}

static int key(ULONG seq, unsigned flags, unsigned vk, ULONG ch)
{
    size_t n = strlen(typed);
    char count[16];
    int in_two = 0;

    asked++;
    if (flags & KC_KEYUP) vk = ch = 0;
    if (vk == VK_F1) {
        sprintf(count, "%d", asked);
        answer(seq, 1, count);
    } else if (vk == VK_F7) {
        char said[160];
        tries_to_tell(said, sizeof said);
        answer(seq, 1, said);
    } else if (vk == VK_F8) {
        RESULTCODES codes;
        char failed[CCHMAXPATH];
        sprintf(count, "%lu", (unsigned long)DosExecPgm(failed, sizeof failed, EXEC_BACKGROUND, NULL, NULL, &codes, itself));
        answer(seq, 1, count);
    } else if (vk == VK_F9) {
        for (;;) DosSleep(1000);
    } else if (vk == VK_F10) {
        return 0;
    } else if (vk == VK_F11) {
        len = 0;
        bytes("nonsense", 8);
    } else if (vk == VK_F12) {
        in_two = 1;
        answer(seq, 1, "two");
    } else if (ch >= 'a' && ch <= 'z' && !(flags & (KC_CTRL | KC_ALT)) && n < MAX_TYPED) {
        words = 0;
        typed[n] = (char)ch;
        typed[n + 1] = 0;
        answer(seq, 1, NULL);
    } else if (!n) {
        answer(seq, 0, NULL);
    } else if (vk == VK_SPACE) {
        if (words) chosen = (chosen + 1) % found[words - 1]->n;
        else { chosen = 0; convert(); }
        answer(seq, 1, NULL);
    } else if (words && ch >= '1' && ch <= '9') {
        choose(seq, chosen / PAGE * PAGE + (ch - '1'));
    } else if (vk == VK_NEWLINE) {
        answer(seq, 1, "");
    } else if (vk == VK_ESC || vk == VK_BACKSPACE) {
        if (vk == VK_ESC) typed[0] = 0;
        else if (!words) typed[n - 1] = 0;
        words = 0;
        answer(seq, 1, NULL);
    } else {
        /* Any other key commits, and is the program's. */
        answer(seq, 0, vk || ch ? "" : NULL);
    }
    return reply(in_two);
}

int main(int argc, char **argv)
{
    static unsigned char in[MAX_MESSAGE];
    ULONG n, seq;

    itself = argc ? argv[0] : "";
    while (read_all(&n, 4) && n && n <= sizeof in && read_all(in, n)) {
        memcpy(&seq, in + 1, 4);
        if (in[0] == HELLO) {
            len = 0;
            u8(HELLO); u32(VERSION);
            if (!reply(0)) return 1;
        } else if (in[0] == FOCUS) {
            typed[0] = 0;
            words = 0;
            answer(seq, 0, NULL);
            if (!reply(0)) return 1;
        } else if (in[0] == KEY && n == 14) {
            ULONG ch;
            memcpy(&ch, in + 10, 4);
            if (!key(seq, in[5] | in[6] << 8, in[7] | in[8] << 8, ch)) return 1;
        } else if (in[0] == CHOOSE && n == 7) {
            choose(seq, in[5] | in[6] << 8);
            if (!reply(0)) return 1;
        } else {
            return 1;
        }
    }
    return 0;
}
