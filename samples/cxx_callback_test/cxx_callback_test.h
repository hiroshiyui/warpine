// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test - what its files share.
#ifndef CXX_CALLBACK_TEST_H
#define CXX_CALLBACK_TEST_H

#include <os2.h>

// Print a check's line and count it; the last line.
void check(const char *what, bool ok);
int done();

struct Thrown { int code; };

// Counts its destructor's runs: frames left by an exception run them.
extern int guards_ended;
struct Guard { ~Guard() { guards_ended++; } };

static const ULONG UM_THROW = WM_USER + 1;   // throws Thrown{mp1}
static const ULONG UM_PLAIN = WM_USER + 3;   // returns 7
static const ULONG ID_DLG = 100;             // cxx_callback_test.rc's dialog

// A procedure as WinSetHook, or a message's parameter, takes it (through a
// function type any converts to).
template <typename F> static PFN as_pfn(F *f) { return reinterpret_cast<PFN>(reinterpret_cast<void (*)()>(f)); }

// more_calls.cc: the kinds of call no other check throws in.
void more_checks(HAB hab, HWND frame, HWND client);

// two_programs.cc: drags, sends and tracking, with a second program (this
// one again, `child`) and the session's script.
int two_programs(bool child);

#endif
