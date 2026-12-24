# SPDX-License-Identifier: GPL-3.0-or-later
# apps/bopomofo/Makefile - the Bopomofo engine (ADR-0229), in Rust on
# libchewing. ./vendor/setup_chewing.sh fetches that and builds the
# dictionary, once; without it the engine is skipped with a message.
#
#   make                   $(BUILD)/bopomofo.dll
#   make package           $(BUILD)/bopomofo.wap, with the dictionary
#   make install-package   C:\WARPINE\APPS\BOPOMOFO.WAP on drive C (DRIVE_C=...)
#   warpine --settings set input.engine org.warpine.bopomofo   # then use it
TOOL = bopomofo
# What vendor/setup_chewing.sh leaves, its last file first.
CHEWING := $(abspath $(dir $(lastword $(MAKEFILE_LIST)))../../vendor/chewing)
ifeq ($(wildcard $(CHEWING)/state),)
SKIP := libchewing not there (./vendor/setup_chewing.sh)
endif
include ../common/rust_engine.mk
.DEFAULT_GOAL := all

PKG  = $(BUILD)/wap-pkg
DATA = $(CHEWING)/data

ifneq ($(SKIP),)
package install-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
$(BUILD)/bopomofo.dll: $(CHEWING)/state

package: $(BUILD)/bopomofo.wap
$(BUILD)/bopomofo.wap: $(BUILD)/bopomofo.dll WAP.TOML LICENCES.md NOTICES.txt $(CHEWING)/state $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/bopomofo.dll $(PKG)/BOPOMOFO.DLL
	cp $(DATA)/words.bin $(PKG)/WORDS.BIN
	cp $(DATA)/dict.bin $(PKG)/DICT.BIN
	cp $(DATA)/lm.bin $(PKG)/LM.BIN
	cp $(DATA)/symbols.dat $(PKG)/SYMBOLS.DAT
	cp LICENCES.md $(PKG)/README.MD
	cp NOTICES.txt $(PKG)/NOTICES.TXT
	cp ../../LICENSE $(PKG)/GPL3.TXT
	cp $(DATA)/LGPL-2.1.txt $(PKG)/LGPL21.TXT
	cp $(DATA)/CC-BY-4.0.txt $(PKG)/CCBY40.TXT
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/bopomofo.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/bopomofo.wap "$(DRIVE_C)/WARPINE/APPS/BOPOMOFO.WAP"
endif

.PHONY: package install-package
