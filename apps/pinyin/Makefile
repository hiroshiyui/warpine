# SPDX-License-Identifier: GPL-3.0-or-later
# apps/pinyin/Makefile - the Pinyin engine (ADR-0230), in Rust, with the word
# list of Android's PinyinIME.
#
#   make                   $(BUILD)/pinyin.dll
#   make package           $(BUILD)/pinyin.wap, with the word list
#   make install-package   C:\WARPINE\APPS\PINYIN.WAP on drive C (DRIVE_C=...)
# Then take it into use on System Setup's Input page (CONFIG /PAGE INPUT).
TOOL = pinyin
include ../common/rust_engine.mk
.DEFAULT_GOAL := all

PKG = $(BUILD)/wap-pkg

ifneq ($(SKIP),)
package install-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
package: $(BUILD)/pinyin.wap
$(BUILD)/pinyin.wap: $(BUILD)/pinyin.dll WAP.TOML LICENCES.md words/words.txt words/NOTICE $(OS2_WAP)
	rm -rf $(PKG)
	mkdir -p $(PKG)
	cp WAP.TOML $(PKG)/WAP.TOML
	cp $(BUILD)/pinyin.dll $(PKG)/PINYIN.DLL
	cp words/words.txt $(PKG)/WORDS.TXT
	cp LICENCES.md $(PKG)/README.MD
	cp words/NOTICE $(PKG)/APACHE2.TXT
	cp ../../LICENSE $(PKG)/GPL3.TXT
	$(OS2_WAP) build $(PKG) -o $@
	$(OS2_WAP) verify $@ > /dev/null

install-package: $(BUILD)/pinyin.wap
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	cp $(BUILD)/pinyin.wap "$(DRIVE_C)/WARPINE/APPS/PINYIN.WAP"
endif

.PHONY: package install-package
