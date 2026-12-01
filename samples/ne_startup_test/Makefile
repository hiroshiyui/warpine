# samples/ne_startup_test/Makefile — what a 16-bit OS/2 program gets at its start
#
# Builds a minimal NE executable from pure assembly (ne_startup_test.asm),
# bypassing the Watcom C runtime entirely.  This avoids LDT-selector
# setup done by the CRT that our GDT-tile model cannot satisfy.
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WASM = $(WATCOM_ROOT)/binl64/wasm
WLINK = $(WATCOM_ROOT)/binl64/wlink

all: ne_startup_test.exe

ne_startup_test.o: ne_startup_test.asm
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	WATCOM=$(WATCOM_ROOT) $(WASM) -q -ms ne_startup_test.asm

ne_startup_test.exe: ne_startup_test.o ne_startup_test.lnk
	WATCOM=$(WATCOM_ROOT) $(WLINK) @ne_startup_test.lnk

clean:
	rm -f *.exe *.o *.obj *.err *.map
