# SPDX-License-Identifier: GPL-3.0-or-later
# samples/missing_call_test/we.mk - WE modules that need what Warpine
# lacks, and a program that tries to start them (we_missing_test.c,
# ADR-0245): `make -f we.mk` (GCC, or CC=clang), after `cargo build --bin
# lx_link`; BUILD names where they go.
include ../../sdk/os2.mk

BUILD ?= .
# The DLLs the others are linked with, where no program finds them.
STAND = $(BUILD)/stand_ins
WE_CC = $(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror
WE_RUNTIME = $(OS2_WE_CRT0) $(OS2_WE_DLL0) $(OS2_WE_LIBC)

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "missing_call_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_missing_test.exe $(BUILD)/we_needs.exe $(BUILD)/we_needs.dll $(BUILD)/we_nowhere.exe $(BUILD)/we_nowhr.dll
endif

$(BUILD)/we_missing_test.o: we_missing_test.c
	$(WE_CC) -c $< -o $@
$(BUILD)/we_missing_test.exe: $(BUILD)/we_missing_test.o $(WE_RUNTIME)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

$(STAND):
	mkdir -p $@
$(STAND)/pmgpi.dll: stand_in.c | $(STAND)
	$(WE_CC) -DSTAND_IN=GpiCorrelateChain -c $< -o $(STAND)/pmgpi.o
	$(LX_LINK) --we --dll --export GpiCorrelateChain.366 $(STAND)/pmgpi.o -o $@
$(STAND)/nowhere.dll: stand_in.c | $(STAND)
	$(WE_CC) -DSTAND_IN=GoneByOrdinal -c $< -o $(STAND)/nowhere.o
	$(LX_LINK) --we --dll --export GoneByOrdinal.7 $(STAND)/nowhere.o -o $@

$(BUILD)/we_needs.o: we_missing_test.c
	$(WE_CC) -DNEEDS=GpiCorrelateChain -c $< -o $@
$(BUILD)/we_needs.exe: $(BUILD)/we_needs.o $(STAND)/pmgpi.dll $(WE_RUNTIME)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(STAND)/pmgpi.dll $(OS2_WE_LIBC) -o $@
$(BUILD)/we_needs.dll: $(BUILD)/we_needs.o $(STAND)/pmgpi.dll $(WE_RUNTIME)
	$(LX_LINK) --we --dll --gc-sections --export NeedsCall $(OS2_WE_DLL0) $< $(STAND)/pmgpi.dll $(OS2_WE_LIBC) -o $@

$(BUILD)/we_nowhr.o: we_missing_test.c
	$(WE_CC) -DNEEDS=GoneByOrdinal -c $< -o $@
$(BUILD)/we_nowhere.exe: $(BUILD)/we_nowhr.o $(STAND)/nowhere.dll $(WE_RUNTIME)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(STAND)/nowhere.dll $(OS2_WE_LIBC) -o $@
$(BUILD)/we_nowhr.dll: $(BUILD)/we_nowhr.o $(STAND)/nowhere.dll $(WE_RUNTIME)
	$(LX_LINK) --we --dll --gc-sections --export NeedsCall $(OS2_WE_DLL0) $< $(STAND)/nowhere.dll $(OS2_WE_LIBC) -o $@

.PHONY: all
