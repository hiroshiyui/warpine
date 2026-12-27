# SPDX-License-Identifier: GPL-3.0-or-later
# apps/textedit/Makefile - Text Editor (ADR-0148), built with Warpine's
# SDK by GCC or clang (make CC=clang); BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin os2rc.
include ../../sdk/os2.mk

BUILD  ?= .
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -iquote .
# Its texts, and their translations (ADR-0237).
TEXTS   = texts.def ../common/texts.h
$(eval $(call OS2_TRANSLATE,textedit.rc,TEXTEDIT,../../texts,textedit))

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all:
	@echo "textedit: skipped, lx-link or os2rc not built (cargo build --bin lx_link --bin os2rc)"
else
all: $(BUILD)/textedit.exe translations
endif

$(BUILD)/textedit.o: textedit.c textedit.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/textedit.res: textedit.rc textedit.h textedit.ico $(TEXTS)
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/textedit.exe: $(BUILD)/textedit.o $(BUILD)/textedit.res $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(BUILD)/textedit.res $(OS2_LIBC) -o $@

# `make install` (ADR-0150): C:\WARPINE\APPS\TEXTEDIT on Warpine's drive C,
# with the help library and the translations beside the program.
XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/APPS/TEXTEDIT

install: $(BUILD)/textedit.exe textedit.hlp translations
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/textedit.exe "$(INSTALL_DIR)/TEXTEDIT.EXE"
	cp textedit.hlp "$(INSTALL_DIR)/TEXTEDIT.HLP"
	cp -r $(BUILD)/LANG "$(INSTALL_DIR)/"

# The package (ADR-0165, step 8): the program, its help library and
# WAP.TOML, packed by $(OS2_WAP) into textedit.wap and verified;
# `make install-package` drops it into C:\WARPINE\APPS, where the
# Workplace Shell gives it a program object.
PKG = $(BUILD)/wap-pkg

package: $(BUILD)/textedit.wap
$(BUILD)/textedit.wap: $(BUILD)/textedit.exe textedit.hlp $(OS2_TRANSLATIONS) WAP.TOML $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/textedit.exe $(PKG)/TEXTEDIT.EXE
	cp textedit.hlp $(PKG)/TEXTEDIT.HLP
	cp -r $(BUILD)/LANG $(PKG)/LANG
	cp ../../LICENSE $(PKG)/GPL3.TXT
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/textedit.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/textedit.wap "$(DRIVE_C)/WARPINE/APPS/TEXTEDIT.WAP"

# The help library (committed): compiled from textedit.ipf by the pinned
# Open Watcom wipfc (./vendor/setup_watcom.sh).
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
help:
	WATCOM=$(WATCOM_ROOT) WIPFC=$(WATCOM_ROOT)/wipfc $(WATCOM_ROOT)/binl64/wipfc -q textedit.ipf -o textedit.hlp

# The same program as a WE program (Warpine Executable, 64-bit; ADR-0148
# addendum): `make we` builds $(BUILD)/textedit_we.exe with the SDK's C runtime
# built as x86-64 code (`make -C ../../sdk we`).
WE_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -iquote .

ifeq ($(wildcard $(LX_LINK)),)
we:
	@echo "textedit: WE build skipped, lx-link not built (cargo build --bin lx_link)"
else
we: $(BUILD)/textedit_we.exe
endif

$(BUILD)/textedit_we.o: textedit.c textedit.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(WE_CFLAGS) -c $< -o $@

$(BUILD)/textedit_we.exe: $(BUILD)/textedit_we.o $(BUILD)/textedit.res $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/textedit.res $(OS2_WE_LIBC) -o $@

# `make install-we`: the WE program installed in its place, under the
# same name, with its help library.
install-we: $(BUILD)/textedit_we.exe textedit.hlp translations
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/textedit_we.exe "$(INSTALL_DIR)/TEXTEDIT.EXE"
	cp textedit.hlp "$(INSTALL_DIR)/TEXTEDIT.HLP"
	cp -r $(BUILD)/LANG "$(INSTALL_DIR)/"

clean:
	rm -rf *.o *.res *.exe *.wap wap-pkg LANG

.PHONY: all clean install help package install-package we install-we
