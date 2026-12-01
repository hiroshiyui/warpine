# samples/ne_vio_test/Makefile — 16-bit VIO and KBD calls from a program on
# Open Watcom's 16-bit C runtime (small memory model)
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL = $(WATCOM_ROOT)/binl64/wcl
ENV = WATCOM=$(WATCOM_ROOT) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: ne_vio_test.exe

ne_vio_test.exe: ne_vio_test.c
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	$(ENV) $(WCL) -q -bt=os2 -l=os2 -ms ne_vio_test.c -fe=ne_vio_test.exe


clean:
	rm -f *.exe *.o *.obj *.err *.map
