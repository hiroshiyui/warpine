# SPDX-License-Identifier: GPL-3.0-or-later
# apps/common/rust_tool.mk - a command-line tool written in Rust (ADR-0148
# addendum 2026-12-16, RIIR step 1), built with the guest crates' pinned
# nightly and Warpine's custom targets. A tool's Makefile sets TOOL and
# includes this file:
#
#   make              $(BUILD)/$(TOOL).exe      (i686-warpine-os2, 32-bit)
#   make we           $(BUILD)/$(TOOL)_we.exe   (x86_64-warpine-we, WE)
#   make install      C:\WARPINE\BIN\<TOOL>.EXE on drive C (DRIVE_C=...)
#   make install-we   the WE program in its place
#
# Without the toolchain (rustup's nightly-2026-11-15 with rust-src) or
# lx-link, the tool is skipped with a message.
include $(dir $(lastword $(MAKEFILE_LIST)))rust_build.mk

INSTALL_DIR    = $(DRIVE_C)/WARPINE/BIN

ifneq ($(SKIP),)
all we install install-we:
	@echo "$(TOOL): skipped, $(SKIP)"
else
all: $(BUILD)/$(TOOL).exe
we: $(BUILD)/$(TOOL)_we.exe

$(BUILD)/$(TOOL).exe: $(SOURCES)
	$(call cargo_build,i686-warpine-os2,$@)

$(BUILD)/$(TOOL)_we.exe: $(SOURCES)
	$(call cargo_build,x86_64-warpine-we,$@)

install: $(BUILD)/$(TOOL).exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/$(TOOL).exe "$(INSTALL_DIR)/$(UPPER).EXE"

install-we: $(BUILD)/$(TOOL)_we.exe
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/$(TOOL)_we.exe "$(INSTALL_DIR)/$(UPPER).EXE"
endif

clean:
	rm -rf *.exe rust-target-$(TOOL) target

.PHONY: all clean install we install-we
