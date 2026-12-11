# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_pm_controls/Makefile - dialogs, menus and controls in a WE PM
# program (ADR-0188 addendum): GCC (or clang: make CC=clang) with the
# SDK's C runtime built as x86-64 code, its resources compiled by os2rc,
# linked by `lx-link --we`. Build the tools first:
# cargo build --bin lx_link --bin os2rc.

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "we_pm_controls: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else
all: $(BUILD)/we_pm_controls.exe
endif

$(BUILD)/we_pm_controls.o: we_pm_controls.c we_pm_controls.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_pm_controls.res: we_pm_controls.rc we_pm_controls.h
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/we_pm_controls.exe: $(BUILD)/we_pm_controls.o $(BUILD)/we_pm_controls.res $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/we_pm_controls.res $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.res *.exe

.PHONY: all clean
