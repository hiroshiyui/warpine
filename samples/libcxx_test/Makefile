# SPDX-License-Identifier: GPL-3.0-or-later
# samples/libcxx_test/Makefile - LLVM's libc++ on Warpine's SDK (ADR-0103
# addendum, round eight T5): `make CC=clang` or `make CC=gcc` (g++ 14,
# round nine T3), after ./vendor/setup_libcxx.sh and `make -C sdk stdcxx`
# with the same CC; BUILD names where it goes.
include ../../sdk/os2.mk

BUILD ?= .

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "libcxx_test: skipped, lx-link not built (cargo build --bin lx_link)"
else ifeq ($(wildcard $(OS2_LIBCXX_SRC)/include/__config),)
all:
	@echo "libcxx_test: skipped, libc++ not fetched (./vendor/setup_libcxx.sh)"
else ifneq ($(OS2_LIBCXX_REFUSED),)
all:
	@echo "libcxx_test: skipped, $(OS2_LIBCXX_REFUSED)"
else
all: $(BUILD)/libcxx_test.exe
endif

$(BUILD)/libcxx_test.o: libcxx_test.cc $(wildcard $(WARPINE_SDK)/libcxx/config/*)
	$(OS2_CXX) $(OS2_STDCXXFLAGS) -Wall -Wextra $(GXX_QUIET) -c $< -o $@

# g++ takes libc++'s hash tables for reading an uninitialised value they
# never read (-Wmaybe-uninitialized, inlined from its headers).
GXX_QUIET = $(if $(findstring clang,$(notdir $(OS2_CXX))),,-Wno-maybe-uninitialized)

$(BUILD)/libcxx_test.exe: $(BUILD)/libcxx_test.o $(OS2_CRT0) $(OS2_LIBSTDCXX) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBSTDCXX) $(OS2_LIBCXX) $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all clean
