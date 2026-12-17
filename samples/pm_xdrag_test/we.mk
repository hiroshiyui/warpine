# SPDX-License-Identifier: GPL-3.0-or-later
# samples/pm_xdrag_test/we.mk - pm_xdrag_test as a WE program
# (round nine follow-ups): `make we` (GCC, or CC=clang), after
# `cargo build --bin lx_link`; BUILD names where it goes. The parent of
# the Open Watcom build starts it as its child with the argument
# pm_xdrag_test_we.exe, and the other way round.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "pm_xdrag_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/pm_xdrag_test_we.exe
endif

$(BUILD)/pm_xdrag_test_we.o: pm_xdrag_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/pm_xdrag_test_we.exe: $(BUILD)/pm_xdrag_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

.PHONY: all
