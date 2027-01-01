// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_tls_test/counted.h - an object that says when it goes.
#ifndef COUNTED_H
#define COUNTED_H

struct Counted {
    explicit Counted(char name);
    ~Counted();
    char name;
    int uses = 0;
};

// other.cc's: this file's compiler reaches it through other.cc's own
// function, which makes it in a thread at its first use there.
extern thread_local Counted elsewhere;

#endif
