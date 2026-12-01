# samples/ne_dll_test/Makefile — 16-bit DLLs of the program's own (OS/2 1.x NE DLLs) on
# Open Watcom's 16-bit C runtime: NEDLL16 imported, NEDYN16 loaded with DosLoadModule, NEREG16's
# replacement routines for registered VIO / KBD / MOU subsystems, from 16-bit and (reg32_test)
# 32-bit programs
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
include ../bsesub32.mk
BIN = $(WATCOM_ROOT)/binl64
ENV = WATCOM=$(WATCOM_ROOT) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h PATH=$(BIN):$(PATH)

all: ne_dll_test.exe nedll16.dll nedyn16.dll nereg16.dll reg32_test.exe

check_watcom:
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi

# DLL code: large model, SS is not DGROUP (-zu), DS kept (-zdp).
DLLFLAGS = -q -bt=os2 -ml -zu -zdp -s

nedll16.dll: nedll16.c nedll16.lnk | check_watcom
	$(ENV) $(BIN)/wcc $(DLLFLAGS) -bd nedll16.c -fo=nedll16.o
	$(ENV) $(BIN)/wlink @nedll16.lnk op q

# No C runtime (no -bd, -zl): its own initialization routine.
nedyn16.dll: nedyn16.c nedyn16.lnk | check_watcom
	$(ENV) $(BIN)/wcc $(DLLFLAGS) -zl nedyn16.c -fo=nedyn16.o
	$(ENV) $(BIN)/wlink @nedyn16.lnk op q

# Replacement routines for registered subsystems (ADR-0137): no C runtime.
nereg16.dll: nereg16.c nereg16.lnk | check_watcom
	$(ENV) $(BIN)/wcc $(DLLFLAGS) -zl nereg16.c -fo=nereg16.o
	$(ENV) $(BIN)/wlink @nereg16.lnk op q

nedll16.lib: nedll16.dll
	$(ENV) $(BIN)/wlib -q -n nedll16.lib +nedll16.dll

ne_dll_test.exe: ne_dll_test.c nedll16.lib | check_watcom
	$(ENV) $(BIN)/wcl -q -bt=os2 -l=os2 -ms ne_dll_test.c nedll16.lib -fe=ne_dll_test.exe

# A 32-bit program registering NEREG16's routines (ADR-0137 addendum),
# against bsesub32.mk's bsesub.h (direct 32-bit imports).
reg32_test.exe: reg32_test.c $(BSESUB32_H) | check_watcom
	INCLUDE=$(BSESUB32_DIR):$(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h WATCOM=$(WATCOM_ROOT) PATH=$(BIN):$(PATH) \
	$(BIN)/wcl386 -q -bt=os2 -l=os2v2 reg32_test.c

clean:
	rm -rf build-bsesub32
	rm -f *.exe *.dll *.lib *.o *.obj *.err *.map

.PHONY: all clean check_watcom
