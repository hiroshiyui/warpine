# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_struct_test/Makefile - structures a WE program passes laid out for 64-bit code
# (ADR-0180 addendum): GCC (or clang: make CC=clang) with the SDK's
# headers and its C runtime built as x86-64 code, linked by `lx-link --we`.
# Build lx-link first: cargo build --bin lx_link.

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_struct_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_struct_test.exe
endif

$(BUILD)/we_struct_test.o: we_struct_test.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_struct_test.exe: $(BUILD)/we_struct_test.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
