# SPDX-License-Identifier: GPL-3.0-or-later
# samples/cxx_tls_test/Makefile - C++ thread_local objects in a WE program
# and a WE DLL (ADR-0248): `make` (g++) or `make CC=clang` (clang++), after
# `cargo build --bin lx_link`; BUILD names where they go.
include ../../sdk/os2.mk

BUILD ?= .
WE_CXX = $(OS2_WE_CXX) $(OS2_WE_CXXFLAGS) -Wall -Wextra
RUNTIME = $(OS2_WE_LIBCXX) $(OS2_WE_LIBC)
HEADERS = counted.h $(wildcard $(WARPINE_SDK)/include/c++/* $(WARPINE_SDK)/include/*.h)

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "cxx_tls_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/cxx_tls_test.exe $(BUILD)/cxxtlsd.dll
endif

$(BUILD)/%.o: %.cc $(HEADERS)
	$(WE_CXX) -c $< -o $@

$(BUILD)/cxxtlsd.dll: $(BUILD)/cxxtlsd.o $(OS2_WE_DLL0) $(RUNTIME)
	$(LX_LINK) --we --dll --gc-sections --export use_object $(OS2_WE_DLL0) $< $(RUNTIME) -o $@

OBJS = $(BUILD)/cxx_tls_test.o $(BUILD)/other.o
$(BUILD)/cxx_tls_test.exe: $(OBJS) $(OS2_WE_CRT0) $(RUNTIME)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(OBJS) $(RUNTIME) -o $@

clean:
	rm -f $(BUILD)/*.o $(BUILD)/*.exe $(BUILD)/*.dll $(BUILD)/*.dbg

.PHONY: all clean
