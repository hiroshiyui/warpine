# SPDX-License-Identifier: GPL-3.0-or-later
# samples/we_test_engine/Makefile - an input method engine for the tests
# (ADR-0215), a WE program. Try it with
#   warpine --try-engine we_test_engine.exe

include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "we_test_engine: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/we_test_engine.exe
endif

$(BUILD)/we_test_engine.o: we_test_engine.c $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -c $< -o $@

$(BUILD)/we_test_engine.exe: $(BUILD)/we_test_engine.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe

.PHONY: all clean
