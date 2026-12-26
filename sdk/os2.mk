# SPDX-License-Identifier: GPL-3.0-or-later
# sdk/os2.mk - build OS/2 programs with GCC or clang and Warpine's SDK
# (ADR-0096). A program's Makefile includes this file, then links with
#   $(LX_LINK) --gc-sections $(OS2_CRT0) <objects> $(OS2_LIBC) -o prog.exe
# after building the runtime with `make -C $(WARPINE_SDK)` (the
# $(OS2_LIBC) rule below does it).
#
# CC picks the compiler (gcc by default; anything with "clang" in its name
# counts as clang). OS2_BUILD is where the runtime's objects go, one
# directory per compiler.

# Included before the program's own rules: keep `all` the default goal.
.DEFAULT_GOAL := all

WARPINE_SDK := $(patsubst %/,%,$(dir $(abspath $(lastword $(MAKEFILE_LIST)))))

ifeq ($(origin CC),default)
CC = gcc
endif

OS2_BUILD ?= $(WARPINE_SDK)/build/$(notdir $(CC))
# Where cargo put Warpine's tools (CARGO_TARGET_DIR, as cargo reads it).
CARGO_TARGET_DIR ?= $(WARPINE_SDK)/../target
LX_LINK   ?= $(CARGO_TARGET_DIR)/debug/lx_link
# The SOM IDL compiler (ADR-0122): `$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih -o dir x.idl`.
SOMIDL    ?= $(CARGO_TARGET_DIR)/debug/somidl
# The resource compiler (ADR-0099): `$(OS2_RC) $(OS2_RCFLAGS) x.rc -o x.res`,
# then pass x.res to $(LX_LINK) with the objects.
OS2_RC    ?= $(CARGO_TARGET_DIR)/debug/os2rc
OS2_RCFLAGS = -I $(WARPINE_SDK)/include
# A program's translations (ADR-0236, 0237), from its own script and a PO
# file for each language, PO_DIR/<locale>/MODULE.po. In the Makefile, after
# BUILD:
#   $(eval $(call OS2_TRANSLATE,x.rc,NAME,PO_DIR,MODULE))
# adds rules for $(BUILD)/LANG/<locale>/NAME.RES, all of them behind the
# target `translations` and in $(OS2_TRANSLATIONS). NAME is the program's
# file name without .EXE (a DLL's with .DLL); LANG goes beside it.
define OS2_TRANSLATE
OS2_TRANSLATIONS += $(patsubst $(3)/%/$(4).po,$(BUILD)/LANG/%/$(2).RES,$(wildcard $(3)/*/$(4).po))
$(BUILD)/LANG/%/$(2).RES: $(1) $(3)/%/$(4).po $(wildcard *.def) $(OS2_RC)
	@mkdir -p $$(@D)
	$(OS2_RC) $(OS2_RCFLAGS) --po $(3)/$$*/$(4).po $$< -o $$@
translations: $$(OS2_TRANSLATIONS)
.PHONY: translations
endef
# The message compiler (ADR-0105): `$(OS2_MSG) x.txt -o x.msg`; pass x.msg
# to $(LX_LINK) to bind it into the program, or ship it beside the program.
OS2_MSG   ?= $(CARGO_TARGET_DIR)/debug/os2msg
# The packaging utility (ADR-0165): `$(OS2_WAP) build DIR -o NAME.WAP` packs
# DIR (its WAP.TOML, the program and its DLLs) into a Warpine Application
# Package; `$(OS2_WAP) verify NAME.WAP` checks one.
OS2_WAP   ?= $(CARGO_TARGET_DIR)/debug/wap
OS2_CRT0   = $(OS2_BUILD)/crt0.o
OS2_DLL0   = $(OS2_BUILD)/dll0.o
OS2_LIBCXX = $(OS2_BUILD)/libos2cxx.a
OS2_LIBC   = $(OS2_BUILD)/libos2c.a
# The Workplace Shell classes (ADR-0129): WPObject and M_WPObject, built
# with somidl; link $(OS2_LIBWPS) before $(OS2_LIBC). Their bindings
# (<wpobject.h>, from include/wpobject.idl) are generated into
# $(OS2_BUILD)/include, so build $(OS2_LIBWPS) before compiling a program
# that includes them.
OS2_LIBWPS = $(OS2_BUILD)/libwps.a
# libwps with its invariants checked after every change of a list
# (-DWRP_WPS_CHECKED, ADR-0191 addendum): for tests; link it in place of
# $(OS2_LIBWPS).
OS2_LIBWPS_CHECKED = $(OS2_BUILD)/libwps-checked.a
# The same classes as a DLL, WPSCLS.DLL (ADR-0162): link it in place of
# $(OS2_LIBWPS) in a program that loads Workplace class DLLs, and link
# those DLLs with it too, so the process has one WPObject; ship it beside
# the program or on the LIBPATH.
OS2_WPS_DLL = $(OS2_BUILD)/wpscls.dll
# The Interface Repository classes (ADR-0145): Repository, InterfaceDef …,
# built with somidl; link $(OS2_LIBSOMIR) before $(OS2_LIBC). Their
# bindings (<repostry.h>, <containd.h> …) are generated into
# $(OS2_BUILD)/include. $(OS2_SOM_IR) describes the SDK's own classes.
OS2_LIBSOMIR = $(OS2_BUILD)/libsomir.a
OS2_SOM_IR   = $(OS2_BUILD)/som.ir
# The same classes as a DLL, SOMIR.DLL (ADR-0145 addendum): what
# somInterfaceRepository and somFindClass load for a program that does not
# link $(OS2_LIBSOMIR); put it on the LIBPATH.
OS2_SOMIR_DLL = $(OS2_BUILD)/somir.dll

# Freestanding i386 ELF that lx-link can link: no position-independent
# code, no stack protector, a section per function so --gc-sections can
# drop what is unused, and Warpine's headers in place of the host's.
# Unwind tables for every function, as the compilers give Linux code by
# default (ADR-0110): a C++ exception thrown for a trap in C code, or
# passing through C frames, unwinds through them instead of ending in
# std::terminate; a program without C++ only carries the tables. OS/2 only keeps the stack 4-byte aligned, so the compilers
# realign where they need more.
OS2_BASEFLAGS = -m32 -O2 -ffreestanding -fno-pic -fno-stack-protector \
                -fasynchronous-unwind-tables -ffunction-sections -fdata-sections \
                -D_System= -D__syscall= -D_Optlink=
# (Other OS/2 compilers' convention keywords: all three are the cdecl both
# compilers use by default, also in sources that include no header.)
ifneq ($(findstring clang,$(notdir $(CC))),)
OS2_BASEFLAGS += --target=i386-unknown-none -mstack-alignment=4
else
OS2_BASEFLAGS += -mincoming-stack-boundary=2
endif
OS2_COMPILER_INCLUDE := $(shell $(CC) -m32 -print-file-name=include)
OS2_CFLAGS = $(OS2_BASEFLAGS) -nostdinc -isystem $(WARPINE_SDK)/include -isystem $(OS2_BUILD)/include \
             -isystem $(OS2_COMPILER_INCLUDE)

# C++ (ADR-0103): g++ beside gcc, clang++ beside clang (a path keeps its
# directory), Warpine's C++ headers before the C ones, exceptions and
# run-time type information on; the unwind tables of OS2_BASEFLAGS let an
# exception thrown in an OS/2 exception handler unwind from the
# instruction that trapped, also through frames the compiler thought could
# not throw (clang leaves those without tables otherwise; ADR-0110).
# Hosted, not freestanding: a freestanding clang++ mangles main.
# Link $(OS2_LIBCXX) before $(OS2_LIBC).
OS2_CXX ?= $(patsubst %gcc,%g++,$(patsubst %clang,%clang++,$(CC)))
OS2_CXXFLAGS = $(filter-out -ffreestanding,$(OS2_BASEFLAGS)) \
               -nostdinc -nostdinc++ -isystem $(WARPINE_SDK)/include/c++ \
               -isystem $(WARPINE_SDK)/include -isystem $(OS2_COMPILER_INCLUDE) \
               -std=gnu++17 -fexceptions -frtti

# LLVM's libc++ as the standard library (ADR-0103 addendum, round eight
# T5): its headers from the pinned release (./vendor/setup_libcxx.sh),
# configured for this runtime by $(WARPINE_SDK)/libcxx/config, in place of
# include/c++. `$(OS2_CXX) $(OS2_STDCXXFLAGS)`, linked with
# $(OS2_LIBSTDCXX) (the few compiled parts its headers need, built by
# `make -C $(WARPINE_SDK) stdcxx`) before $(OS2_LIBCXX) and $(OS2_LIBC).
# By clang or by g++ up to 15 (round nine T3): g++ 16 refuses libc++ 19's
# headers (a built-in trait in a function signature), which
# OS2_LIBCXX_REFUSED says. The host compiler's OS macros are taken away:
# an OS/2 program is not a Linux one, and libc++ would look for glibc.
OS2_LIBCXX_SRC ?= $(abspath $(WARPINE_SDK)/../vendor/libcxx/libcxx-19.1.7.src)
OS2_STDCXXFLAGS = $(filter-out -ffreestanding,$(OS2_BASEFLAGS)) \
                  -U__linux__ -U__gnu_linux__ -U__unix__ -Ulinux -Uunix \
                  -nostdinc -nostdinc++ -isystem $(WARPINE_SDK)/libcxx/config \
                  -isystem $(OS2_LIBCXX_SRC)/include -isystem $(WARPINE_SDK)/include \
                  -isystem $(OS2_COMPILER_INCLUDE) -std=gnu++17 -fexceptions -frtti
OS2_LIBSTDCXX = $(OS2_BUILD)/libos2stdcxx.a
OS2_GXX_MAJOR = $(firstword $(subst ., ,$(shell $(OS2_CXX) -dumpversion 2>/dev/null)))
OS2_LIBCXX_REFUSED = $(if $(findstring clang,$(notdir $(OS2_CXX))),,$(shell [ "0$(OS2_GXX_MAJOR)" -ge 16 ] \
                     && echo "g++ $(OS2_GXX_MAJOR) refuses libc++ 19's headers (g++ 14 or clang build it)"))

# WE programs (Warpine's 64-bit format, ADR-0179 / ADR-0180): x86-64 code,
# not position-independent, the small code model (everything below 2 GB),
# the SDK's headers; linked with `$(LX_LINK) --we --gc-sections
# $(OS2_WE_CRT0) <objects> $(OS2_WE_LIBC) -o prog.exe`: the same C runtime
# as 32-bit programs' (but for setjmp / longjmp and DosGetMessage), built
# as x86-64 code by `make -C $(WARPINE_SDK) we` (samples/we_hello).
OS2_WE_BASEFLAGS = -m64 -O2 -ffreestanding -fno-pic -mcmodel=small -fno-stack-protector \
                   -ffunction-sections -fdata-sections -fasynchronous-unwind-tables
ifneq ($(findstring clang,$(notdir $(CC))),)
OS2_WE_BASEFLAGS += --target=x86_64-unknown-none
endif
OS2_WE_CFLAGS = $(OS2_WE_BASEFLAGS) -nostdinc -isystem $(WARPINE_SDK)/include -isystem $(OS2_BUILD)/include \
                -isystem $(shell $(CC) -m64 -print-file-name=include)
# Vulkan (ADR-0217): Khronos' headers, once ./vendor/setup_vulkan_headers.sh
# fetched them. Add $(OS2_WE_VULKAN) to $(OS2_WE_CFLAGS); the calls are
# imports as any others.
OS2_VULKAN_HEADER = $(WARPINE_SDK)/../vendor/vulkan/include/vulkan/vulkan.h
OS2_WE_VULKAN = -isystem $(WARPINE_SDK)/../vendor/vulkan/include
OS2_WE_CRT0 = $(OS2_BUILD)/we/crt0.o
# A WE DLL (ADR-0198): `$(LX_LINK) --we --dll --export A,B $(OS2_WE_DLL0)
# <objects> $(OS2_WE_LIBC) -o x.dll`; its _DLL_InitTerm, as $(OS2_DLL0)'s,
# called System V (the module handle in RDI, the flag in RSI).
OS2_WE_DLL0 = $(OS2_BUILD)/we/dll0.o
OS2_WE_LIBC = $(OS2_BUILD)/we/libos2c.a
# C++ for WE programs (ADR-0109 addendum 2026-12-11): the SDK's own C++
# runtime built as x86-64 code, exceptions unwinding through .eh_frame (in
# the program's unwind object, ADR-0179); `$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS)`,
# linked with $(OS2_WE_LIBCXX) before $(OS2_WE_LIBC).
OS2_WE_CXX ?= $(OS2_CXX)
OS2_WE_CXXFLAGS = $(filter-out -ffreestanding,$(OS2_WE_BASEFLAGS)) \
                  -nostdinc -nostdinc++ -isystem $(WARPINE_SDK)/include/c++ \
                  -isystem $(WARPINE_SDK)/include -isystem $(shell $(CC) -m64 -print-file-name=include) \
                  -std=gnu++17 -fexceptions -frtti
OS2_WE_LIBCXX = $(OS2_BUILD)/we/libos2cxx.a
# LLVM's libc++ for WE programs (ADR-0103 addendum, round nine follow-ups):
# the same headers and configuration as x86-64 code, LP64;
# `$(OS2_WE_CXX) $(OS2_WE_STDCXXFLAGS)`, linked with $(OS2_WE_LIBSTDCXX)
# (`make -C $(WARPINE_SDK) we-stdcxx`) before $(OS2_WE_LIBCXX) and
# $(OS2_WE_LIBC). The same compilers as for 32-bit programs
# (OS2_LIBCXX_REFUSED).
OS2_WE_STDCXXFLAGS = $(filter-out -ffreestanding,$(OS2_WE_BASEFLAGS)) \
                     -U__linux__ -U__gnu_linux__ -U__unix__ -Ulinux -Uunix \
                     -nostdinc -nostdinc++ -isystem $(WARPINE_SDK)/libcxx/config \
                     -isystem $(OS2_LIBCXX_SRC)/include -isystem $(WARPINE_SDK)/include \
                     -isystem $(shell $(CC) -m64 -print-file-name=include) -std=gnu++17 -fexceptions -frtti
OS2_WE_LIBSTDCXX = $(OS2_BUILD)/we/libos2stdcxx.a
# SOM's class libraries for WE programs (ADR-0189): the Workplace Shell
# and Interface Repository classes as x86-64 code, from the same bindings
# (`make -C $(WARPINE_SDK) we-wps we-somir`); link them before
# $(OS2_WE_LIBC). Their DLL forms, WPSCLS.DLL and SOMIR.DLL, as WE DLLs
# (`make -C $(WARPINE_SDK) we-wps-dll we-somir-dll`): link $(OS2_WE_WPS_DLL)
# in place of $(OS2_WE_LIBWPS); put each beside the program as WPSCLS.DLL /
# SOMIR.DLL.
OS2_WE_LIBWPS = $(OS2_BUILD)/we/libwps.a
OS2_WE_WPS_DLL = $(OS2_BUILD)/we/wpscls.dll
OS2_WE_SOMIR_DLL = $(OS2_BUILD)/we/somir.dll
# The checked classes for WE programs (`make -C $(WARPINE_SDK) we-wps-checked`).
OS2_WE_LIBWPS_CHECKED = $(OS2_BUILD)/we/libwps-checked.a
OS2_WE_LIBSOMIR = $(OS2_BUILD)/we/libsomir.a

# A make given OS2_SDK_READY=1 uses the SDK in $(OS2_BUILD) as it is: these
# rules are not there, so nothing writes in a folder many makes share.
ifeq ($(WARPINE_SDK_BUILDING)$(OS2_SDK_READY),)
$(OS2_WE_CRT0) $(OS2_WE_DLL0) $(OS2_WE_LIBC) $(OS2_WE_LIBCXX):
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) we
$(OS2_LIBC) $(OS2_CRT0) $(OS2_DLL0) $(OS2_LIBCXX):
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD)
$(OS2_LIBWPS) $(OS2_WPS_DLL): $(SOMIDL) $(wildcard $(WARPINE_SDK)/wps/* $(WARPINE_SDK)/include/wp*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) wps
$(OS2_LIBWPS_CHECKED): $(SOMIDL) $(wildcard $(WARPINE_SDK)/wps/* $(WARPINE_SDK)/include/wp*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) wps checked
$(OS2_LIBSOMIR) $(OS2_SOM_IR) $(OS2_SOMIR_DLL): $(SOMIDL) $(wildcard $(WARPINE_SDK)/somir/* $(WARPINE_SDK)/include/*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) somir
$(OS2_WE_LIBWPS): $(SOMIDL) $(wildcard $(WARPINE_SDK)/wps/* $(WARPINE_SDK)/include/wp*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) we-wps
$(OS2_WE_LIBWPS_CHECKED): $(SOMIDL) $(wildcard $(WARPINE_SDK)/wps/* $(WARPINE_SDK)/include/wp*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) wps we-wps-checked
$(OS2_WE_LIBSOMIR): $(SOMIDL) $(wildcard $(WARPINE_SDK)/somir/* $(WARPINE_SDK)/include/*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) we-somir
$(OS2_WE_WPS_DLL): $(SOMIDL) $(wildcard $(WARPINE_SDK)/wps/* $(WARPINE_SDK)/include/wp*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) LX_LINK=$(LX_LINK) wps we we-wps-dll
$(OS2_WE_SOMIR_DLL): $(SOMIDL) $(wildcard $(WARPINE_SDK)/somir/* $(WARPINE_SDK)/include/*.idl)
	$(MAKE) -C $(WARPINE_SDK) CC=$(CC) OS2_BUILD=$(OS2_BUILD) SOMIDL=$(SOMIDL) LX_LINK=$(LX_LINK) somir we we-somir-dll
endif
