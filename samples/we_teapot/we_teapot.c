/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_teapot - the Utah teapot, turning in a PM window, drawn by OpenGL,
 * OpenGL ES or Vulkan (ADR-0217). The three draw one scene (scene.c), so
 * their pictures can be compared; the menu changes between them. Drag it
 * with the mouse to turn it yourself.
 *
 *   we_teapot [gl | gles | vulkan]        turns until it is closed
 *   we_teapot test [gl | gles | vulkan]   draws a few frames with that one,
 *       or with each of the three in turn, says how that went, and shows
 *       the same view of it until it is closed */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "scene.h"
#include "we_teapot.h"

#define RENDERERS 3
#define TEST_FRAMES 30
#define TURN 6.2831853f
/* How long a turn takes, and the view the tests compare. */
#define TURN_MS 8000
#define REST 0.55f
#define TILT 0.45f
#define TITLE "The Utah teapot"
/* While PM waits in a loop of its own (a menu, a frame dragged), a timer
 * keeps the teapot turning. */
#define TIMER 1
#define LATE_MS 40

static const struct renderer *const renderers[RENDERERS] = { &opengl, &opengl_es, &vulkan };
static const char *const names[RENDERERS] = { "gl", "gles", "vulkan" };

static HAB hab;
static HWND frame, client;
static int current = -1, failures, testing, turning = 1, dragging, drawing, lost;
static float turned = REST, tilted = TILT;
static POINTS from;
static ULONG last_ms, second_ms, frames;

static ULONG now(void)
{
    ULONG ms = 0;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof ms);
    return ms;
}

/* Take the renderer `which`; 0 when there is no such driver. */
static int use(int which)
{
    HWND menu = WinWindowFromID(frame, FID_MENU);
    int i, r;

    if (current >= 0) renderers[current]->stop();
    current = -1;
    r = renderers[which]->start(hab, client);
    if (r != 1) renderers[which]->stop();
    if (r == 1) current = which;
    if (r < 0) failures++;
    printf(r == 1 ? "     %s: %s\n" : r ? "FAIL %s starts\n" : "skip %s: no driver here\n", renderers[which]->name, driver);
    fflush(stdout);
    for (i = 0; i < RENDERERS; i++)
        WinSendMsg(menu, MM_SETITEMATTR, MPFROM2SHORT(IDM_FIRST + i, TRUE), MPFROM2SHORT(MIA_CHECKED, i == current ? MIA_CHECKED : 0));
    second_ms = now();
    frames = 0;
    return r != 0;
}

static int draw(void)
{
    struct view view;
    RECTL size;
    int ok;

    if (drawing) return 1;
    if (current < 0) return 0;
    WinQueryWindowRect(client, &size);
    if (size.xRight < 1 || size.yTop < 1 || WinQueryWindowULong(frame, QWL_STYLE) & WS_MINIMIZED) { /* An icon. */
        DosSleep(LATE_MS);
        return 1;
    }
    drawing = 1;
    look(&view, turned, tilted, (int)size.xRight, (int)size.yTop);
    ok = renderers[current]->draw(&view);
    drawing = 0;
    return ok;
}

/* A frame of the running program: how far it has turned, and the title. */
static void next_frame(void)
{
    ULONG ms = now(), passed = ms - last_ms;
    char title[100];

    last_ms = ms;
    if (turning && !dragging) turned += TURN * (float)(passed < 200 ? passed : 200) / TURN_MS;
    if (turned > TURN) turned -= TURN;
    if (current >= 0 && draw()) lost = 0;
    else if (current >= 0 && (lost++ || !use(current) || current < 0)) {
        /* Its process is gone, and no other came, or that one draws no more. */
        puts("FAIL the renderer goes on drawing");
        if (current >= 0) renderers[current]->stop();
        current = -1;
        failures++;
        WinSetWindowText(frame, (PSZ)TITLE);
        return;
    }
    frames++;
    if (current >= 0 && ms - second_ms >= 1000) {
        snprintf(title, sizeof title, TITLE " - %s, %lu frames/s", renderers[current]->name, (unsigned long)(frames * 1000 / (ms - second_ms)));
        WinSetWindowText(frame, (PSZ)title);
        second_ms = ms;
        frames = 0;
    }
}

static void turn_by_itself(int on)
{
    turning = on;
    WinSendMsg(WinWindowFromID(frame, FID_MENU), MM_SETITEMATTR, MPFROM2SHORT(IDM_TURN, TRUE), MPFROM2SHORT(MIA_CHECKED, on ? MIA_CHECKED : 0));
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    POINTS at = { SHORT1FROMMP(mp1), SHORT2FROMMP(mp1) };
    USHORT command = SHORT1FROMMP(mp1);

    switch (msg) {
    case WM_PAINT: /* The renderer's picture stays. */
        WinEndPaint(WinBeginPaint(hwnd, NULLHANDLE, NULL));
        return 0;
    case WM_TIMER:
        if (!testing && now() - last_ms >= LATE_MS / 2) next_frame();
        return 0;
    case WM_BUTTON1DOWN:
        dragging = !testing;
        from = at;
        WinSetCapture(HWND_DESKTOP, hwnd);
        break;
    case WM_MOUSEMOVE:
        if (!dragging) break;
        turned += (float)(at.x - from.x) * 0.01f;
        tilted -= (float)(at.y - from.y) * 0.01f;
        tilted = tilted < -1.5f ? -1.5f : tilted > 1.5f ? 1.5f : tilted;
        from = at;
        break;
    case WM_BUTTON1UP:
        dragging = 0;
        WinSetCapture(HWND_DESKTOP, NULLHANDLE);
        break;
    case WM_COMMAND:
        if (testing) return 0;
        if (command >= IDM_FIRST && command <= IDM_LAST) { lost = 0; use(command - IDM_FIRST); }
        if (command == IDM_TURN) turn_by_itself(!turning);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* Every message that waits; 0 when one of them ends the program. */
static int messages(void)
{
    QMSG qmsg;
    while (WinPeekMsg(hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE)) {
        if (qmsg.msg == WM_QUIT) return 0;
        WinDispatchMsg(hab, &qmsg);
    }
    return 1;
}

/* A renderer's test: it starts, turns the teapot a little, and stops at the
 * view all three are compared at. */
static int test(int which)
{
    int i, ok = 1;
    if (!use(which)) return 1;
    for (i = 1; ok && current >= 0 && i <= TEST_FRAMES; i++) {
        turned = REST + (TEST_FRAMES - i) * 0.05f;
        ok = draw();
        if (!messages()) return 0;
    }
    ok = ok && current >= 0;
    printf("%s %s draws %d frames\n", ok ? "ok  " : "FAIL", renderers[which]->name, TEST_FRAMES);
    failures += !ok;
    return 1;
}

int main(int argc, char **argv)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX | FCF_MENU;
    HMQ hmq;
    QMSG qmsg;
    int i, which = -1, running = 1;

    testing = argc > 1 && strcmp(argv[1], "test") == 0;
    for (i = 0; i < RENDERERS; i++)
        if (argc > 1 + testing && strcmp(argv[1 + testing], names[i]) == 0) which = i;
    if (argc > 1 + testing && which < 0) {
        puts("usage: we_teapot [test] [gl | gles | vulkan]");
        return 2;
    }
    make_mesh();
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, (PSZ)"Teapot", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PSZ)"Teapot", (PSZ)TITLE, 0, NULLHANDLE, ID_MAIN, &client);
    WinSetWindowPos(frame, HWND_TOP, 60, 80, 560, 480, SWP_SIZE | SWP_MOVE | SWP_SHOW | SWP_ACTIVATE | SWP_ZORDER);
    turn_by_itself(1);

    if (testing) {
        for (i = 0; running && i < RENDERERS; i++)
            if (which < 0 || which == i) running = test(i);
        puts(!running ? "we_teapot: ended early" : failures ? "we_teapot: FAILED" : "we_teapot: all checks passed");
        fflush(stdout);
        while (running && WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    } else {
        /* The one asked for, or the first there is a driver for. */
        if (which >= 0) use(which);
        else for (i = RENDERERS - 1; i >= 0 && current < 0; i--) use(i);
        WinStartTimer(hab, client, TIMER, LATE_MS);
        last_ms = now();
        while (messages()) {
            if (current >= 0) next_frame();
            else DosSleep(LATE_MS);
        }
        WinStopTimer(hab, client, TIMER);
    }
    if (current >= 0) renderers[current]->stop();
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    puts("we_teapot: closed");
    return failures != 0;
}
