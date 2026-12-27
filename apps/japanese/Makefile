# SPDX-License-Identifier: GPL-3.0-or-later
# apps/japanese/Makefile - the Japanese engine (ADR-0241), in Rust, with
# Mozc's dictionary. ./vendor/setup_mozc.sh fetches and packs that, once;
# without it the engine is skipped with a message.
#
#   make                   $(BUILD)/japanese.dll
#   make package           $(BUILD)/japanese.wap, with the dictionary
#   make install-package   C:\WARPINE\APPS\JAPANESE.WAP on drive C (DRIVE_C=...)
# Then take it into use on System Setup's Input page (CONFIG /PAGE INPUT).
TOOL = japanese
# What vendor/setup_mozc.sh leaves, its last file first.
MOZC := $(abspath $(dir $(lastword $(MAKEFILE_LIST)))../../vendor/mozc)
ifeq ($(wildcard $(MOZC)/state),)
SKIP := the dictionary of Mozc not there (./vendor/setup_mozc.sh)
endif
include ../common/rust_engine.mk
.DEFAULT_GOAL := all

PKG = $(BUILD)/wap-pkg

ifneq ($(SKIP),)
package install-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
package: $(BUILD)/japanese.wap
$(BUILD)/japanese.wap: $(BUILD)/japanese.dll WAP.TOML LICENCES.md $(MOZC)/state $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/japanese.dll $(PKG)/JAPANESE.DLL
	cp $(MOZC)/dict.dat $(PKG)/DICT.DAT
	cp LICENCES.md $(PKG)/README.MD
	cp $(MOZC)/LICENSE $(PKG)/MOZC.TXT
	cp $(MOZC)/src/data/dictionary_oss/README.txt $(PKG)/DICT.TXT
	cp ../../LICENSE $(PKG)/GPL3.TXT
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/japanese.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/japanese.wap "$(DRIVE_C)/WARPINE/APPS/JAPANESE.WAP"
endif

.PHONY: package install-package
