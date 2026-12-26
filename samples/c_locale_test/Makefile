# SPDX-License-Identifier: GPL-3.0-or-later
# samples/c_locale_test/Makefile - <locale.h> of Warpine's C library
# (ADR-0235), built by GCC or clang (make CC=clang) as a 32-bit program, and
# as a WE program with `make we`. Build lx-link first: cargo build --bin
# lx_link. BUILD is where the objects and the programs go.

include ../../sdk/os2.mk

BUILD ?= .
WARNINGS = -std=gnu11 -Wall -Wextra
HEADERS = $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)

ifeq ($(wildcard $(LX_LINK)),)
all we:
	@echo "c_locale_test: skipped, $(LX_LINK) not built (cargo build --bin lx_link)"
else
all: $(BUILD)/c_locale_test.exe
we: $(BUILD)/c_locale_test_we.exe
endif

$(BUILD)/c_locale_test.o: c_locale_test.c $(HEADERS)
	$(CC) $(OS2_CFLAGS) $(WARNINGS) -c $< -o $@

$(BUILD)/c_locale_test.exe: $(BUILD)/c_locale_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

$(BUILD)/c_locale_test_we.o: c_locale_test.c $(HEADERS)
	$(CC) $(OS2_WE_CFLAGS) $(WARNINGS) -c $< -o $@

$(BUILD)/c_locale_test_we.exe: $(BUILD)/c_locale_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all we clean
