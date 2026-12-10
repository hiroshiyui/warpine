# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_hello/Makefile - a WE program (Warpine's 64-bit format,
# ADR-0179 / ADR-0180): GCC (or clang: make CC=clang) builds x86-64 objects
# with the SDK's headers, `lx-link --we` makes the WE executable. Build
# lx-link first: cargo build --bin lx_link. Run it with two arguments:
#   warpine we_hello.exe one two

include ../../sdk/os2.mk

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_hello: skipped, $(LX_LINK) not built (cargo build --bin lx_link)"
else
all: we_hello.exe
endif

we_hello.o: we_hello.c
	$(CC) $(OS2_WE_CFLAGS) -Wall -Wextra -c $< -o $@

we_hello.exe: we_hello.o $(OS2_WE_CRT0)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) we_hello.o -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
