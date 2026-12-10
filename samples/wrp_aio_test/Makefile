# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wrp_aio_test/Makefile - asynchronous I/O through completion queues (ADR-0185), built
# by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "wrp_aio_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/wrp_aio_test.exe
endif

$(BUILD)/wrp_aio_test.o: wrp_aio_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/wrp_aio_test.exe: $(BUILD)/wrp_aio_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/wrp_aio_test.o $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
