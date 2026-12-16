# SPDX-License-Identifier: GPL-3.0-or-later
# samples/cxx_callback_test/Makefile - C++ exceptions through Warpine's
# calls into the program (ADR-0207): `make` (g++) or `make CC=clang`
# (clang++); BUILD names where it goes.
include ../../sdk/os2.mk

BUILD ?= .
CXXFLAGS = $(OS2_CXXFLAGS) -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "cxx_callback_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/cxx_callback_test.exe
endif

$(BUILD)/%.o: %.cc $(wildcard $(WARPINE_SDK)/include/c++/* $(WARPINE_SDK)/include/*.h)
	$(OS2_CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD)/cxx_callback_test.exe: $(BUILD)/cxx_callback_test.o $(OS2_CRT0) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBCXX) $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
