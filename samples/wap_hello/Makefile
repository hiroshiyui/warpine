# SPDX-License-Identifier: GPL-3.0-or-later
# samples/wap_hello/Makefile - a Warpine Application Package (ADR-0165):
# wap_hello.exe and WAPGREET.DLL, built by GCC or clang; `make package`
# puts them with pkg/WAP.TOML into wap_hello.wap (the DLL in LIB/) with
# $(OS2_WAP) and verifies it.
# `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin wap.
include ../../sdk/os2.mk

BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "wap_hello: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/wap_hello.exe $(BUILD)/wapgreet.dll
endif

$(BUILD)/%.o: %.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/wapgreet.dll: $(BUILD)/wapgreet.o $(OS2_DLL0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --export WapGreet,WapAdd $(OS2_DLL0) $(BUILD)/wapgreet.o $(OS2_LIBC) -o $@
# The DLL among the inputs: its exports become the program's imports.
$(BUILD)/wap_hello.exe: $(BUILD)/wap_hello.o $(BUILD)/wapgreet.dll $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/wap_hello.o $(BUILD)/wapgreet.dll $(OS2_LIBC) -o $@

# The package: the manifest, the program, LIB/WAPGREET.DLL, and the
# program again as BIN/OTHER.EXE, a second program it starts from there.
package: $(BUILD)/wap_hello.wap
$(BUILD)/wap_hello.wap: $(BUILD)/wap_hello.exe $(BUILD)/wapgreet.dll pkg/WAP.TOML $(OS2_WAP)
	rm -rf $(BUILD)/pkg
	mkdir -p $(BUILD)/pkg/LIB $(BUILD)/pkg/BIN
	cp pkg/WAP.TOML $(BUILD)/pkg/WAP.TOML
	cp $(BUILD)/wap_hello.exe $(BUILD)/pkg/WAP_HELLO.EXE
	cp $(BUILD)/wap_hello.exe $(BUILD)/pkg/BIN/OTHER.EXE
	cp $(BUILD)/wapgreet.dll $(BUILD)/pkg/LIB/WAPGREET.DLL
	$(OS2_WAP) build $(BUILD)/pkg -o $@
	$(OS2_WAP) verify $@

clean:
	rm -rf build

.PHONY: all package clean
