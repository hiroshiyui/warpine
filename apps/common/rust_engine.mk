# SPDX-License-Identifier: GPL-3.0-or-later
# apps/common/rust_engine.mk - an input method engine written in Rust
# (ADR-0215 addendum 2026-12-24): a WE DLL that exports WrpImeEngine
# (warpine_os2::ime_engine!). An engine's Makefile sets TOOL and includes
# this file:
#
#   make              $(BUILD)/$(TOOL).dll
#
# An engine is installed as a package, which its Makefile makes from the DLL.
# Without the toolchain or lx-link it is skipped with a message ($(SKIP)).
RUST_LINK_ARGS = --dll --export WrpImeEngine
include $(dir $(lastword $(MAKEFILE_LIST)))rust_build.mk

ifneq ($(SKIP),)
all:
	@echo "$(TOOL): skipped, $(SKIP)"
else
all: $(BUILD)/$(TOOL).dll

$(BUILD)/$(TOOL).dll: $(SOURCES)
	$(call cargo_build,x86_64-warpine-we,$@)
endif

clean:
	rm -rf *.dll *.wap wap-pkg rust-target-$(TOOL) target

.PHONY: all clean
