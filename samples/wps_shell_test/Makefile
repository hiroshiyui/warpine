# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wps_shell_test/Makefile - a program whose Workplace object calls
# the Workplace Shell process carries out (ADR-0162); it links no Workplace
# classes. Built by GCC or clang (`make CC=clang`); BUILD is where
# everything goes. Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "wps_shell_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/wps_shell_test.exe
endif

$(BUILD)/wps_shell_test.o: main.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/wps_shell_test.exe: $(BUILD)/wps_shell_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

clean:
	rm -rf build

.PHONY: all clean
