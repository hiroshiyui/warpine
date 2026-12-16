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
include $(dir $(lastword $(MAKEFILE_LIST)))../../sdk/os2.mk

BUILD          ?= .
TOOLCHAIN      := nightly-2026-11-15
TARGETS_DIR    := $(abspath $(WARPINE_SDK)/../targets)
RUST_TARGET    ?= $(abspath $(BUILD))/rust-target-$(TOOL)
# lx-link under the name the targets give the linker, first on cargo's PATH.
LINKER_DIR     := $(RUST_TARGET)/linker
UPPER          := $(shell echo $(TOOL) | tr a-z A-Z)

XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/BIN

# The toolchain is there when its sysroot holds the standard library's
# sources (build-std).
SYSROOT := $(shell env -u RUSTUP_TOOLCHAIN rustup run $(TOOLCHAIN) rustc --print sysroot 2>/dev/null)
HAVE_RUST := $(and $(SYSROOT),$(wildcard $(SYSROOT)/lib/rustlib/src/rust/library/core))

SOURCES := Cargo.toml $(wildcard src/*.rs) $(wildcard $(WARPINE_SDK)/../crates/*/src/*.rs)

# cargo for target $(1), its program copied to $(2). The outer cargo's
# variables (a test's) are not the guest build's.
define cargo_build
	@mkdir -p $(LINKER_DIR)
	@ln -sf $(abspath $(LX_LINK)) $(LINKER_DIR)/lx-link
	env -u RUSTUP_TOOLCHAIN -u CARGO_TARGET_DIR -u RUSTFLAGS -u CARGO_BUILD_TARGET PATH="$(LINKER_DIR):$$PATH" \
	    cargo +$(TOOLCHAIN) build -q --release --target-dir $(RUST_TARGET) \
	    -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Z json-target-spec \
	    --target $(TARGETS_DIR)/$(1).json
	cp $(RUST_TARGET)/$(1)/release/$(TOOL).exe $(2)
endef

ifeq ($(wildcard $(LX_LINK)),)
SKIP := lx-link not built (cargo build --bin lx_link)
else ifeq ($(HAVE_RUST),)
SKIP := Rust $(TOOLCHAIN) with rust-src not installed (rustup toolchain install $(TOOLCHAIN) -c rust-src)
endif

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
