# SPDX-License-Identifier: GPL-3.0-or-later
# samples/som_bus_test/Makefile - an IDL interface over the session's
# message bus (ADR-0166, step 3): somidl -s bus writes its proxies and
# skeleton; som_bus_cxx.exe the same in C++ (somidl -s xh,xih,xbus,
# $(OS2_CXX)). `make` (CC=gcc) or `make CC=clang`; BUILD is where everything
# goes. Build the tools first: cargo build --bin lx_link --bin somidl.
include ../../sdk/os2.mk

# Generated headers in a subdirectory, as som_idl_test's.
BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I$(BUILD)

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL))),)
all:
	@echo "som_bus_test: skipped, lx-link or somidl not built (cargo build --bin lx_link --bin somidl)"
else
all: $(BUILD)/som_bus_test.exe $(BUILD)/som_bus_cxx.exe
endif

$(BUILD)/calc.h $(BUILD)/calc.ih $(BUILD)/calc_bus.h &: calc.idl $(SOMIDL) $(wildcard $(WARPINE_SDK)/include/*.idl)
	mkdir -p $(BUILD)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih,bus -o $(BUILD) calc.idl

$(BUILD)/calc.o: calc.c $(BUILD)/calc.ih $(wildcard $(WARPINE_SDK)/include/*.h)
	$(CC) $(CFLAGS) -c $< -o $@
$(BUILD)/main.o: main.c $(BUILD)/calc_bus.h $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/os2/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/som_bus_test.exe: $(BUILD)/calc.o $(BUILD)/main.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/calc.o $(BUILD)/main.o $(OS2_LIBC) -o $@

# The C++ bindings in a directory of their own: calc.xh and calc.h differ.
CXX_GEN = $(BUILD)/cxx
$(CXX_GEN)/calc.xh $(CXX_GEN)/calc.xih $(CXX_GEN)/calc_bus.xh &: calc.idl $(SOMIDL) $(wildcard $(WARPINE_SDK)/include/*.idl)
	mkdir -p $(CXX_GEN)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s xh,xih,xbus -o $(CXX_GEN) calc.idl

$(BUILD)/calcxx.o: calcxx.cpp $(CXX_GEN)/calc.xih $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*.xh)
	$(OS2_CXX) $(OS2_CXXFLAGS) -Wall -Wextra -I$(CXX_GEN) -c $< -o $@
$(BUILD)/mainxx.o: mainxx.cpp $(CXX_GEN)/calc_bus.xh $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*.xh $(WARPINE_SDK)/include/os2/*.h)
	$(OS2_CXX) $(OS2_CXXFLAGS) -Wall -Wextra -I$(CXX_GEN) -c $< -o $@

$(BUILD)/som_bus_cxx.exe: $(BUILD)/calcxx.o $(BUILD)/mainxx.o $(OS2_CRT0) $(OS2_LIBC) $(OS2_LIBCXX)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/calcxx.o $(BUILD)/mainxx.o $(OS2_LIBCXX) $(OS2_LIBC) -o $@

clean:
	rm -rf $(BUILD)

.PHONY: all clean
