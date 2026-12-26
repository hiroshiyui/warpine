# SPDX-License-Identifier: GPL-3.0-or-later
# apps/config/Makefile - System Setup, CONFIG.EXE (ADR-0204), built with
# Warpine's SDK by GCC or clang (make CC=clang); BUILD is where everything
# goes. Build the tools first: cargo build --bin lx_link --bin os2rc.
include ../../sdk/os2.mk

BUILD  ?= .
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I../common
HEADERS = config.h ../common/syscolors.h ../common/pkgversion.h ../common/pointer.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "config: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
we:
	@echo "config: WE build skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else
all: $(BUILD)/config.exe
we: $(BUILD)/config_we.exe
endif

$(BUILD)/config.o: config.c $(HEADERS)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/config.res: config.rc config.h
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/config.exe: $(BUILD)/config.o $(BUILD)/config.res $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(BUILD)/config.res $(OS2_LIBC) -o $@

# The same program as a WE program (64-bit, ADR-0148 addendum).
WE_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -I../common

$(BUILD)/config_we.o: config.c $(HEADERS)
	$(CC) $(WE_CFLAGS) -c $< -o $@

$(BUILD)/config_we.exe: $(BUILD)/config_we.o $(BUILD)/config.res $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/config.res $(OS2_WE_LIBC) -o $@

# `make install` (ADR-0150): C:\WARPINE\APPS\CONFIG on Warpine's drive C.
XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/APPS/CONFIG

install: $(BUILD)/config.exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/config.exe "$(INSTALL_DIR)/CONFIG.EXE"

install-we: $(BUILD)/config_we.exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/config_we.exe "$(INSTALL_DIR)/CONFIG.EXE"

clean:
	rm -f *.o *.res *.exe

.PHONY: all clean install we install-we
