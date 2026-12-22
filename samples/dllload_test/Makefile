# SPDX-License-Identifier: GPL-3.0-or-later
# samples/dllload_test/Makefile
#
# DLLs loaded from any thread, and loads that fail (ADR-0219): one source,
# loaddll.c, built as seven DLLs, and dllload_test.exe, which loads them.

WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCC386      = $(WATCOM_ROOT)/binl64/wcc386
WLINK       = $(WATCOM_ROOT)/binl64/wlink

export WATCOM  = $(WATCOM_ROOT)
export INCLUDE = $(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h
export PATH   := $(WATCOM_ROOT)/binl64:$(PATH)

# No stack checks (-s): the runtime does not know DosCreateThread's threads.
CFLAGS = -zq -bt=os2 -wx -we -s

DLLS = slowa slowb slowbad user impbad circlea circleb

DEFS_slowa   = -dSLOW -dREADY=SlowaReady
DEFS_slowb   = -dSLOW -dREADY=SlowbReady
DEFS_slowbad = -dSLOW -dFAILS -dREADY=SlowbadReady
DEFS_user    = -dUSES -dREADY=UserReady
DEFS_impbad  = -dIMPORTBAD -dREADY=ImpbadReady
DEFS_circlea = -dSLOW -dPARTNER="CIRCLEB" -dREADY=CircleaReady
DEFS_circleb = -dSLOW -dPARTNER="CIRCLEA" -dREADY=CirclebReady

all: dllload_test.exe $(DLLS:%=%.dll)

%.obj: loaddll.c Makefile
	$(WCC386) $(CFLAGS) -bd $(subst ",\",$(DEFS_$*)) -dNAME=\"$*\" -fo=$@ $<

# READY is each DLL's entry 1.
%.dll: %.obj
	$(WLINK) name $@ system os2v2_dll initinstance terminstance option quiet option implib=$*.lib \
		file $< $(if $(LIBS_$*),library $(LIBS_$*)) export $(patsubst -dREADY=%,%,$(filter -dREADY=%,$(DEFS_$*))).1

LIBS_user   = slowa.lib
LIBS_impbad = slowbad.lib
user.dll: slowa.dll
impbad.dll: slowbad.dll

dllload_test.obj: dllload_test.c
	$(WCC386) $(CFLAGS) -bm -fo=$@ $<
dllload_test.exe: dllload_test.obj
	$(WLINK) name $@ system os2v2 option quiet file $<

clean:
	rm -f *.obj *.exe *.dll *.lib *.err

.PHONY: all clean
.PRECIOUS: %.obj
