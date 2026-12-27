/* SPDX-License-Identifier: GPL-3.0-or-later
 * we_test_engine.c - an input method engine for the tests (ADR-0215): a WE
 * DLL on the C interface <wrpime.h>, converting a few fixed words. It is
 * no input method to use.
 *
 * Letters are composed; Space converts them and then chooses the next
 * candidate; a digit takes one of the nine on the chosen one's page, as does
 * a click on it, and commits; Enter commits, Esc gives up, Backspace takes a
 * letter back. A word it does not know stays as it was typed. For the tests:
 *   F1  commits how many keys it was asked about, so that a test can see
 *       which ones never reached it
 *   F6  crashes
 *   F7  tries what would take the typed text further (tries_to_tell) and
 *       commits what each try answered
 *   F8  tries to start a program, CMD.EXE, and commits what that answered
 *   F9  hangs, F10 ends, F11 answers nonsense, F12 answers in two parts
 *
 * As a program, `we_test_engine.exe` tries the interface itself, without Warpine: what
 * WrpImeCheck refuses and what WrpImeServeOver sends, in ok / FAIL lines.
 */
#define INCL_DOS
#define INCL_WIN
#define INCL_ERRORS
#include <wrpime.h>
#include <string.h>
#include <stdio.h>
#include <sys/socket.h>

enum { MAX_TYPED = 64, PAGE = 9, MAX_WORDS = 8 };

struct word { const char *typed; int n; const char *candidates[12]; };
static const struct word WORDS[] = {
    { "nihon", 3, { "日本", "二本", "にほん" } },
    { "kyou", 3, { "今日", "京", "きょう" } },
    { "ka", 2, { "か", "カ" } },
    { "ki", 12, { "き", "キ", "木", "気", "機", "黄", "樹", "記", "季", "期", "帰", "器" } },
};

static char typed[MAX_TYPED + 1];
/* The converted words and the letters after them; none while composing. */
static const struct word *found[MAX_WORDS];
static int words, chosen, asked;
/* How the next answer goes out, for F11 and F12. */
static enum { WHOLE, NONSENSE, IN_TWO } how;

static unsigned chars(const char *s)
{
    unsigned n = 0;
    for (; *s; s++) n += (*s & 0xC0) != 0x80;
    return n;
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

/* Word i as shown, the last one as the chosen candidate. */
static const char *word_at(int i) { return found[i]->candidates[i == words - 1 ? chosen : 0]; }

/* Fill in the state; `commit`: commit the composition first. */
static void state(PWRPIMEANSWER a, int commit)
{
    static char text[1024];
    static WRPIMESEGMENT segments[MAX_WORDS];
    int i;

    strcpy(text, words ? "" : typed);
    for (i = 0; i < words; i++) strcat(text, word_at(i));
    if (commit) { a->pszCommit = text; typed[0] = 0; words = 0; } else a->pszComposition = text;
    for (i = 0; i < words; i++) {
        segments[i].cch = (USHORT)chars(word_at(i));
        segments[i].usKind = i == words - 1 ? WRPIME_SELECTED : WRPIME_CONVERTED;
    }
    a->ulCursor = a->pszComposition ? chars(text) : 0;
    a->paSegments = segments;
    a->cSegments = words;
    if (words) {
        a->papszCandidates = found[words - 1]->candidates;
        a->cCandidates = found[words - 1]->n;
        a->ulSelected = chosen;
    }
    a->pszMode = typed[0] ? "あ" : "A";
}

static VOID focus(PVOID pv, BOOL text, PWRPIMEANSWER a)
{
    (void)pv; (void)text;
    typed[0] = 0;
    words = 0;
    state(a, 0);
}

/* Take candidate `i`, and commit; nothing changes if there is none. */
static VOID choose(PVOID pv, ULONG i, PWRPIMEANSWER a)
{
    int some = words && i < (ULONG)found[words - 1]->n;
    (void)pv;
    if (some) chosen = (int)i;
    a->fTaken = TRUE;
    state(a, some);
}

/* What each way out of an engine answers: a file of the user's read and one
 * written, one in the folder it is started in (and at the end whether it was
 * there already), a socket, the bus, and a pipe, a queue and shared memory by name.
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
    APIRET keeps = DosOpen("KEPT.TXT", &file, &action, 0, 0, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                           OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL);
    int kept = !keeps && action == FILE_EXISTED;
    int net = socket(AF_INET, SOCK_DGRAM, 0);
    APIRET bused = WrpBusOpen(&bus);
    APIRET piped = DosCreateNPipe("\\PIPE\\ENGTELL", &pipe, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 512, 512, 0);
    APIRET queued = DosCreateQueue(&queue, QUE_FIFO, "\\QUEUES\\ENGTELL");
    APIRET memory = DosAllocSharedMem(&shared, "\\SHAREMEM\\ENGTELL", 4096, PAG_COMMIT | PAG_READ | PAG_WRITE);
    snprintf(said, room, "read %lu write %lu keep %lu net %d bus %lu pipe %lu queue %lu memory %lu kept %d", (unsigned long)reads, (unsigned long)writes,
             (unsigned long)keeps, net >= 0, (unsigned long)bused, (unsigned long)piped, (unsigned long)queued, (unsigned long)memory, kept);
}

static VOID key(PVOID pv, const WRPIMEKEY *k, PWRPIMEANSWER a)
{
    static char said[160];
    size_t n = strlen(typed);
    BOOL up = (k->fsFlags & KC_KEYUP) != 0;
    unsigned vk = up ? 0 : k->usVk;
    ULONG ch = up ? 0 : k->ulChar;
    int commit = 0;

    asked++;
    a->fTaken = TRUE;
    said[0] = 0;
    if (vk == VK_F1) {
        sprintf(said, "%d", asked);
    } else if (vk == VK_F6) {
        static int *volatile nowhere;
        *nowhere = 0x7970;
    } else if (vk == VK_F7) {
        tries_to_tell(said, sizeof said);
    } else if (vk == VK_F8) {
        RESULTCODES codes;
        char failed[CCHMAXPATH];
        sprintf(said, "%lu", (unsigned long)DosExecPgm(failed, sizeof failed, EXEC_BACKGROUND, NULL, NULL, &codes, "CMD.EXE"));
    } else if (vk == VK_F9) {
        for (;;) DosSleep(1000);
    } else if (vk == VK_F10) {
        DosExit(EXIT_PROCESS, 1);
    } else if (vk == VK_F11) {
        how = NONSENSE;
    } else if (vk == VK_F12) {
        how = IN_TWO;
        strcpy(said, "two");
    } else if (ch >= 'a' && ch <= 'z' && !(k->fsFlags & (KC_CTRL | KC_ALT)) && n < MAX_TYPED) {
        words = 0;
        typed[n] = (char)ch;
        typed[n + 1] = 0;
    } else if (!n) {
        a->fTaken = FALSE;
    } else if (vk == VK_SPACE) {
        if (words) chosen = (chosen + 1) % found[words - 1]->n;
        else { chosen = 0; convert(); }
    } else if (words && ch >= '1' && ch <= '9') {
        choose(pv, chosen / PAGE * PAGE + (ch - '1'), a);
        return;
    } else if (vk == VK_NEWLINE) {
        commit = 1;
    } else if (vk == VK_ESC || vk == VK_BACKSPACE) {
        if (vk == VK_ESC) typed[0] = 0;
        else if (!words) typed[n - 1] = 0;
        words = 0;
    } else {
        /* Any other key commits, and is the program's. */
        a->fTaken = FALSE;
        commit = vk || ch;
    }
    state(a, commit);
    if (said[0]) a->pszCommit = said;
}

static const WRPIMEENGINE ENGINE = { focus, key, choose, "a1- ;ㄤ" };

static APIRET hear(PVOID p, ULONG cb, PULONG pcb) { return DosRead(0, p, cb, pcb); }

static APIRET say(const VOID *p, ULONG cb, PULONG pcb)
{
    static const char NOTHING[] = "\x08\0\0\0nonsense";
    if (how == NONSENSE) {
        /* In the answer's place. */
        how = WHOLE;
        DosWrite(1, (PVOID)NOTHING, sizeof NOTHING - 1, pcb);
        *pcb = cb;
        return NO_ERROR;
    }
    if (how == IN_TWO) {
        /* The interface sends the rest when this part is said to be all. */
        how = WHOLE;
        APIRET rc = DosWrite(1, (PVOID)p, 7, pcb);
        DosSleep(50);
        return rc;
    }
    return DosWrite(1, (PVOID)p, cb, pcb);
}

/* ---- /CHECK ---- */

static int failures;

static void ok(int good, const char *what)
{
    printf("%s: %s\n", good ? "ok" : "FAIL", what);
    failures += !good;
}

/* Whether WrpImeCheck's word on *a holds `why`; NULL: it takes *a. */
static int refused(const WRPIMEANSWER *a, const char *why)
{
    PCSZ said = WrpImeCheck(a);
    return why ? said && strstr((const char *)said, why) != NULL : !said;
}

/* A stream of a few requests, given and taken `step` bytes at a time. */
static unsigned char to_engine[256], from_engine[512];
static ULONG given, there, taken, step;

static APIRET give(PVOID p, ULONG cb, PULONG pcb)
{
    ULONG n = there - given;
    if (n > cb) n = cb;
    if (n > step) n = step;
    memcpy(p, to_engine + given, n);
    given += n;
    *pcb = n;
    return NO_ERROR;
}

static APIRET take(const VOID *p, ULONG cb, PULONG pcb)
{
    ULONG n = cb > step ? step : cb;
    if (n > sizeof from_engine - taken) return ERROR_DISK_FULL;
    memcpy(from_engine + taken, p, n);
    taken += n;
    *pcb = n;
    return NO_ERROR;
}

static void ask(const void *request, ULONG n)
{
    memcpy(to_engine + there, &n, 4);
    memcpy(to_engine + there + 4, request, n);
    there += 4 + n;
}

static VOID too_much(PVOID pv, ULONG i, PWRPIMEANSWER a) { (void)pv; (void)i; a->ulCursor = 1; }

static APIRET serve(const WRPIMEENGINE *engine, ULONG by)
{
    given = taken = 0;
    typed[0] = 0;
    words = 0;
    step = by;
    return WrpImeServeOver(engine, NULL, give, take);
}

int check(void)
{
    static const char *const LIST[] = { "日本", "二本" };
    static const WRPIMEENGINE CARELESS = { focus, key, too_much, "a1- ;ㄤ" }, LOUD = { focus, key, choose, "a\tb" };
    static const unsigned char REPLIES[] = {
        /* The version, the labels; request 5: "k" composed, mode あ. */
        15, 0, 0, 0, 1, 4, 0, 0, 0, 8, 0, 'a', '1', '-', ' ', ';', 0xE3, 0x84, 0xA4,
        26, 0, 0, 0, 4, 5, 0, 0, 0, 1, 0, 0, 1, 0, 'k', 1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0xE3, 0x81, 0x82, 0, 0,
    };
    WRPIMESEGMENT parts[2] = { { 1, WRPIME_CONVERTED }, { 1, WRPIME_SELECTED } };
    WRPIMEANSWER a;
    char longest[WRPIME_MAX_MODE + 2];
    ULONG by;
    int same = 1;

    memset(&a, 0, sizeof a);
    ok(refused(&a, NULL), "an answer of zeros is one");
    a.pszComposition = LIST[0];
    a.ulCursor = 2;
    a.paSegments = parts;
    a.cSegments = 2;
    a.papszCandidates = LIST;
    a.cCandidates = 2;
    a.ulSelected = 1;
    a.pszMode = "あ";
    ok(refused(&a, NULL), "a whole answer is one");
    a.ulCursor = 3;
    ok(refused(&a, "cursor"), "a cursor past the composition is none");
    a.ulCursor = 2;
    parts[1].cch = 2;
    ok(refused(&a, "cover"), "nor are segments past it");
    parts[1].cch = 0;
    ok(refused(&a, "empty"), "nor an empty segment");
    parts[1].cch = 1;
    a.ulSelected = 2;
    ok(refused(&a, "chosen"), "nor a candidate that is not there");
    a.ulSelected = 0;
    a.pszKeys = "1234567890";
    ok(refused(&a, NULL), "ten selection keys are not too many");
    a.pszKeys = "1234567890-";
    ok(refused(&a, "selection"), "eleven are");
    a.pszKeys = NULL;
    a.pszCommit = "a\tb";
    ok(refused(&a, "control"), "a control character is no text");
    a.pszCommit = "\xC0\x80";
    ok(refused(&a, "UTF-8"), "nor is an overlong one");
    a.pszCommit = "\xED\xA0\x80";
    ok(refused(&a, "UTF-8"), "nor a surrogate");
    a.pszCommit = "\xE6\x97";
    ok(refused(&a, "UTF-8"), "nor a character cut short");
    a.pszCommit = "\xF0\x9F\x98\x80";
    ok(refused(&a, NULL), "a character past U+FFFF is");
    memset(longest, 'm', sizeof longest);
    longest[sizeof longest - 1] = 0;
    a.pszMode = longest;
    ok(refused(&a, "mode"), "a mode's name has 8 characters");

    there = 0;
    ask("\x01\x02\0\0\0", 5);
    ask("\x03\x05\0\0\0\0\0\0\0\x25k\0\0\0", 14);
    for (by = 1; by <= sizeof to_engine; by *= 4)
        same &= serve(&ENGINE, by) == NO_ERROR && taken == sizeof REPLIES && !memcmp(from_engine, REPLIES, taken);
    ok(same, "requests are answered, however the stream cuts them");
    ask("\x09\x06\0\0\0\0\0", 7);
    ok(serve(&CARELESS, 64) == ERROR_INVALID_DATA && taken == sizeof REPLIES, "an answer that is none is not sent");
    there -= 1;
    ok(serve(&ENGINE, 64) == ERROR_BAD_FORMAT, "a request cut short is told");
    there = 0;
    ask("\x01\x02\0\0\0", 5);
    ok(serve(&LOUD, 64) == ERROR_INVALID_DATA && !taken, "a control character is no label");
    there = 0;
    ask("\x07\x01\0\0\0", 5);
    ok(serve(&ENGINE, 64) == ERROR_BAD_FORMAT && !taken, "so is one it does not know");
    printf("we_test_engine: %d failed\n", failures);
    return failures != 0;
}

APIRET WrpImeEngine(VOID) { return WrpImeServeOver(&ENGINE, NULL, hear, say); }

int main(void) { return check(); }
