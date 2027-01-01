# SPDX-License-Identifier: GPL-3.0-or-later
# samples/thread_end_test/we.mk - thread_end_test as a WE program
# (ADR-0248): `make we` (GCC, or CC=clang), after `cargo build --bin
# lx_link`; BUILD names where it goes: the same checks at 64 bits.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "thread_end_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/thread_end_test_we.exe
endif

$(BUILD)/thread_end_test_we.o: thread_end_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/thread_end_test_we.exe: $(BUILD)/thread_end_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

.PHONY: all
