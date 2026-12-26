# SPDX-License-Identifier: GPL-3.0-or-later
# samples/locale_test/we.mk - locale_test as a WE program
# (ADR-0233): `make we` (GCC, or CC=clang), after `cargo build --bin
# lx_link`; BUILD names where it goes: the same checks at 64 bits.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "locale_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/locale_test_we.exe
endif

$(BUILD)/locale_test_we.o: locale_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/locale_test_we.exe: $(BUILD)/locale_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

.PHONY: all
