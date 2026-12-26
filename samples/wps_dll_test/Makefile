# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wps_dll_test/Makefile - a Workplace class in a DLL of its own
# (ADR-0162): the program and WPSMEMO.DLL both link WPSCLS.DLL, the SDK's
# Workplace classes as a DLL, which goes beside them. Built by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin somidl --bin os2rc.
include ../../sdk/os2.mk

BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL)),$(wildcard $(OS2_RC))),)
all:
	@echo "wps_dll_test: skipped, lx-link, somidl or os2rc not built (cargo build --bin lx_link --bin somidl --bin os2rc)"
else
all: $(BUILD)/wps_dll_test.exe $(BUILD)/wpsmemo.dll $(BUILD)/wpscls.dll
endif

# WPSCLS.DLL first: building it generates <wpabstract.h>.
$(BUILD)/memo.h $(BUILD)/memo.ih &: memo.idl $(SOMIDL) $(OS2_WPS_DLL) $(wildcard $(WARPINE_SDK)/include/*.idl)
	mkdir -p $(BUILD)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih -o $(BUILD) memo.idl

$(BUILD)/memo.o: memo.c $(BUILD)/memo.ih
	$(CC) $(CFLAGS) -c $< -o $@
$(BUILD)/main.o: main.c $(OS2_WPS_DLL)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/wpsmemo.dll: $(BUILD)/memo.o $(OS2_DLL0) $(OS2_WPS_DLL) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --export SOMInitModule $(OS2_DLL0) $(BUILD)/memo.o $(OS2_WPS_DLL) $(OS2_LIBC) -o $@
$(BUILD)/wps_dll_test.exe: $(BUILD)/main.o $(OS2_CRT0) $(OS2_WPS_DLL) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/main.o $(OS2_WPS_DLL) $(OS2_LIBC) -o $@
$(BUILD)/wpscls.dll: $(OS2_WPS_DLL)
	cp $< $@

# `make we` (round seven W5): the same three as WE modules, in $(BUILD)/we
# (their module names are the same): Memo registered from WPSMEMO.DLL's
# SOMInitModule, both linking the SDK's WE WPSCLS.DLL.
WE_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD)
we: $(BUILD)/we/wps_dll_test.exe $(BUILD)/we/wpsmemo.dll $(BUILD)/we/wpscls.dll
$(BUILD)/we/memo.o: memo.c $(BUILD)/memo.ih $(OS2_WE_WPS_DLL)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/main.o: main.c $(BUILD)/memo.h $(OS2_WE_WPS_DLL)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/wpsmemo.dll: $(BUILD)/we/memo.o $(OS2_WE_DLL0) $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --dll --export SOMInitModule $(OS2_WE_DLL0) $(BUILD)/we/memo.o $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC) -o $@
$(BUILD)/we/wps_dll_test.exe: $(BUILD)/we/main.o $(OS2_WE_CRT0) $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(BUILD)/we/main.o $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC) -o $@
$(BUILD)/we/wpscls.dll: $(OS2_WE_WPS_DLL)
	mkdir -p $(BUILD)/we
	cp $< $@

clean:
	rm -rf build

.PHONY: all clean we
