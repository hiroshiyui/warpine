# SPDX-License-Identifier: GPL-3.0-or-later
# samples/console_errors/Makefile - the text console calls' errors, each provoked
# (ADR-0251), for both widths from one source: `make`, GCC or clang
# (CC=clang), after `cargo build --bin lx_link`. BUILD names where they go.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS_BOTH = -std=gnu11 -Wall -Wextra
PARTS = console_errors screen keeper spaces keyboard mouse

ifeq ($(wildcard $(LX_LINK)),)
all lx we:
	@echo "console_errors: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: lx we
lx: $(BUILD)/console_errors.exe
we: $(BUILD)/console_errors_we.exe
endif

DEPS = console_errors.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)

$(BUILD)/%.o: %.c $(DEPS)
	$(CC) $(OS2_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/%_we.o: %.c $(DEPS)
	$(CC) $(OS2_WE_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/console_errors.exe: $(PARTS:%=$(BUILD)/%.o) $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(PARTS:%=$(BUILD)/%.o) $(OS2_LIBC) -o $@

$(BUILD)/console_errors_we.exe: $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all lx we clean
