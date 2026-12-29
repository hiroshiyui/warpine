# SPDX-License-Identifier: GPL-3.0-or-later
# samples/process_control_test/Makefile - priorities, and one program ending another
# (ADR-0247), for both widths from one source: `make`, GCC or clang
# (CC=clang), after `cargo build --bin lx_link`. BUILD names where they go.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS_BOTH = -std=gnu11 -Wall -Wextra
PARTS = process_control_test

ifeq ($(wildcard $(LX_LINK)),)
all lx we:
	@echo "process_control_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: lx we
lx: $(BUILD)/process_control_test.exe
we: $(BUILD)/process_control_test_we.exe
endif

DEPS = $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)

$(BUILD)/%.o: %.c $(DEPS)
	$(CC) $(OS2_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/%_we.o: %.c $(DEPS)
	$(CC) $(OS2_WE_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/process_control_test.exe: $(PARTS:%=$(BUILD)/%.o) $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(PARTS:%=$(BUILD)/%.o) $(OS2_LIBC) -o $@

$(BUILD)/process_control_test_we.exe: $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all lx we clean
