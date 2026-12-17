# SPDX-License-Identifier: GPL-3.0-or-later
# samples/libcxx_test/Makefile - LLVM's libc++ on Warpine's SDK (ADR-0103
# addendum, round eight T5): `make CC=clang` or `make CC=gcc` (g++ 14,
# round nine T3), after ./vendor/setup_libcxx.sh and `make -C sdk stdcxx`
# with the same CC; BUILD names where it goes. `make we` builds it as a WE
# program, libcxx_test_we.exe (round nine follow-ups), after
# `make -C sdk we-stdcxx`.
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

ifeq ($(wildcard $(LX_LINK)),)
we:
	@echo "libcxx_test: skipped, lx-link not built (cargo build --bin lx_link)"
else ifeq ($(wildcard $(OS2_LIBCXX_SRC)/include/__config),)
we:
	@echo "libcxx_test: skipped, libc++ not fetched (./vendor/setup_libcxx.sh)"
else ifneq ($(OS2_LIBCXX_REFUSED),)
we:
	@echo "libcxx_test: skipped, $(OS2_LIBCXX_REFUSED)"
else
we: $(BUILD)/libcxx_test_we.exe
endif

$(BUILD)/libcxx_test_we.o: libcxx_test.cc $(wildcard $(WARPINE_SDK)/libcxx/config/*)
	$(OS2_WE_CXX) $(OS2_WE_STDCXXFLAGS) -Wall -Wextra $(GXX_QUIET) -c $< -o $@

$(BUILD)/libcxx_test_we.exe: $(BUILD)/libcxx_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBSTDCXX) $(OS2_WE_LIBCXX) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBSTDCXX) $(OS2_WE_LIBCXX) $(OS2_WE_LIBC) -o $@

$(BUILD)/libcxx_test.o: libcxx_test.cc $(wildcard $(WARPINE_SDK)/libcxx/config/*)
	$(OS2_CXX) $(OS2_STDCXXFLAGS) -Wall -Wextra $(GXX_QUIET) -c $< -o $@

# g++ takes libc++'s hash tables for reading an uninitialised value they
# never read (-Wmaybe-uninitialized, inlined from its headers).
GXX_QUIET = $(if $(findstring clang,$(notdir $(OS2_CXX))),,-Wno-maybe-uninitialized)

$(BUILD)/libcxx_test.exe: $(BUILD)/libcxx_test.o $(OS2_CRT0) $(OS2_LIBSTDCXX) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBSTDCXX) $(OS2_LIBCXX) $(OS2_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dbg

.PHONY: all we clean
