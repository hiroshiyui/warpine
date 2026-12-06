# SPDX-License-Identifier: GPL-3.0-or-later
# samples/file_thread_test/Makefile - a thread's file I/O beside its others (ADR-0168), built
# by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "file_thread_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/file_thread_test.exe
endif

$(BUILD)/file_thread_test.o: file_thread_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/file_thread_test.exe: $(BUILD)/file_thread_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/file_thread_test.o $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
