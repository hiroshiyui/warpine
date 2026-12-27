# SPDX-License-Identifier: GPL-3.0-or-later
# apps/tableinput/Makefile - the table lookup engine (ADR-0228), in Rust: one
# DLL, tableinput.dll, and a package of it for each table:
#
#   make package           $(BUILD)/cangjie3.wap, cangjie5.wap, array30.wap, array40.wap
#   make install-package   C:\WARPINE\APPS\CANGJIE3.WAP ... on drive C (DRIVE_C=...)
# Then take it into use on System Setup's Input page (CONFIG /PAGE INPUT).
#
# A table of your own, a .cin file in UTF-8, makes a package as well:
#
#   make own-package TABLE=$PWD/my.cin ID=org.example.mine NAME="My table" MODE=My
#
# which writes $(BUILD)/own.wap. MODE is what the mode indicator shows, and
# LANGUAGES="ja" says which languages it types (Chinese if not given). A table
# in another encoding is converted first: iconv -f big5 -t utf-8. Warpine's tables and their licences: tables/README.md.
TOOL = tableinput
include ../common/rust_engine.mk
.DEFAULT_GOAL := all

# A comma inside a function's argument.
, := ,
TABLES = cangjie3 cangjie5 array30 array40
NAME_cangjie3 = Cangjie 3
NAME_cangjie5 = Cangjie 5
NAME_array30  = Array 30
NAME_array40  = Array 40
WHAT_cangjie3 = Chinese by the Cangjie codes of the third generation
WHAT_cangjie5 = Chinese by the Cangjie codes of the fifth generation
WHAT_array30  = Chinese by the Array codes on 30 keys
WHAT_array40  = Chinese by the older Array codes on 40 keys
MODE_cangjie3 = 倉3
MODE_cangjie5 = 倉5
MODE_array30  = 行30
MODE_array40  = 行40

PKG = $(BUILD)/wap-pkg
LANGUAGES ?= zh-Hant zh-Hans
# These tables have Traditional characters only.
$(BUILD)/cangjie3.wap $(BUILD)/cangjie5.wap $(BUILD)/array40.wap: LANGUAGES = zh-Hant
# What cannot stand in a package's manifest here.
BAD_SIGNS = $(foreach s,& | \ ' " `,$(findstring $(s),$(ID)$(NAME)$(MODE)$(LANGUAGES)))

# A package $(1).wap of table $(2), with ID, name, description and mode.
define pack
	rm -rf $(PKG)/$(1)
	mkdir -p $(PKG)/$(1)
	sed -e 's|@ID@|$(3)|; s|@NAME@|$(4)|; s|@WHAT@|$(5)|; s|@MODE@|$(6)|g; s|@LANGUAGES@|$(foreach l,$(LANGUAGES),"$(l)",)|' WAP.TOML.in > $(PKG)/$(1)/WAP.TOML
	cp $(BUILD)/tableinput.dll $(PKG)/$(1)/TABLEIN.DLL
	cp "$(2)" $(PKG)/$(1)/TABLE.CIN
	cp ../../LICENSE $(PKG)/$(1)/GPL3.TXT
	$(7)
	$(OS2_WAP) build $(PKG)/$(1) -o $(BUILD)/$(1).wap
	$(OS2_WAP) verify $(BUILD)/$(1).wap > /dev/null
endef

ifneq ($(SKIP),)
package install-package own-package:
	@echo "$(TOOL): skipped, $(SKIP)"
else
package: $(TABLES:%=$(BUILD)/%.wap)
$(TABLES:%=$(BUILD)/%.wap): $(BUILD)/%.wap: tables/%.cin $(BUILD)/tableinput.dll WAP.TOML.in Makefile tables/README.md $(OS2_WAP)
	$(call pack,$*,$<,org.warpine.$*,$(NAME_$*),$(WHAT_$*),$(MODE_$*),cp tables/README.md $(PKG)/$*/README.MD)

own-package: $(BUILD)/tableinput.dll WAP.TOML.in $(OS2_WAP)
	@test -n "$(TABLE)" -a -n "$(ID)" || { echo "own-package needs TABLE=file.cin and ID=org.example.mine"; exit 2; }
	$(if $(strip $(BAD_SIGNS)),@echo "own-package: ID$(,) NAME$(,) MODE and LANGUAGES are without quotes$(,) &$(,) | and backslashes"; exit 2)
	@iconv -f utf-8 -t utf-8 "$(TABLE)" > /dev/null || { echo "own-package: $(TABLE) is not in UTF-8"; exit 2; }
	@grep -q '^%chardef' "$(TABLE)" || { echo "own-package: $(TABLE) has no %chardef, so it is no .cin table"; exit 2; }
	$(call pack,own,$(TABLE),$(ID),$(or $(NAME),$(ID)),Text by a table of codes,$(or $(MODE),IM),printf '\n%%prompt %s\n' '$(or $(MODE),IM)' >> $(PKG)/own/TABLE.CIN)

install-package: package
	mkdir -p "$(DRIVE_C)/WARPINE/APPS"
	for t in $(TABLES); do cp $(BUILD)/$$t.wap "$(DRIVE_C)/WARPINE/APPS/$$(echo $$t | tr a-z A-Z).WAP" || exit 1; done
endif

.PHONY: package install-package own-package
