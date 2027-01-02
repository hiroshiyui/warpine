# SPDX-License-Identifier: GPL-3.0-or-later
# sdk/Makefile - Warpine's small C runtime for GCC and clang (ADR-0096):
#   make            the runtime for gcc, in build/gcc/
#   make CC=clang   the runtime for clang, in build/clang/
# It writes crt0.o (link it first in a program), dll0.o (link it first in
# a DLL), libos2c.a (link it last), and libos2cxx.a, the C++ runtime
# (link it before libos2c.a; ADR-0103), with g++ or clang++; and, when
# somidl is built, libwps.a, the Workplace Shell classes (ADR-0129), with
# their bindings in include/ (`make wps` builds them alone), and libsomir.a,
# the Interface Repository classes (ADR-0145), with som.ir (`make somir`).

WARPINE_SDK_BUILDING = 1
include os2.mk

LIBC_SRCS = string.c stdlib.c malloc.c stdio.c printf.c dtoa.c strtod.c math.c mathfl.c wide.c fenv.c time.c scanf.c msgstub.c divdi3.c setjmp.c in6addr.c wrpime.c locale.c
LIBC_OBJS = $(LIBC_SRCS:%.c=$(OS2_BUILD)/%.o)
HEADERS   = $(wildcard include/*.h include/os2/*.h) libc/libc_internal.h

# The runtime's own memcpy and memset must not be turned into calls to
# themselves. OS2_CFLAGS's unwind tables let a C++ exception thrown for a
# trap in the C library (a bad pointer given to memcpy) unwind through it
# (ADR-0110).
LIBC_CFLAGS = $(OS2_CFLAGS) \
              -std=gnu11 -Wall -Wextra -Werror
ifeq ($(findstring clang,$(notdir $(CC))),)
LIBC_CFLAGS += -fno-tree-loop-distribute-patterns
endif

# WE programs (ADR-0180): the same runtime as x86-64 code, built by
# `make we` into $(OS2_BUILD)/we (setjmp.c and msgstub.c have x86-64
# versions), but for i386's 64-bit division helpers; its crt0 and dll0 (WE
# DLLs' start-up, ADR-0198) from the same sources.
WE_BUILD       = $(OS2_BUILD)/we
WE_LIBC_SRCS   = $(filter-out divdi3.c,$(LIBC_SRCS))
WE_LIBC_OBJS   = $(WE_LIBC_SRCS:%.c=$(WE_BUILD)/%.o)
WE_LIBC_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror
ifeq ($(findstring clang,$(notdir $(CC))),)
WE_LIBC_CFLAGS += -fno-tree-loop-distribute-patterns
endif

CXX_SRCS  = new.cc stdexcept.cc typeinfo.cc cxa_exception.cc
CXX_OBJS  = $(OS2_BUILD)/unwind.o $(CXX_SRCS:%.cc=$(OS2_BUILD)/%.o)
CXX_HEADERS = $(wildcard include/c++/*) include/unwind.h libcxx/cxxabi_internal.h

all: $(OS2_CRT0) $(OS2_DLL0) $(OS2_LIBC) $(OS2_LIBCXX)

$(OS2_BUILD)/%.o: libc/%.c $(HEADERS) | $(OS2_BUILD)
	$(CC) $(LIBC_CFLAGS) -c $< -o $@

$(OS2_LIBC): $(LIBC_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

we: $(OS2_WE_CRT0) $(OS2_WE_DLL0) $(OS2_WE_LIBC) $(OS2_WE_LIBCXX)

$(WE_BUILD)/%.o: libc/%.c $(HEADERS)
	@mkdir -p $(WE_BUILD)
	$(CC) $(WE_LIBC_CFLAGS) -c $< -o $@

$(OS2_WE_LIBC): $(WE_LIBC_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

# The unwinder is C, with unwind tables of its own for the frames it
# starts from; the rest is C++.
$(OS2_BUILD)/unwind.o: libcxx/unwind.c $(HEADERS) include/unwind.h | $(OS2_BUILD)
	$(CC) $(LIBC_CFLAGS) -funwind-tables -c $< -o $@

$(OS2_BUILD)/%.o: libcxx/%.cc $(HEADERS) $(CXX_HEADERS) | $(OS2_BUILD)
	$(OS2_CXX) $(OS2_CXXFLAGS) -Wall -Wextra -Werror -c $< -o $@

$(OS2_LIBCXX): $(CXX_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

# libc++'s compiled parts its headers need (round eight T5): the explicit
# instantiations of std::string and std::sort, std::bad_function_call, the
# hash tables' primes, std::shared_ptr's counts and the exceptions of
# std::optional, std::variant and std::any,
# from the pinned sources (./vendor/setup_libcxx.sh), built as libc++'s own
# build does with no ABI library (this runtime is one), by clang or g++
# (round nine T3; g++ 14: libc++ 19 is too old for g++ 16).
STDCXX_SRCS = algorithm string functional hash memory optional variant any
STDCXX_OBJS = $(STDCXX_SRCS:%=$(OS2_BUILD)/stdcxx/%.o) $(OS2_BUILD)/stdcxx/libcxx_abi.o

# The exception classes' members libc++ declares out of line and leaves to
# its ABI library (this runtime).
$(OS2_BUILD)/stdcxx/libcxx_abi.o: libcxx/libcxx_abi.cc $(wildcard libcxx/config/*) $(HEADERS)
	@mkdir -p $(dir $@)
	$(OS2_CXX) $(OS2_STDCXXFLAGS) -Wall -Wextra -Werror -c $< -o $@

$(OS2_BUILD)/stdcxx/%.o: $(OS2_LIBCXX_SRC)/src/%.cpp $(wildcard libcxx/config/*) $(HEADERS)
	@mkdir -p $(dir $@)
	$(OS2_CXX) $(OS2_STDCXXFLAGS) -std=gnu++23 -D_LIBCPP_BUILDING_LIBRARY -D_LIBCPP_BUILDING_HAS_NO_ABI_LIBRARY \
	    -I $(OS2_LIBCXX_SRC)/src -c $< -o $@

$(OS2_LIBSTDCXX): $(STDCXX_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

ifeq ($(wildcard $(OS2_LIBCXX_SRC)/include/__config),)
stdcxx:
	@echo "stdcxx: skipped, libc++ not fetched (./vendor/setup_libcxx.sh)"
else ifneq ($(OS2_LIBCXX_REFUSED),)
stdcxx:
	@echo "stdcxx: skipped, $(OS2_LIBCXX_REFUSED)"
else
stdcxx: $(OS2_CRT0) $(OS2_LIBC) $(OS2_LIBCXX) $(OS2_LIBSTDCXX)
endif

# The C++ runtime for WE programs (ADR-0109 addendum 2026-12-11): the same
# sources as x86-64 code.
WE_CXX_OBJS = $(WE_BUILD)/unwind.o $(CXX_SRCS:%.cc=$(WE_BUILD)/%.o)

$(WE_BUILD)/unwind.o: libcxx/unwind.c $(HEADERS) include/unwind.h
	@mkdir -p $(WE_BUILD)
	$(CC) $(WE_LIBC_CFLAGS) -funwind-tables -c $< -o $@

$(WE_BUILD)/%.o: libcxx/%.cc $(HEADERS) $(CXX_HEADERS)
	@mkdir -p $(WE_BUILD)
	$(OS2_WE_CXX) $(OS2_WE_CXXFLAGS) -Wall -Wextra -Werror -c $< -o $@

$(OS2_WE_LIBCXX): $(WE_CXX_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

# libc++'s compiled parts for WE programs (round nine follow-ups): the
# same sources as x86-64 code.
WE_STDCXX_OBJS = $(STDCXX_SRCS:%=$(WE_BUILD)/stdcxx/%.o) $(WE_BUILD)/stdcxx/libcxx_abi.o

$(WE_BUILD)/stdcxx/libcxx_abi.o: libcxx/libcxx_abi.cc $(wildcard libcxx/config/*) $(HEADERS)
	@mkdir -p $(dir $@)
	$(OS2_WE_CXX) $(OS2_WE_STDCXXFLAGS) -Wall -Wextra -Werror -c $< -o $@

$(WE_BUILD)/stdcxx/%.o: $(OS2_LIBCXX_SRC)/src/%.cpp $(wildcard libcxx/config/*) $(HEADERS)
	@mkdir -p $(dir $@)
	$(OS2_WE_CXX) $(OS2_WE_STDCXXFLAGS) -std=gnu++23 -D_LIBCPP_BUILDING_LIBRARY -D_LIBCPP_BUILDING_HAS_NO_ABI_LIBRARY \
	    -I $(OS2_LIBCXX_SRC)/src -c $< -o $@

$(OS2_WE_LIBSTDCXX): $(WE_STDCXX_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

ifeq ($(wildcard $(OS2_LIBCXX_SRC)/include/__config),)
we-stdcxx:
	@echo "we-stdcxx: skipped, libc++ not fetched (./vendor/setup_libcxx.sh)"
else ifneq ($(OS2_LIBCXX_REFUSED),)
we-stdcxx:
	@echo "we-stdcxx: skipped, $(OS2_LIBCXX_REFUSED)"
else
we-stdcxx: $(OS2_WE_CRT0) $(OS2_WE_LIBC) $(OS2_WE_LIBCXX) $(OS2_WE_LIBSTDCXX)
endif

# The Workplace Shell classes: each one's IDL in include/, its C in wps/;
# usage bindings into $(OS2_BUILD)/include, implementation bindings into
# $(OS2_BUILD)/wps, then the library.
WPS_CLASSES = wpobject wpabstract wptrans wpfsys wpdataf wpfolder wppgm wpshadow wpdesk wprootf wpdisk wpdrives wptrash wplaunch wpprint
WPS_IDLS    = $(WPS_CLASSES:%=include/%.idl) include/wptypes.idl $(wildcard include/som*.idl)
WPS_HEADERS = $(WPS_CLASSES:%=$(OS2_BUILD)/include/%.h)
WPS_CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -I$(OS2_BUILD)/wps
ifneq ($(wildcard $(SOMIDL)),)
all: $(OS2_LIBWPS)
endif
wps: $(OS2_LIBWPS)

$(OS2_BUILD)/include/%.h $(OS2_BUILD)/wps/%.ih &: include/%.idl $(WPS_IDLS) $(SOMIDL)
	mkdir -p $(OS2_BUILD)/include $(OS2_BUILD)/wps
	$(SOMIDL) -I include -s h -o $(OS2_BUILD)/include $<
	$(SOMIDL) -I include -s ih -o $(OS2_BUILD)/wps $<

$(OS2_BUILD)/wps/%.o: wps/%.c $(OS2_BUILD)/wps/%.ih $(WPS_HEADERS) wps/wpsint.h $(HEADERS)
	$(CC) $(WPS_CFLAGS) -c $< -o $@

# libwps code that is not a class (no bindings of its own): the folder
# picker of the pop-up menu, the Settings notebook (wpsettings.c), a
# folder's Find... (wpfind.c, round six), the desktop's archives
# (wparchive.c, round eight S7), printing a text file (wpprfile.c, round
# nine S4), the classes' texts (wptexts.c, ADR-0237).
WPS_EXTRA = wppick wpsettings wpfind wparchive wpprfile wpdrag wptexts
$(WPS_EXTRA:%=$(OS2_BUILD)/wps/%.o): $(OS2_BUILD)/wps/%.o: wps/%.c $(WPS_HEADERS) wps/wpsint.h $(HEADERS)
	$(CC) $(WPS_CFLAGS) -c $< -o $@

$(OS2_BUILD)/wps/wptexts.o $(OS2_BUILD)/wps-checked/wptexts.o $(WE_BUILD)/wps/wptexts.o $(WE_BUILD)/wps-checked/wptexts.o: wps/wptexts.def

$(OS2_LIBWPS): $(WPS_CLASSES:%=$(OS2_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(OS2_BUILD)/wps/%.o)
	rm -f $@
	$(AR) rcs $@ $^

# The checked libwps (ADR-0191 addendum, enforcement part 2): the same
# classes with -DWRP_WPS_CHECKED, their invariants checked after every
# change of a list; for tests (wps_object_test's checked program).
WPS_CHECKED_OBJS = $(WPS_CLASSES:%=$(OS2_BUILD)/wps-checked/%.o) $(WPS_EXTRA:%=$(OS2_BUILD)/wps-checked/%.o)
ifneq ($(wildcard $(SOMIDL)),)
all: $(OS2_LIBWPS_CHECKED)
endif
checked: $(OS2_LIBWPS_CHECKED)
$(OS2_BUILD)/wps-checked/%.o: wps/%.c $(WPS_HEADERS) $(WPS_CLASSES:%=$(OS2_BUILD)/wps/%.ih) wps/wpsint.h $(HEADERS)
	mkdir -p $(OS2_BUILD)/wps-checked
	$(CC) $(WPS_CFLAGS) -DWRP_WPS_CHECKED -c $< -o $@
$(OS2_LIBWPS_CHECKED): $(WPS_CHECKED_OBJS)
	rm -f $@
	$(AR) rcs $@ $^

# WPSCLS.DLL (ADR-0162): the same classes as a DLL, their NewClass
# procedures and class data exported, so a program and the Workplace class
# DLLs it loads share one WPObject. Link it instead of $(OS2_LIBWPS).
# Its resources, for both widths, are the classes' English texts; those in
# the user's languages are files beside it (apps/wpshell's Makefile).
ifneq ($(and $(wildcard $(SOMIDL)),$(wildcard $(LX_LINK)),$(wildcard $(OS2_RC))),)
all: $(OS2_WPS_DLL)
wps: $(OS2_WPS_DLL)
endif
WPS_EXPORTS = WPObjectNewClass,WPObjectClassData,WPObjectCClassData,M_WPObjectNewClass,M_WPObjectClassData,M_WPObjectCClassData,WPAbstractNewClass,WPAbstractClassData,WPAbstractCClassData,M_WPAbstractNewClass,M_WPAbstractClassData,M_WPAbstractCClassData,WPTransientNewClass,WPTransientClassData,WPTransientCClassData,WPFileSystemNewClass,WPFileSystemClassData,WPFileSystemCClassData,M_WPFileSystemNewClass,M_WPFileSystemClassData,M_WPFileSystemCClassData,WPDataFileNewClass,WPDataFileClassData,WPDataFileCClassData,M_WPDataFileNewClass,M_WPDataFileClassData,M_WPDataFileCClassData,WPFolderNewClass,WPFolderClassData,WPFolderCClassData,M_WPFolderNewClass,M_WPFolderClassData,M_WPFolderCClassData,WPProgramNewClass,WPProgramClassData,WPProgramCClassData,M_WPProgramNewClass,M_WPProgramClassData,M_WPProgramCClassData,WPShadowNewClass,WPShadowClassData,WPShadowCClassData,WPDesktopNewClass,WPDesktopClassData,WPDesktopCClassData,M_WPDesktopNewClass,M_WPDesktopClassData,M_WPDesktopCClassData,WPRootFolderNewClass,WPRootFolderClassData,WPRootFolderCClassData,WPDiskNewClass,WPDiskClassData,WPDiskCClassData,M_WPDiskNewClass,M_WPDiskClassData,M_WPDiskCClassData,WPDrivesNewClass,WPDrivesClassData,WPDrivesCClassData,M_WPDrivesNewClass,M_WPDrivesClassData,M_WPDrivesCClassData,WPTrashBinNewClass,WPTrashBinClassData,WPTrashBinCClassData,M_WPTrashBinNewClass,M_WPTrashBinClassData,M_WPTrashBinCClassData,WPLaunchPadNewClass,WPLaunchPadClassData,WPLaunchPadCClassData,M_WPLaunchPadNewClass,M_WPLaunchPadClassData,M_WPLaunchPadCClassData,WPPrinterNewClass,WPPrinterClassData,WPPrinterCClassData,M_WPPrinterNewClass,M_WPPrinterClassData,M_WPPrinterCClassData,wrp_wps_start_with_file,wrp_wps_program_by_name,wrp_wps_programs_by_name,wrp_wps_set_desktop_inset,wrp_wps_mark_session,wrp_wps_quit_after_programs,wrp_wps_close_programs,wrp_wps_shut_down,wrp_wps_archive_settings,wrp_wps_archive_now,wrp_wps_archive_list,wrp_wps_restore_archive,wrp_wps_shown_title
WPS_RES = $(OS2_BUILD)/wps/wpscls.res
$(WPS_RES): wps/wpscls.rc wps/wptexts.def $(OS2_RC)
	@mkdir -p $(OS2_BUILD)/wps
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@
$(OS2_WPS_DLL): $(WPS_CLASSES:%=$(OS2_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(OS2_BUILD)/wps/%.o) $(WPS_RES) $(OS2_DLL0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --initinstance --terminstance --export $(WPS_EXPORTS) \
		$(OS2_DLL0) $(WPS_CLASSES:%=$(OS2_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(OS2_BUILD)/wps/%.o) $(WPS_RES) $(OS2_LIBC) -o $@

# The Interface Repository classes: IDL in include/, C in somir/;
# implementation bindings into $(OS2_BUILD)/somir. som.ir describes the
# SOM root classes and these, each file added in turn (somidl -s ir).
SOMIR_CLASSES = containd containr moduledf attribdf paramdef excptdef typedef constdef operatdf intfacdf repostry
SOMIR_IDLS    = $(SOMIR_CLASSES:%=include/%.idl) $(wildcard include/som*.idl)
SOMIR_HEADERS = $(SOMIR_CLASSES:%=$(OS2_BUILD)/include/%.h)
SOMIR_CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -I$(OS2_BUILD)/somir
ifneq ($(wildcard $(SOMIDL)),)
all: $(OS2_LIBSOMIR) $(OS2_SOM_IR)
endif
somir: $(OS2_LIBSOMIR) $(OS2_SOM_IR)
ifneq ($(and $(wildcard $(SOMIDL)),$(wildcard $(LX_LINK))),)
all: $(OS2_SOMIR_DLL)
somir: $(OS2_SOMIR_DLL)
endif

$(SOMIR_HEADERS): $(OS2_BUILD)/include/%.h: include/%.idl $(SOMIR_IDLS) $(SOMIDL)
	mkdir -p $(OS2_BUILD)/include
	$(SOMIDL) -I include -s h -o $(OS2_BUILD)/include $<
$(SOMIR_CLASSES:%=$(OS2_BUILD)/somir/%.ih): $(OS2_BUILD)/somir/%.ih: include/%.idl $(SOMIR_IDLS) $(SOMIDL)
	mkdir -p $(OS2_BUILD)/somir
	$(SOMIDL) -I include -s ih -o $(OS2_BUILD)/somir $<

$(SOMIR_CLASSES:%=$(OS2_BUILD)/somir/%.o): $(OS2_BUILD)/somir/%.o: somir/%.c $(OS2_BUILD)/somir/%.ih $(SOMIR_HEADERS) somir/irint.h $(HEADERS)
	$(CC) $(SOMIR_CFLAGS) -c $< -o $@
$(OS2_BUILD)/somir/irstore.o: somir/irstore.c $(SOMIR_HEADERS) somir/irint.h $(HEADERS)
	mkdir -p $(OS2_BUILD)/somir
	$(CC) $(SOMIR_CFLAGS) -c $< -o $@

$(OS2_LIBSOMIR): $(SOMIR_CLASSES:%=$(OS2_BUILD)/somir/%.o) $(OS2_BUILD)/somir/irstore.o
	rm -f $@
	$(AR) rcs $@ $^

# SOMIR.DLL: the classes' NewClass procedures exported, which somFindClass
# calls; a program uses the classes through their methods.
SOMIR_EXPORTS = ContainedNewClass,ContainerNewClass,ModuleDefNewClass,InterfaceDefNewClass,AttributeDefNewClass,OperationDefNewClass,ParameterDefNewClass,TypeDefNewClass,ConstantDefNewClass,ExceptionDefNewClass,RepositoryNewClass
$(OS2_SOMIR_DLL): $(SOMIR_CLASSES:%=$(OS2_BUILD)/somir/%.o) $(OS2_BUILD)/somir/irstore.o $(OS2_DLL0) $(OS2_LIBC)
	$(LX_LINK) --gc-sections --dll --initinstance --terminstance --export $(SOMIR_EXPORTS) \
		$(OS2_DLL0) $(SOMIR_CLASSES:%=$(OS2_BUILD)/somir/%.o) $(OS2_BUILD)/somir/irstore.o $(OS2_LIBC) -o $@

$(OS2_SOM_IR): $(SOMIR_IDLS) $(SOMIDL)
	rm -f $@
	for f in somobj somcls somcm $(SOMIR_CLASSES); do SOMIR=$@ $(SOMIDL) -I include -s ir include/$$f.idl > /dev/null || exit 1; done

# The same class libraries for WE programs (ADR-0189): x86-64 objects
# from the same sources and bindings, in $(WE_BUILD).
WE_WPS_CFLAGS   = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -I$(OS2_BUILD)/wps
WE_SOMIR_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -Werror -I$(OS2_BUILD)/somir
we-wps: $(OS2_WE_LIBWPS)
we-somir: $(OS2_WE_LIBSOMIR)

$(WPS_CLASSES:%=$(WE_BUILD)/wps/%.o): $(WE_BUILD)/wps/%.o: wps/%.c $(OS2_BUILD)/wps/%.ih $(WPS_HEADERS) wps/wpsint.h $(HEADERS)
	@mkdir -p $(WE_BUILD)/wps
	$(CC) $(WE_WPS_CFLAGS) -c $< -o $@
$(WPS_EXTRA:%=$(WE_BUILD)/wps/%.o): $(WE_BUILD)/wps/%.o: wps/%.c $(WPS_HEADERS) wps/wpsint.h $(HEADERS)
	@mkdir -p $(WE_BUILD)/wps
	$(CC) $(WE_WPS_CFLAGS) -c $< -o $@
$(OS2_WE_LIBWPS): $(WPS_CLASSES:%=$(WE_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(WE_BUILD)/wps/%.o)
	rm -f $@
	$(AR) rcs $@ $^

# The checked libwps for WE programs (round four): the x86-64 classes with
# -DWRP_WPS_CHECKED, as $(OS2_LIBWPS_CHECKED) is for 32-bit ones.
we-wps-checked: $(OS2_WE_LIBWPS_CHECKED)
$(WE_BUILD)/wps-checked/%.o: wps/%.c $(WPS_HEADERS) $(WPS_CLASSES:%=$(OS2_BUILD)/wps/%.ih) wps/wpsint.h $(HEADERS)
	@mkdir -p $(WE_BUILD)/wps-checked
	$(CC) $(WE_WPS_CFLAGS) -DWRP_WPS_CHECKED -c $< -o $@
$(OS2_WE_LIBWPS_CHECKED): $(WPS_CLASSES:%=$(WE_BUILD)/wps-checked/%.o) $(WPS_EXTRA:%=$(WE_BUILD)/wps-checked/%.o)
	rm -f $@
	$(AR) rcs $@ $^

$(SOMIR_CLASSES:%=$(WE_BUILD)/somir/%.o): $(WE_BUILD)/somir/%.o: somir/%.c $(OS2_BUILD)/somir/%.ih $(SOMIR_HEADERS) somir/irint.h $(HEADERS)
	@mkdir -p $(WE_BUILD)/somir
	$(CC) $(WE_SOMIR_CFLAGS) -c $< -o $@
$(WE_BUILD)/somir/irstore.o: somir/irstore.c $(SOMIR_HEADERS) somir/irint.h $(HEADERS)
	@mkdir -p $(WE_BUILD)/somir
	$(CC) $(WE_SOMIR_CFLAGS) -c $< -o $@
$(OS2_WE_LIBSOMIR): $(SOMIR_CLASSES:%=$(WE_BUILD)/somir/%.o) $(WE_BUILD)/somir/irstore.o
	rm -f $@
	$(AR) rcs $@ $^

# WPSCLS.DLL and SOMIR.DLL as WE DLLs (round seven W5, ADR-0189
# addendum): the same objects and exports as the 32-bit DLLs, for WE
# programs and the WE Workplace class DLLs they load.
we-wps-dll: $(OS2_WE_WPS_DLL)
we-somir-dll: $(OS2_WE_SOMIR_DLL)
$(OS2_WE_WPS_DLL): $(WPS_CLASSES:%=$(WE_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(WE_BUILD)/wps/%.o) $(WPS_RES) $(OS2_WE_DLL0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --dll --initinstance --terminstance --export $(WPS_EXPORTS) \
		$(OS2_WE_DLL0) $(WPS_CLASSES:%=$(WE_BUILD)/wps/%.o) $(WPS_EXTRA:%=$(WE_BUILD)/wps/%.o) $(WPS_RES) $(OS2_WE_LIBC) -o $@
$(OS2_WE_SOMIR_DLL): $(SOMIR_CLASSES:%=$(WE_BUILD)/somir/%.o) $(WE_BUILD)/somir/irstore.o $(OS2_WE_DLL0) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections --dll --initinstance --terminstance --export $(SOMIR_EXPORTS) \
		$(OS2_WE_DLL0) $(SOMIR_CLASSES:%=$(WE_BUILD)/somir/%.o) $(WE_BUILD)/somir/irstore.o $(OS2_WE_LIBC) -o $@

$(OS2_BUILD):
	mkdir -p $@

clean:
	rm -rf build

.PHONY: all clean wps checked somir stdcxx we-stdcxx we-wps we-wps-checked we-somir we-wps-dll we-somir-dll
