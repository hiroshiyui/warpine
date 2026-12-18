// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test/cbterm.cc - a DLL whose termination throws
// (ADR-0207, second addendum of 2026-12-18): the SDK's _DLL_InitTerm calls
// __dll_terminate when the module is freed, and the exception leaves it
// for the catch around the program's DosFreeModule. The module is gone
// (its handle names nothing), the rest of its termination is skipped, and
// its objects stay until the process ends.
// Built as CBTERM.DLL, and as CBTERMWE.DLL for the WE program.

extern "C" int __dll_terminate(void)
{
    throw 8;
}
