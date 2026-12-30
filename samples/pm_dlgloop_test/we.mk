# SPDX-License-Identifier: GPL-3.0-or-later
# samples/pm_dlgloop_test/we.mk - pm_dlgloop_test as a WE program
# (ADR-0249): `make we` (GCC, or CC=clang), after `cargo build --bin
# lx_link --bin os2rc`; BUILD names where it goes. The same checks as the Open Watcom
# build.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "pm_dlgloop_test: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else
all: $(BUILD)/pm_dlgloop_test_we.exe
endif

$(BUILD)/pm_dlgloop_test_we.o: pm_dlgloop_test.c pm_dlgloop_test.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Wno-cast-function-type -c $< -o $@

$(BUILD)/pm_dlgloop_test_we.res: pm_dlgloop_test.rc pm_dlgloop_test.h
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/pm_dlgloop_test_we.exe: $(BUILD)/pm_dlgloop_test_we.o $(BUILD)/pm_dlgloop_test_we.res $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/pm_dlgloop_test_we.res $(OS2_WE_LIBC) -o $@

.PHONY: all
