# SPDX-License-Identifier: GPL-3.0-or-later
# samples/pm_clipshare_test/we.mk - pm_clipshare_test as a WE program
# (ADR-0249): `make we` (GCC, or CC=clang), after `cargo build --bin
# lx_link`; BUILD names where it goes. The same checks as the Open Watcom
# build.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "pm_clipshare_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/pm_clipshare_test_we.exe
endif

$(BUILD)/pm_clipshare_test_we.o: pm_clipshare_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Wno-cast-function-type -c $< -o $@

$(BUILD)/pm_clipshare_test_we.exe: $(BUILD)/pm_clipshare_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

.PHONY: all
