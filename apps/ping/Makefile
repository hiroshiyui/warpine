# SPDX-License-Identifier: GPL-3.0-or-later
# apps/ping/Makefile - PING.EXE (ADR-0152), built with Warpine's SDK by GCC
# or clang (make CC=clang); BUILD is where everything goes. Build the
# linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD  ?= .
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "ping: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/ping.exe
endif

$(BUILD)/ping.o: ping.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/ping.exe: $(BUILD)/ping.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

# `make install` (ADR-0152): C:\WARPINE\BIN on Warpine's drive C, which the
# default PATH names.
XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/BIN

install: $(BUILD)/ping.exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/ping.exe "$(INSTALL_DIR)/PING.EXE"

clean:
	rm -f *.o *.exe

.PHONY: all clean install
