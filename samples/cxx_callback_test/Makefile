# SPDX-License-Identifier: GPL-3.0-or-later
# samples/cxx_callback_test/Makefile - C++ exceptions through Warpine's
# calls into the program (ADR-0207): `make` (g++) or `make CC=clang`
# (clang++); BUILD names where it goes. `make we` builds it as a WE program,
# cxx_callback_test_we.exe (round nine follow-ups).
include ../../sdk/os2.mk

BUILD ?= .
CXXFLAGS = $(OS2_CXXFLAGS) -Wall -Wextra

ifeq ($(wildcard $(LX_LINK)),)
all:
	@echo "cxx_callback_test: skipped, lx-link not built (cargo build --bin lx_link)"
we:
	@echo "cxx_callback_test: skipped, lx-link not built (cargo build --bin lx_link)"
else
all: $(BUILD)/cxx_callback_test.exe $(BUILD)/cbinit.dll $(BUILD)/cbterm.dll
we: $(BUILD)/cxx_callback_test_we.exe $(BUILD)/cbinitwe.dll $(BUILD)/cbtermwe.dll
endif

$(BUILD)/%.o: %.cc $(wildcard $(WARPINE_SDK)/include/c++/* $(WARPINE_SDK)/include/*.h)
	$(OS2_CXX) $(CXXFLAGS) -c $< -o $@

$(BUILD)/cxx_callback_test.exe: $(BUILD)/cxx_callback_test.o $(OS2_CRT0) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $< $(OS2_LIBCXX) $(OS2_LIBC) -o $@

$(BUILD)/cxx_callback_test_we.o: cxx_callback_test.cc $(wildcard $(WARPINE_SDK)/include/c++/* $(WARPINE_SDK)/include/*.h)
	$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS) -Wall -Wextra -c $< -o $@

$(BUILD)/cxx_callback_test_we.exe: $(BUILD)/cxx_callback_test_we.o $(OS2_WE_CRT0) $(OS2_WE_LIBCXX) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $< $(OS2_WE_LIBCXX) $(OS2_WE_LIBC) -o $@

# A DLL whose initialization throws (ADR-0207 addendum 2026-12-18), with
# its own copy of the C++ and C runtimes.
$(BUILD)/cbinit.dll: $(BUILD)/cbinit.o $(OS2_DLL0) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --initinstance --terminstance $(OS2_DLL0) $< $(OS2_LIBCXX) $(OS2_LIBC) -o $@

$(BUILD)/cbinit_we.o: cbinit.cc
	$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS) -Wall -Wextra -c $< -o $@

$(BUILD)/cbinitwe.dll: $(BUILD)/cbinit_we.o $(OS2_WE_DLL0) $(OS2_WE_LIBCXX) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --dll --initinstance --terminstance $(OS2_WE_DLL0) $< $(OS2_WE_LIBCXX) $(OS2_WE_LIBC) -o $@

# A DLL whose termination throws (ADR-0207, second addendum of 2026-12-18).
$(BUILD)/cbterm.dll: $(BUILD)/cbterm.o $(OS2_DLL0) $(OS2_LIBCXX) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --initinstance --terminstance $(OS2_DLL0) $< $(OS2_LIBCXX) $(OS2_LIBC) -o $@

$(BUILD)/cbterm_we.o: cbterm.cc
	$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS) -Wall -Wextra -c $< -o $@

$(BUILD)/cbtermwe.dll: $(BUILD)/cbterm_we.o $(OS2_WE_DLL0) $(OS2_WE_LIBCXX) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --dll --initinstance --terminstance $(OS2_WE_DLL0) $< $(OS2_WE_LIBCXX) $(OS2_WE_LIBC) -o $@

clean:
	rm -f *.o *.exe *.dll *.dbg

.PHONY: all we clean
