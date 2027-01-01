# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_tls_test/Makefile - thread-local variables of WE programs and
# DLLs (ADR-0248), from GCC or clang (make CC=clang): WE_TLSD.DLL, which the
# program loads while its threads run, WE_TLSB.DLL, whose variables are more
# than a thread has room for, and the program of two files. Build lx-link
# first: cargo build --bin lx_link. Run it beside its DLLs:
#   warpine we_tls_test.exe

include ../../sdk/os2.mk

BUILD ?= .
WE_CC = $(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror
HEADERS = we_tls.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_tls_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_tls_test.exe $(BUILD)/we_tlsd.dll $(BUILD)/we_tlsb.dll
endif

$(BUILD)/%.o: %.c $(HEADERS)
	$(WE_CC) -c $< -o $@

# The one file with the stack protector.
$(BUILD)/we_smash.o: we_smash.c $(HEADERS)
	$(WE_CC) -fstack-protector-all -c $< -o $@

$(BUILD)/we_tlsd.dll: $(BUILD)/we_tlsd.o $(OS2_WE_DLL0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --dll --gc-sections --export WeTlsCount,WeTlsText,WeTlsInit $(OS2_WE_DLL0) $< $(OS2_WE_LIBC) -o $@

$(BUILD)/we_tlsb.dll: $(BUILD)/we_tlsb.o $(OS2_WE_DLL0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --dll --gc-sections --export WeTlsBig $(OS2_WE_DLL0) $< $(OS2_WE_LIBC) -o $@

OBJS = $(BUILD)/we_tls_test.o $(BUILD)/we_other.o $(BUILD)/we_smash.o
$(BUILD)/we_tls_test.exe: $(OBJS) $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(OBJS) $(OS2_WE_LIBC) -o $@

clean:
	rm -f $(BUILD)/*.o $(BUILD)/*.exe $(BUILD)/*.dll $(BUILD)/*.dbg

.PHONY: all clean
