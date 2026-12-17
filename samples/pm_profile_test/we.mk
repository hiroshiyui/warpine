# SPDX-License-Identifier: GPL-3.0-or-later
# samples/pm_profile_test/we.mk - pm_profile_test as a WE program
# (round nine follow-ups): `make we` (GCC, or CC=clang), after
# `cargo build --bin lx_link`; BUILD names where it goes: the same checks
# as the Open Watcom build's, the 1.x program list's queries among them.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "pm_profile_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/pm_profile_test_we.exe
endif

$(BUILD)/pm_profile_test_we.o: pm_profile_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/pm_profile_test_we.exe: $(BUILD)/pm_profile_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

.PHONY: all
