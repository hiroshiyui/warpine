# SPDX-License-Identifier: GPL-3.0-or-later
# samples/bus_test/Makefile - the system message bus (ADR-0166): a
# program and a copy of itself as a service, built by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "bus_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/bus_test.exe
endif

$(BUILD)/bus_test.o: bus_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/bus_test.exe: $(BUILD)/bus_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/bus_test.o $(OS2_LIBC) -o $@

# The same program as a WE program (ADR-0189): its any values at x86-64's
# pointer width.
we: $(BUILD)/bus_test_we.exe

$(BUILD)/bus_test_we.o: bus_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/bus_test_we.exe: $(BUILD)/bus_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all we clean
