# SPDX-License-Identifier: GPL-3.0-or-later
# samples/host_notify_test/Makefile - notifications on the host's desktop (ADR-0171):
# WrpShowHostNotification, built by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "host_notify_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/host_notify_test.exe
endif

$(BUILD)/host_notify_test.o: host_notify_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/host_notify_test.exe: $(BUILD)/host_notify_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/host_notify_test.o $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
