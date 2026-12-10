# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_socket_test/Makefile - a WE program's sockets through TCPIP64
# (ADR-0181): GCC (or clang: make CC=clang) builds x86-64 objects with the
# SDK's headers, `lx-link --we` links them with the SDK's C runtime built as
# x86-64 code. Build lx-link first: cargo build --bin lx_link.

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_socket_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_socket_test.exe
endif

$(BUILD)/we_socket_test.o: we_socket_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_socket_test.exe: $(BUILD)/we_socket_test.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
