# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wps_object_test/Makefile - a Workplace object class of the
# program's own over the SDK's WPObject (libwps, ADR-0129), bound by
# somidl and built by GCC or clang.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin somidl.
include ../../sdk/os2.mk

BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL))),)
all:
	@echo "wps_object_test: skipped, lx-link or somidl not built (cargo build --bin lx_link --bin somidl)"
else
all: $(BUILD)/wps_object_test.exe $(BUILD)/wps_object_test_checked.exe $(BUILD)/wpsplain.dll
endif

# libwps first: it generates <wpobject.h>, which note.h includes.
$(BUILD)/note.h $(BUILD)/note.ih &: note.idl $(SOMIDL) $(OS2_LIBWPS) $(wildcard $(WARPINE_SDK)/include/*.idl)
	mkdir -p $(BUILD)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih -o $(BUILD) note.idl

# WPSPLAIN.DLL: a plain SOM class the program registers and never links.
$(BUILD)/plain.h $(BUILD)/plain.ih &: plain.idl $(SOMIDL) $(wildcard $(WARPINE_SDK)/include/*.idl)
	mkdir -p $(BUILD)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih -o $(BUILD) plain.idl
$(BUILD)/plain.o: plain.c $(BUILD)/plain.ih
	$(CC) $(CFLAGS) -c $< -o $@
$(BUILD)/wpsplain.dll: $(BUILD)/plain.o $(OS2_DLL0) $(OS2_LIBC)
	$(LX_LINK) --dll --export SOMInitModule $(OS2_DLL0) $(BUILD)/plain.o $(OS2_LIBC) -o $@

$(BUILD)/note.o: note.c note_res.h $(BUILD)/note.ih
	$(CC) $(CFLAGS) -c $< -o $@
$(BUILD)/main.o: main.c $(BUILD)/note.h
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/note.res: note.rc note_res.h
	mkdir -p $(BUILD)
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/wps_object_test.exe: $(BUILD)/note.o $(BUILD)/main.o $(BUILD)/note.res $(OS2_CRT0) $(OS2_LIBWPS) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/note.o $(BUILD)/main.o $(BUILD)/note.res $(OS2_LIBWPS) $(OS2_LIBC) -o $@

# The same program over the checked libwps (ADR-0191 addendum, enforcement
# part 2): the classes' invariants checked after every change of a list, a
# broken one ending the program with its reason.
$(BUILD)/wps_object_test_checked.exe: $(BUILD)/note.o $(BUILD)/main.o $(BUILD)/note.res $(OS2_CRT0) $(OS2_LIBWPS_CHECKED) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/note.o $(BUILD)/main.o $(BUILD)/note.res $(OS2_LIBWPS_CHECKED) $(OS2_LIBC) -o $@

# The same program as a WE program with the x86-64 Workplace Shell
# classes (ADR-0189); WE programs load no 32-bit DLLs, so wpsplain.dll is
# not built for it.
we: $(BUILD)/wps_object_test_we.exe

$(BUILD)/we_note.o: note.c note_res.h $(BUILD)/note.ih $(OS2_WE_LIBWPS)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD) -c $< -o $@
$(BUILD)/we_main.o: main.c $(BUILD)/note.h $(OS2_WE_LIBWPS)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD) -c $< -o $@
$(BUILD)/wps_object_test_we.exe: $(BUILD)/we_note.o $(BUILD)/we_main.o $(BUILD)/note.res $(OS2_WE_CRT0) $(OS2_WE_LIBWPS) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(BUILD)/we_note.o $(BUILD)/we_main.o $(BUILD)/note.res $(OS2_WE_LIBWPS) $(OS2_WE_LIBC) -o $@

clean:
	rm -rf build

.PHONY: all we clean
