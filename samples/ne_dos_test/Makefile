# samples/ne_dos_test/Makefile — 16-bit DOSCALLS (processes, time, errors …) from a program on
# Open Watcom's 16-bit C runtime (small memory model)
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL = $(WATCOM_ROOT)/binl64/wcl
ENV = WATCOM=$(WATCOM_ROOT) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: ne_dos_test.exe

ne_dos_test.exe: ne_dos_test.c ne_dos_test.rc
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	$(ENV) $(WCL) -q -bt=os2 -l=os2 -ms ne_dos_test.c -fe=ne_dos_test.exe
	$(ENV) $(WATCOM_ROOT)/binl64/wrc -q -bt=os2 -r ne_dos_test.rc -fo=ne_dos_test.res
	$(ENV) $(WATCOM_ROOT)/binl64/wrc -q -bt=os2 ne_dos_test.res ne_dos_test.exe


clean:
	rm -f *.exe *.o *.obj *.err *.map *.res
