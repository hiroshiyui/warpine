/* SPDX-License-Identifier: GPL-3.0-or-later */
/* messages.c - the errors of the calls on queues, messages, hooks, input,
 * accelerators, the system's values and DDE. */
#include "pm_errors.h"

static void queues(void)
{
    QMSG qmsg;

    P(WinCreateMsgQueue, PMERR_MSG_QUEUE_ALREADY_EXISTS, "a second one", WinCreateMsgQueue(hab, 0) == NULLHANDLE);
    P(WinDestroyMsgQueue, PMERR_INVALID_HMQ, "no such queue", !WinDestroyMsgQueue((HMQ)BAD));
    P(WinPostQueueMsg, PMERR_INVALID_HMQ, "no such queue", !WinPostQueueMsg((HMQ)BAD, WM_USER, NULL, NULL));
    P(WinQueryCp, PMERR_INVALID_HMQ, "no such queue", WinQueryCp((HMQ)BAD) == 0);
    P(WinSetCp, PMERR_INVALID_HMQ, "no such queue", !WinSetCp((HMQ)BAD, 850));
    P(WinSetCp, PMERR_RESOURCE_NOT_FOUND, "a code page there is not", !WinSetCp(hmq, 7777));
    P(WinQueryCpList, PMERR_INVALID_PARAMETERS, "no memory for it", WinQueryCpList(hab, 100, nothing) == 0);
    P(WinGetMsg, PMERR_INVALID_HWND, "no such window", !WinGetMsg(hab, &qmsg, BAD_HWND, 0, 0));
    P(WinGetMsg, PMERR_INVALID_PARAMETERS, "no memory for it", !WinGetMsg(hab, nothing, NULLHANDLE, 0, 0));
    P(WinPeekMsg, PMERR_INVALID_HWND, "no such window", !WinPeekMsg(hab, &qmsg, BAD_HWND, 0, 0, PM_NOREMOVE));
    P(WinPeekMsg, PMERR_INVALID_FLAG, "a flag PM does not define", !WinPeekMsg(hab, &qmsg, NULLHANDLE, 0, 0, 0x4000));
    WinPostMsg(client, WM_USER, NULL, NULL);
    P(WinPeekMsg, PMERR_INVALID_PARAMETERS, "no memory for it", !WinPeekMsg(hab, nothing, NULLHANDLE, 0, 0, PM_NOREMOVE));
    P(WinGetDlgMsg, PMERR_INVALID_HWND, "no such dialog", !WinGetDlgMsg(BAD_HWND, &qmsg));
    P(WinGetDlgMsg, PMERR_INVALID_PARAMETERS, "no memory for it", !WinGetDlgMsg(frame, nothing));
}

static void sent(void)
{
    P(WinPostMsg, PMERR_INVALID_HWND, "no such window", !WinPostMsg(BAD_HWND, WM_USER, NULL, NULL));
    P(WinSendMsg, PMERR_INVALID_HWND, "no such window", WinSendMsg(BAD_HWND, WM_USER, NULL, NULL) == 0);
    P(WinSendDlgItemMsg, PMERR_INVALID_HWND, "no such dialog", WinSendDlgItemMsg(BAD_HWND, 1, WM_USER, NULL, NULL) == 0);
    P(WinSendDlgItemMsg, PMERR_INVALID_HWND, "no such item", WinSendDlgItemMsg(frame, 77, WM_USER, NULL, NULL) == 0);
    P(WinBroadcastMsg, PMERR_INVALID_HWND, "no such window", !WinBroadcastMsg(BAD_HWND, WM_USER, NULL, NULL, BMSG_SEND));
    P(WinBroadcastMsg, PMERR_INVALID_FLAG, "a flag no one named", !WinBroadcastMsg(frame, WM_USER, NULL, NULL, 0x8000));
    P(WinDefWindowProc, PMERR_INVALID_HWND, "no such window", WinDefWindowProc(BAD_HWND, WM_USER, NULL, NULL) == 0);
    P(WinDefDlgProc, PMERR_INVALID_HWND, "no such window", WinDefDlgProc(BAD_HWND, WM_USER, NULL, NULL) == 0);
    P(WinStartTimer, PMERR_INVALID_HWND, "no such window", WinStartTimer(hab, BAD_HWND, 1, 100) == 0);
    P(WinStopTimer, PMERR_INVALID_HWND, "no such window", !WinStopTimer(hab, BAD_HWND, 1));
    P(WinSetHook, PMERR_INVALID_HMQ, "no such queue", !WinSetHook(hab, (HMQ)BAD, HK_INPUT, (PFN)forget, NULLHANDLE));
    P(WinSetHook, PMERR_INVALID_PARAMETERS, "a hook never called", !WinSetHook(hab, HMQ_CURRENT, HK_LOADER, (PFN)forget, NULLHANDLE));
    P(WinSetHook, PMERR_PARAMETER_OUT_OF_RANGE, "no such hook", !WinSetHook(hab, HMQ_CURRENT, 999, (PFN)forget, NULLHANDLE));
    P(WinReleaseHook, PMERR_INVALID_HMQ, "no such queue", !WinReleaseHook(hab, (HMQ)BAD, HK_INPUT, (PFN)forget, NULLHANDLE));
    P(WinReleaseHook, PMERR_PARAMETER_OUT_OF_RANGE, "it is not set", !WinReleaseHook(hab, HMQ_CURRENT, HK_INPUT, (PFN)forget, NULLHANDLE));
}

static void input(void)
{
    POINTL pt;
    QMSG qmsg = { 0 };
    static BYTE keys[256];
    MQINFO info;
    ACCELTABLE one = { 1, 850, { { AF_CHAR, 'a', 1 } } };
    HACCEL table = WinCreateAccelTable(hab, &one);
    needs("an accelerator table", table != NULLHANDLE);

    P(WinDispatchMsg, PMERR_PARAMETER_OUT_OF_RANGE, "no message", WinDispatchMsg(hab, NULL) == 0);
    P(WinGetKeyState, PMERR_INVALID_HWND, "no such desktop", WinGetKeyState(BAD_HWND, VK_SHIFT) == 0);
    P(WinGetPhysKeyState, PMERR_INVALID_HWND, "no such desktop", WinGetPhysKeyState(BAD_HWND, 1) == 0);
    P(WinQueryPointerPos, PMERR_INVALID_HWND, "no such desktop", !WinQueryPointerPos(BAD_HWND, &pt));
    P(WinSetPointerPos, PMERR_INVALID_HWND, "no such desktop", !WinSetPointerPos(BAD_HWND, 1, 1));
    P(WinSetKeyboardStateTable, PMERR_INVALID_HWND, "no such desktop", !WinSetKeyboardStateTable(BAD_HWND, keys, FALSE));
    P(WinEnablePhysInput, PMERR_INVALID_HWND, "no such desktop", !WinEnablePhysInput(BAD_HWND, TRUE));
    P(WinIsPhysInputEnabled, PMERR_INVALID_HWND, "no such desktop", !WinIsPhysInputEnabled(BAD_HWND));
    P(WinSetSysModalWindow, PMERR_INVALID_HWND, "no such window", !WinSetSysModalWindow(HWND_DESKTOP, BAD_HWND));
    P(WinQuerySysModalWindow, PMERR_INVALID_HWND, "no such desktop", WinQuerySysModalWindow(BAD_HWND) == NULLHANDLE);
    P(WinQueryObjectWindow, PMERR_INVALID_HWND, "no such desktop", WinQueryObjectWindow(BAD_HWND) == NULLHANDLE);
    P(WinQueryQueueInfo, PMERR_INVALID_HMQ, "no such queue", !WinQueryQueueInfo((HMQ)BAD, &info, sizeof info));
    P(WinCancelShutdown, PMERR_INVALID_HMQ, "no such queue", !WinCancelShutdown((HMQ)BAD, TRUE));
    P(WinSetMsgMode, PMERR_INVALID_PARAMETERS, "no such mode", !WinSetMsgMode(hab, (PSZ)"Class", 9));
    P(WinSetSynchroMode, PMERR_INVALID_PARAMETERS, "no such mode", !WinSetSynchroMode(hab, 9));
    P(WinQueryAccelTable, PMERR_INVALID_HWND, "no such window", WinQueryAccelTable(hab, BAD_HWND) == NULLHANDLE);
    P(WinCopyAccelTable, PMERR_INVALID_HACCEL, "no such table", WinCopyAccelTable((HACCEL)BAD, NULL, 0) == 0);
    P(WinDestroyAccelTable, PMERR_INVALID_HACCEL, "no such table", !WinDestroyAccelTable((HACCEL)BAD));
    P(WinLoadAccelTable, PMERR_RESOURCE_NOT_FOUND, "no such resource", WinLoadAccelTable(hab, NULLHANDLE, 999) == NULLHANDLE);
    P(WinSetAccelTable, PMERR_INVALID_HWND, "no such window", !WinSetAccelTable(hab, table, BAD_HWND));
    P(WinSetAccelTable, PMERR_INVALID_HACCEL, "no such table", !WinSetAccelTable(hab, (HACCEL)BAD, frame));
    P(WinTranslateAccel, PMERR_INVALID_HWND, "no such window", !WinTranslateAccel(hab, BAD_HWND, table, &qmsg));
    qmsg.hwnd = frame;
    qmsg.msg = WM_CHAR;
    P(WinTranslateAccel, PMERR_INVALID_PARAMETERS, "no message", !WinTranslateAccel(hab, frame, table, NULL));
    P(WinTranslateAccel, PMERR_INVALID_HACCEL, "no such table", !WinTranslateAccel(hab, frame, (HACCEL)BAD, &qmsg));
    WinDestroyAccelTable(table);
}

static void the_system(void)
{
    LONG red = 0x00FF0000L;

    P(WinQuerySysValue, PMERR_INVALID_HWND, "no such desktop", WinQuerySysValue(BAD_HWND, SV_CXSCREEN) == 0);
    P(WinQuerySysValue, PMERR_PARAMETER_OUT_OF_RANGE, "no such value", WinQuerySysValue(HWND_DESKTOP, 999) == 0);
    P(WinSetSysValue, PMERR_INVALID_HWND, "no such desktop", !WinSetSysValue(BAD_HWND, SV_DBLCLKTIME, 400));
    P(WinSetSysValue, PMERR_PARAMETER_OUT_OF_RANGE, "a value nobody sets", !WinSetSysValue(HWND_DESKTOP, SV_CXSCREEN, 400));
    P(WinQuerySysColor, PMERR_INVALID_HWND, "no such desktop", WinQuerySysColor(BAD_HWND, SYSCLR_WINDOW, 0) == 0);
    P(WinQuerySysColor, PMERR_PARAMETER_OUT_OF_RANGE, "no such colour", WinQuerySysColor(HWND_DESKTOP, 999, 0) == 0);
    P(WinSetSysColors, PMERR_INVALID_HWND, "no such desktop", !WinSetSysColors(BAD_HWND, 0, LCOLF_CONSECRGB, SYSCLR_WINDOW, 1, &red));
    P(WinSetSysColors, PMERR_INVALID_FLAG, "no such option", !WinSetSysColors(HWND_DESKTOP, 0x4000, LCOLF_CONSECRGB, SYSCLR_WINDOW, 1, &red));
    P(WinSetSysColors, PMERR_PARAMETER_OUT_OF_RANGE, "no such colour", !WinSetSysColors(HWND_DESKTOP, 0, LCOLF_CONSECRGB, 999, 1, &red));
    P(WinAlarm, PMERR_INVALID_HWND, "no such desktop", !WinAlarm(BAD_HWND, WA_NOTE));
    P(WinAlarm, PMERR_INVALID_PARM, "no such sound", !WinAlarm(HWND_DESKTOP, 999));
}

static void dde(void)
{
    CONVCONTEXT context = { 0 };
    context.cb = sizeof context;
    P(WinDdeInitiate, PMERR_INVALID_HWND, "no such window", !WinDdeInitiate(BAD_HWND, (PCSZ)"App", (PCSZ)"Topic", &context));
    P(WinDdeInitiate, PMERR_INVALID_STRING_PARM, "a name nowhere", !WinDdeInitiate(client, (PCSZ)NOWHERE, (PCSZ)"Topic", &context));
    P(WinDdeInitiate, PMERR_INVALID_PARM, "a context nowhere", !WinDdeInitiate(client, (PCSZ)"App", (PCSZ)"Topic", (PCONVCONTEXT)NOWHERE));
    P(WinDdeRespond, PMERR_INVALID_HWND, "no such window", WinDdeRespond(BAD_HWND, client, (PCSZ)"App", (PCSZ)"Topic", &context) == 0);
    P(WinDdeRespond, PMERR_INVALID_STRING_PARM, "a name nowhere", WinDdeRespond(client, client, (PCSZ)"App", (PCSZ)NOWHERE, &context) == 0);
    P(WinDdeRespond, PMERR_INVALID_PARM, "a context nowhere", WinDdeRespond(client, client, (PCSZ)"App", (PCSZ)"Topic", (PCONVCONTEXT)NOWHERE) == 0);
    P(WinDdePostMsg, PMERR_INVALID_HWND, "no such window", !WinDdePostMsg(BAD_HWND, client, WM_DDE_TERMINATE, NULL, 0));
    P(WinDdePostMsg, PMERR_INVALID_FLAG, "a flag no one named", !WinDdePostMsg(client, client, WM_DDE_TERMINATE, NULL, 0x8000));
    P(WinDdePostMsg, PMERR_INVALID_PARM, "a DDESTRUCT nowhere", !WinDdePostMsg(client, client, WM_DDE_DATA, (PDDESTRUCT)NOWHERE, 0));
    P(WinDdePostMsg, PMERR_PARAMETER_OUT_OF_RANGE, "no DDE message", !WinDdePostMsg(client, client, WM_USER, NULL, 0));
}

void messages(void)
{
    queues();
    sent();
    input();
    the_system();
    dde();
}

void messages_without_queue(void)
{
    MQINFO info;
    QMSG qmsg;
    POINTL pt;
    P(WinGetMsg, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0));
    P(WinPeekMsg, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinPeekMsg(hab, &qmsg, NULLHANDLE, 0, 0, PM_NOREMOVE));
    P(WinSetAccelTable, PMERR_NO_MSG_QUEUE, "no queue for it", !WinSetAccelTable(hab, NULLHANDLE, NULLHANDLE));
    P(WinGetDlgMsg, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinGetDlgMsg(frame, &qmsg));
    P(WinCallMsgFilter, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinCallMsgFilter(hab, &qmsg, 1));
    P(WinQueryQueueInfo, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinQueryQueueInfo(HMQ_CURRENT, &info, sizeof info));
    P(WinCancelShutdown, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinCancelShutdown(HMQ_CURRENT, TRUE));
    P(WinSetMsgMode, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinSetMsgMode(hab, (PSZ)"Class", SMD_DELAYED));
    P(WinSetSynchroMode, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinSetSynchroMode(hab, SSM_MIXED));
    P(WinWaitMsg, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinWaitMsg(hab, 0, 0));
    P(WinQueryMsgPos, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinQueryMsgPos(hab, &pt));
    P(WinQueryMsgTime, PMERR_NO_MSG_QUEUE, "a thread without a queue", WinQueryMsgTime(hab) == 0);
}
