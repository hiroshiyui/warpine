# SPDX-License-Identifier: GPL-3.0-or-later
# samples/dll_circle_test/we.mk - the pairs and both programs as WE
# (ADR-0253): `make -f we.mk` (GCC, or CC=clang), after `cargo build --bin
# lx_link`; BUILD names where they go.
include ../../sdk/os2.mk
all:
include pairs.mk

BUILD ?= we
# The second of each pair as the first is linked with it, before it can be.
STAND = $(BUILD)/stand_ins
WE_CC = $(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror
WE_DLL = $(LX_LINK) --we --dll --gc-sections

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "dll_circle_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(addprefix $(BUILD)/,$(DLLS:%=%.dll) dll_circle_test.exe dll_circle_start.exe)
endif

$(STAND):
	mkdir -p $@
$(DLLS:%=$(BUILD)/%.o): $(BUILD)/%.o: pair.c pairs.mk | $(STAND)
	$(WE_CC) $(addprefix -D,$(DEFS_$*)) -DNAME='"$*"' -c $< -o $@
$(STAND)/%.dll: pair.c pairs.mk | $(STAND)
	$(WE_CC) $(addprefix -D,$(DEFS_$*)) -DSTAND_IN -c $< -o $(STAND)/$*.o
	$(LX_LINK) --we --dll --export $(firstword $(subst $(comma), ,$(EXPORTS_$*))) $(STAND)/$*.o -o $@

$(BUILD)/paira.dll: $(STAND)/pairb.dll
$(BUILD)/pairb.dll: $(BUILD)/paira.dll
$(BUILD)/bada.dll: $(STAND)/badb.dll
$(BUILD)/badb.dll: $(BUILD)/bada.dll
$(DLLS:%=$(BUILD)/%.dll): $(BUILD)/%.dll: $(BUILD)/%.o $(OS2_WE_DLL0) $(OS2_WE_LIBC)
	$(WE_DLL) --export $(EXPORTS_$*) $(OS2_WE_DLL0) $< $(filter %.dll,$^) $(OS2_WE_LIBC) -o $@

$(BUILD)/dll_circle_test.o: dll_circle_test.c | $(STAND)
	$(WE_CC) -c $< -o $@
$(BUILD)/dll_circle_start.o: dll_circle_test.c | $(STAND)
	$(WE_CC) -DSTARTED -c $< -o $@
$(BUILD)/dll_circle_test.exe: $(BUILD)/dll_circle_test.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@
$(BUILD)/dll_circle_start.exe: $(BUILD)/dll_circle_start.o $(BUILD)/paira.dll $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/paira.dll $(OS2_WE_LIBC) -o $@

.PHONY: all
