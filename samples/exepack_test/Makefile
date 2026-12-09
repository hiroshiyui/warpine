# SPDX-License-Identifier: GPL-3.0-or-later
# samples/exepack_test/Makefile
#
# exepack_test.exe and its DLL exepkdll.dll (ADR-0176), linked unpacked by
# Open Watcom; tests/integration.rs packs both with lx-link --repack.

WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
WCC386      = $(WATCOM_ROOT)/binl64/wcc386
WLINK       = $(WATCOM_ROOT)/binl64/wlink

export WATCOM  = $(WATCOM_ROOT)
export INCLUDE = $(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h
export PATH   := $(WATCOM_ROOT)/binl64:$(PATH)

all: exepack_test.exe exepkdll.dll

exepkdll.obj: exepkdll.c
	$(WCC386) -zq -bt=os2 -zl -s -fo=$@ $<

exepkdll.dll: exepkdll.obj
	$(WLINK) format os2 lx dll name $@ option quiet option nodefaultlibs file $< \
		export ExpPhrase.1,ExpRun.2,ExpAnswer.3 option implib=exepkdll.lib

exepkdll.lib: exepkdll.dll

exepack_test.exe: exepack_test.c exepkdll.lib
	$(WCL386) -q -bt=os2 -l=os2v2 -fe=$@ exepack_test.c exepkdll.lib

clean:
	rm -f *.exe *.dll *.obj *.o *.lib *.err

.PHONY: all clean
