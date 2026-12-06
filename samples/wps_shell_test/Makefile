# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wps_shell_test/Makefile - a program whose Workplace object calls
# the Workplace Shell process carries out (ADR-0162); it links no Workplace
# classes. Built by GCC or clang (`make CC=clang`); BUILD is where
# everything goes. Build the tools first: cargo build --bin lx_link --bin somidl.
include ../../sdk/os2.mk

BUILD  ?= build
# The proxies of Warpine's bus services (sdk/include/wrpsvc.idl, ADR-0166).
GEN     = $(BUILD)/gen
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I$(GEN)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL))),)
all:
	@echo "wps_shell_test: skipped, lx-link or somidl not built (cargo build --bin lx_link --bin somidl)"
else
all: $(BUILD)/wps_shell_test.exe
endif

$(GEN)/wrpsvc.h $(GEN)/wrpsvc_bus.h &: $(WARPINE_SDK)/include/wrpsvc.idl $(SOMIDL)
	mkdir -p $(GEN)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,bus -o $(GEN) $<

$(BUILD)/wps_shell_test.o: main.c $(GEN)/wrpsvc_bus.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/wps_shell_test.exe: $(BUILD)/wps_shell_test.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

clean:
	rm -rf build

.PHONY: all clean
