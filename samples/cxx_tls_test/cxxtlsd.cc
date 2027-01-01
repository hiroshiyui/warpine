// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_tls_test/cxxtlsd.cc - CXXTLSD.DLL: an object each thread has
// of its own in a DLL.
namespace {
struct Told {
    char *to = nullptr;
    ~Told() { if (to) *to = 'd'; }
};
thread_local Told told;
}

// Make the calling thread's object, which writes 'd' to `to` when it goes.
extern "C" void use_object(char *to) { told.to = to; }
