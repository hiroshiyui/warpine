# SPDX-License-Identifier: GPL-3.0-or-later
# apps/textedit/Makefile - Text Editor (ADR-0148), built with Warpine's
# SDK by GCC or clang (make CC=clang); BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin os2rc.
include ../../sdk/os2.mk

BUILD  ?= .
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "textedit: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else
all: $(BUILD)/textedit.exe
endif

$(BUILD)/textedit.o: textedit.c textedit.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/textedit.res: textedit.rc textedit.h
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/textedit.exe: $(BUILD)/textedit.o $(BUILD)/textedit.res $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(BUILD)/textedit.res $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.res *.exe

.PHONY: all clean
