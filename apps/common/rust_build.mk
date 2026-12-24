# SPDX-License-Identifier: GPL-3.0-or-later
# apps/common/rust_build.mk - how a guest program or DLL written in Rust is
# built, with the guest crates' pinned nightly and Warpine's custom targets:
# `$(call cargo_build,TARGET,FILE)`, or $(SKIP), the reason why not here.
# For rust_tool.mk and rust_engine.mk, whose Makefiles set TOOL; RUST_LINK_ARGS
# are lx-link's further arguments.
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

# The toolchain is there when its sysroot holds the standard library's
# sources (build-std).
SYSROOT := $(shell env -u RUSTUP_TOOLCHAIN rustup run $(TOOLCHAIN) rustc --print sysroot 2>/dev/null)
HAVE_RUST := $(and $(SYSROOT),$(wildcard $(SYSROOT)/lib/rustlib/src/rust/library/core))

SOURCES := Cargo.toml $(wildcard src/*.rs) $(wildcard $(WARPINE_SDK)/../crates/*/src/*.rs) $(wildcard $(WARPINE_SDK)/../apps/common/*.rs)

# cargo for target $(1), its program copied to $(2). The outer cargo's
# variables (a test's) are not the guest build's.
define cargo_build
	@mkdir -p $(LINKER_DIR)
	@ln -sf $(abspath $(LX_LINK)) $(LINKER_DIR)/lx-link
	env -u RUSTUP_TOOLCHAIN -u CARGO_TARGET_DIR -u RUSTFLAGS -u CARGO_BUILD_TARGET PATH="$(LINKER_DIR):$$PATH" \
	    $(if $(RUST_LINK_ARGS),RUSTFLAGS="$(RUST_LINK_ARGS:%=-C link-arg=%)") \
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
