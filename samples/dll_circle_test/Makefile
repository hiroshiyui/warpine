# SPDX-License-Identifier: GPL-3.0-or-later
# samples/dll_circle_test/Makefile
#
# DLLs that import from each other (ADR-0253): one source, pair.c, built as
# two pairs, dll_circle_test.exe, which loads them, and dll_circle_start.exe,
# which imports one. we.mk builds them as WE.

WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCC386      = $(WATCOM_ROOT)/binl64/wcc386
WLINK       = $(WATCOM_ROOT)/binl64/wlink

export WATCOM  = $(WATCOM_ROOT)
export INCLUDE = $(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h
export PATH   := $(WATCOM_ROOT)/binl64:$(PATH)

# No stack checks (-s): each of a pair is called while its own C library is
# not initialized yet, which they need.
CFLAGS = -zq -bt=os2 -wx -we -s

include pairs.mk

all: dll_circle_test.exe dll_circle_start.exe $(DLLS:%=%.dll)

$(DLLS:%=%.obj): %.obj: pair.c pairs.mk Makefile
	$(WCC386) $(CFLAGS) -bd $(addprefix -d,$(DEFS_$*)) -dNAME=\"$*\" -fo=$@ $<
%.dll: %.obj
	$(WLINK) name $@ system os2v2_dll initinstance terminstance option quiet file $< \
		export $(subst $(comma),$(comma) ,$(EXPORTS_$*)) import $(IMPORT_$*)

dll_circle_test.obj: dll_circle_test.c
	$(WCC386) $(CFLAGS) -fo=$@ $<
dll_circle_start.obj: dll_circle_test.c
	$(WCC386) $(CFLAGS) -dSTARTED -fo=$@ $<
dll_circle_test.exe: dll_circle_test.obj
	$(WLINK) name $@ system os2v2 option quiet file $<
dll_circle_start.exe: dll_circle_start.obj
	$(WLINK) name $@ system os2v2 option quiet file $< import PairaNumber PAIRA.1, PairaAsks PAIRA.2

clean:
	rm -f *.obj *.exe *.dll *.lib *.err *.o
	rm -rf we

.PHONY: all clean
.PRECIOUS: %.obj
