# SPDX-License-Identifier: GPL-3.0-or-later
# samples/som_ir_test/Makefile - the SOM Interface Repository (ADR-0145):
# zoo.idl compiled into zoo.ir (somidl -s ir), read through the SDK's
# Repository classes (libsomir) beside the SDK's som.ir, and som_ir_dyn,
# the same classes from SOMIR.DLL without libsomir; built by GCC or
# clang. `make` (CC=gcc) or `make CC=clang`; BUILD is where everything goes.
# Build the tools first: cargo build --bin lx_link --bin somidl.
include ../../sdk/os2.mk

BUILD  ?= build
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL))),)
all:
	@echo "som_ir_test: skipped, lx-link or somidl not built (cargo build --bin lx_link --bin somidl)"
else
all: $(BUILD)/som_ir_test.exe $(BUILD)/som_ir_dyn.exe $(BUILD)/zoo.ir $(BUILD)/som.ir $(BUILD)/dll/somir.dll
endif

# The repository of zoo.idl (its included somobj.idl too).
$(BUILD)/zoo.ir: zoo.idl $(SOMIDL)
	mkdir -p $(BUILD)
	rm -f $@
	SOMIR=$@ $(SOMIDL) -I $(WARPINE_SDK)/include -s ir zoo.idl > /dev/null

$(BUILD)/som.ir: $(OS2_SOM_IR)
	mkdir -p $(BUILD)
	cp $< $@

# Apart from the programs: som_ir_test must not find it next to itself.
$(BUILD)/dll/somir.dll: $(OS2_SOMIR_DLL)
	mkdir -p $(BUILD)/dll
	cp $< $@

# som_ir_dyn links no libsomir: SOMIR.DLL gives the classes.
$(BUILD)/dynamic.o: dynamic.c $(OS2_LIBC)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/som_ir_dyn.exe: $(BUILD)/dynamic.o $(OS2_CRT0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/dynamic.o $(OS2_LIBC) -o $@

# libsomir first: it generates <repostry.h>, which main.c includes.
$(BUILD)/main.o: main.c $(OS2_LIBSOMIR)
	mkdir -p $(BUILD)
	$(CC) $(CFLAGS) -c $< -o $@

$(BUILD)/som_ir_test.exe: $(BUILD)/main.o $(OS2_CRT0) $(OS2_LIBSOMIR) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/main.o $(OS2_LIBSOMIR) $(OS2_LIBC) -o $@

# The same program as a WE program with the x86-64 Interface Repository
# classes (ADR-0189), and som_ir_dyn as one over the WE SOMIR.DLL (round
# seven W5), in $(BUILD)/we/dll.
we: $(BUILD)/som_ir_test_we.exe $(BUILD)/som_ir_dyn_we.exe $(BUILD)/zoo.ir $(BUILD)/som.ir $(BUILD)/we/dll/somir.dll

$(BUILD)/we/dll/somir.dll: $(OS2_WE_SOMIR_DLL)
	mkdir -p $(BUILD)/we/dll
	cp $< $@

$(BUILD)/we_dynamic.o: dynamic.c $(OS2_WE_LIBC)
	mkdir -p $(BUILD)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/som_ir_dyn_we.exe: $(BUILD)/we_dynamic.o $(OS2_WE_CRT0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(BUILD)/we_dynamic.o $(OS2_WE_LIBC) -o $@

$(BUILD)/we_main.o: main.c $(OS2_LIBSOMIR) $(OS2_WE_LIBSOMIR)
	mkdir -p $(BUILD)
	$(CC) $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -c $< -o $@

$(BUILD)/som_ir_test_we.exe: $(BUILD)/we_main.o $(OS2_WE_CRT0) $(OS2_WE_LIBSOMIR) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(BUILD)/we_main.o $(OS2_WE_LIBSOMIR) $(OS2_WE_LIBC) -o $@

clean:
	rm -rf build

.PHONY: all we clean
