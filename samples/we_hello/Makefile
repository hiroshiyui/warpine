# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_hello/Makefile - a WE program (Warpine's 64-bit format,
# ADR-0179 / ADR-0180): GCC (or clang: make CC=clang) builds x86-64 objects
# with the SDK's headers, `lx-link --we` links them with the SDK's C
# runtime built as x86-64 code into the WE executable. Build
# lx-link first: cargo build --bin lx_link. Run it with two arguments:
#   warpine we_hello.exe one two

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(OS2_MSG))),)
all:
	@echo "we_hello: skipped, lx-link or os2msg not built (cargo build --bin lx_link --bin os2msg)"
else
all: $(BUILD)/we_hello.exe $(BUILD)/we_deep.exe $(BUILD)/we_exec_lx.exe
endif

$(BUILD)/we_hello.o: we_hello.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

# Its message file, bound into the program (ADR-0105).
$(BUILD)/we_hello.msg: we_hello.txt
	$(OS2_MSG) $< -o $@

# The SDK's C runtime built as x86-64 code (ADR-0180).
$(BUILD)/we_hello.exe: $(BUILD)/we_hello.o $(BUILD)/we_hello.msg $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(BUILD)/we_hello.msg $(OS2_WE_LIBC) -o $@

# The same program with a 1 MB stack, its top 64 KB committed at the start
# (ADR-0180 addendum part 14): `we_deep.exe deep`.
$(BUILD)/we_deep.exe: $(BUILD)/we_hello.o $(BUILD)/we_hello.msg $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --stack 1M --stack-commit 64K $(OS2_WE_CRT0) $< $(BUILD)/we_hello.msg $(OS2_WE_LIBC) -o $@

# A 32-bit LX program that starts we_hello and is started back by it
# (ADR-0180 addendum: LX and WE side by side).
$(BUILD)/we_exec_lx.o: we_exec_lx.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_exec_lx.exe: $(BUILD)/we_exec_lx.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg *.msg

.PHONY: all clean
