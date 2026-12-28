# SPDX-License-Identifier: GPL-3.0-or-later
# samples/api_abuse/Makefile - the calls under abuse (ADR-0244), for both
# widths from one source: `make` (the 32-bit program and the WE one), GCC or
# clang (CC=clang), after `cargo build --bin lx_link`. BUILD names where
# they go.
include ../../sdk/os2.mk

BUILD ?= .
CFLAGS_BOTH = -std=gnu11 -Wall -Wextra -Wno-cast-function-type -Wno-missing-field-initializers
PARTS = api_abuse things witness
# The same sources for the Presentation Manager's calls: a program that
# imports PMWIN has no text screen.
PM_PARTS = $(PARTS:%=%_pm) pm_things_pm

ifeq ($(wildcard $(LX_LINK)),)
all lx we:
	@echo "api_abuse: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: lx we
lx: $(BUILD)/api_abuse.exe $(BUILD)/api_abuse_pm.exe
we: $(BUILD)/api_abuse_we.exe $(BUILD)/api_abuse_pm_we.exe
endif

DEPS = abuse.h calls.inc hints.inc $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)

$(BUILD)/%.o: %.c $(DEPS)
	$(CC) $(OS2_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/%_we.o: %.c $(DEPS)
	$(CC) $(OS2_WE_CFLAGS) $(CFLAGS_BOTH) -c $< -o $@

$(BUILD)/%_pm.o: %.c $(DEPS)
	$(CC) $(OS2_CFLAGS) $(CFLAGS_BOTH) -DABUSE_PM -c $< -o $@

$(BUILD)/%_pm_we.o: %.c $(DEPS)
	$(CC) $(OS2_WE_CFLAGS) $(CFLAGS_BOTH) -DABUSE_PM -c $< -o $@

$(BUILD)/api_abuse_pm.exe: $(PM_PARTS:%=$(BUILD)/%.o) $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(PM_PARTS:%=$(BUILD)/%.o) $(OS2_LIBC) -o $@

$(BUILD)/api_abuse_pm_we.exe: $(PM_PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(PM_PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_LIBC) -o $@

$(BUILD)/api_abuse.exe: $(PARTS:%=$(BUILD)/%.o) $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(PARTS:%=$(BUILD)/%.o) $(OS2_LIBC) -o $@

$(BUILD)/api_abuse_we.exe: $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(PARTS:%=$(BUILD)/%_we.o) $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all lx we clean
