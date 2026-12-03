# SPDX-License-Identifier: GPL-3.0-or-later
# apps/sort/Makefile - SORT.EXE (ADR-0152 addendum), built with Warpine's SDK by GCC
# or clang (make CC=clang); BUILD is where everything goes. Build the
# linker first: cargo build --bin lx_link.
include ../../sdk/os2.mk

BUILD  ?= .
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I../common

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "sort: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/sort.exe
endif

$(BUILD)/sort.o: sort.c ../common/lines.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/sort.exe: $(BUILD)/sort.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

# `make install` (ADR-0152 addendum): C:\WARPINE\BIN on Warpine's drive C, which the
# default PATH names.
XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/BIN

install: $(BUILD)/sort.exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/sort.exe "$(INSTALL_DIR)/SORT.EXE"

clean:
	rm -f *.o *.exe

.PHONY: all clean install
