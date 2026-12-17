// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test/cbinit.cc - a DLL whose initialization throws
// (ADR-0207 addendum 2026-12-18): the SDK's _DLL_InitTerm calls
// __dll_initialize at the module's load, and the exception leaves it for
// the catch around the program's DosLoadModule. The load fails as an
// initialization that returned 0 would: the program gets no handle.
// Built as CBINIT.DLL, and as CBINITWE.DLL for the WE program.

extern "C" int __dll_initialize(void)
{
    throw 7;
}
