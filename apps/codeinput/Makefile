# SPDX-License-Identifier: GPL-3.0-or-later
# apps/codeinput/Makefile - the code lookup engine (ADR-0215), in Rust. An
# engine is a WE program: `make` builds codeinput_we.exe as `make we` does,
# and it is installed as a package alone:
#
#   make package           $(BUILD)/codeinput.wap
#   make install-package   C:\WARPINE\APPS\CODEINP.WAP on drive C (DRIVE_C=...)
#   warpine --settings set input.engine org.warpine.codeinput   # then use it
#
# Try it from a script with `warpine --try-engine codeinput_we.exe`.
TOOL = codeinput
include ../common/rust_tool.mk
.DEFAULT_GOAL := we

PKG = $(BUILD)/wap-pkg

ifneq ($(SKIP),)
package install-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
package: $(BUILD)/codeinput.wap
$(BUILD)/codeinput.wap: $(BUILD)/codeinput_we.exe WAP.TOML $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/codeinput_we.exe $(PKG)/CODEINP.EXE
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/codeinput.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/codeinput.wap "$(DRIVE_C)/WARPINE/APPS/CODEINP.WAP"
endif

.PHONY: package install-package
