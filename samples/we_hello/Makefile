# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_hello/Makefile - a WE program (Warpine's 64-bit format,
# ADR-0179 / ADR-0180): GCC (or clang: make CC=clang) builds x86-64 objects
# with the SDK's headers, `lx-link --we` links them with the SDK's C
# runtime built as x86-64 code into the WE executable. Build
# lx-link first: cargo build --bin lx_link. Run it with two arguments:
#   warpine we_hello.exe one two

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_hello: skipped, $(LX_LINK) not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_hello.exe
endif

$(BUILD)/we_hello.o: we_hello.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

# The SDK's C runtime built as x86-64 code (ADR-0180).
$(BUILD)/we_hello.exe: $(BUILD)/we_hello.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
