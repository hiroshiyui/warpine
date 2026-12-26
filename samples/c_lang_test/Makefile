# SPDX-License-Identifier: GPL-3.0-or-later
# samples/c_lang_test/Makefile - a program in English with translations into
# Taiwanese Mandarin and Japanese beside it (ADR-0236), built with Warpine's
# SDK by GCC or clang (make CC=clang): `make` the 32-bit program, `make we`
# the WE one, which is in UTF-8, `make package` that in a package. Build the
# tools first: cargo build --bin lx_link --bin os2rc --bin os2msg --bin wap.
# BUILD is where everything goes: the program in $(BUILD), or $(BUILD)/we,
# and its translations in the folder LANG beside it.

include ../../sdk/os2.mk

BUILD ?= build
CFLAGS = -std=gnu11 -Wall -Wextra
HEADERS = c_lang_test.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
WAP ?= $(WARPINE_SDK)/../target/debug/wap

# The translations of the program in folder $(1): its resources, under the
# program's name, and its message file.
TRANSLATIONS = $(foreach l,zh_TW ja,$(1)/LANG/$(l)/C_LANG_TEST.RES $(1)/LANG/$(l)/APP.MSG)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_RC)),$(wildcard $(OS2_MSG))),)
all we package:
	@echo "c_lang_test: skipped, lx-link, os2rc or os2msg not built"
else
all: $(BUILD)/c_lang_test.exe $(call TRANSLATIONS,$(BUILD))
we: $(BUILD)/we/c_lang_test.exe $(call TRANSLATIONS,$(BUILD)/we)
package: $(BUILD)/c_lang_test.wap
endif

$(BUILD)/c_lang_test.o: c_lang_test.c $(HEADERS)
	@mkdir -p $(@D)
	$(CC) $(OS2_CFLAGS) $(CFLAGS) -c $< -o $@

$(BUILD)/we/c_lang_test.o: c_lang_test.c $(HEADERS)
	@mkdir -p $(@D)
	$(CC) $(OS2_WE_CFLAGS) $(CFLAGS) -c $< -o $@

# The program's own texts, in English: linked, and the messages bound.
$(BUILD)/c_lang_test.res: c_lang_test.rc c_lang_test.h
	@mkdir -p $(@D)
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/app.msg: app.txt
	@mkdir -p $(@D)
	$(OS2_MSG) $< -o $@

$(BUILD)/c_lang_test.exe: $(BUILD)/c_lang_test.o $(BUILD)/c_lang_test.res $(BUILD)/app.msg $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(BUILD)/c_lang_test.res $(BUILD)/app.msg $(OS2_LIBC) -o $@

$(BUILD)/we/c_lang_test.exe: $(BUILD)/we/c_lang_test.o $(BUILD)/c_lang_test.res $(BUILD)/app.msg $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --utf8 --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/c_lang_test.res $(BUILD)/app.msg $(OS2_WE_LIBC) -o $@

# The translations, in files of their own.
define translation
$(1)/LANG/$(2)/C_LANG_TEST.RES: texts/$(2)/c_lang_test.rc c_lang_test.h
	@mkdir -p $$(@D)
	$$(OS2_RC) $$(OS2_RCFLAGS) -I . $$< -o $$@
$(1)/LANG/$(2)/APP.MSG: texts/$(2)/app.txt
	@mkdir -p $$(@D)
	$$(OS2_MSG) --codepage 1208 $$< -o $$@
endef
$(foreach f,$(BUILD) $(BUILD)/we,$(foreach l,zh_TW ja,$(eval $(call translation,$(f),$(l)))))

$(BUILD)/c_lang_test.wap: we WAP.TOML
	rm -rf $(BUILD)/pkg
	mkdir -p $(BUILD)/pkg
	cp WAP.TOML $(BUILD)/we/c_lang_test.exe $(BUILD)/pkg
	cp -r $(BUILD)/we/LANG $(BUILD)/pkg
	$(WAP) build $(BUILD)/pkg -o $@

clean:
	rm -rf build

.PHONY: all we package clean
