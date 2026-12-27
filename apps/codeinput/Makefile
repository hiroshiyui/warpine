# SPDX-License-Identifier: GPL-3.0-or-later
# apps/codeinput/Makefile - the code lookup engine (ADR-0215), in Rust. `make`
# builds the engine, codeinput.dll, which is installed as a package:
#
#   make package           $(BUILD)/codeinput.wap
#   make install-package   C:\WARPINE\APPS\CODEINP.WAP on drive C (DRIVE_C=...)
# Then take it into use on System Setup's Input page (CONFIG /PAGE INPUT).
#
# Try it from a script with `warpine --try-engine codeinput.dll`.
TOOL = codeinput
include ../common/rust_engine.mk
.DEFAULT_GOAL := all

PKG = $(BUILD)/wap-pkg

ifneq ($(SKIP),)
package install-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
package: $(BUILD)/codeinput.wap
$(BUILD)/codeinput.wap: $(BUILD)/codeinput.dll WAP.TOML $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/codeinput.dll $(PKG)/CODEINP.DLL
	cp ../../LICENSE $(PKG)/GPL3.TXT
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/codeinput.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/codeinput.wap "$(DRIVE_C)/WARPINE/APPS/CODEINP.WAP"
endif

.PHONY: package install-package
