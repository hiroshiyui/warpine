# samples/ne_crt_test/Makefile — a 16-bit program on Open Watcom's 16-bit C
# runtime, small and large memory models (ADR-0134)
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL = $(WATCOM_ROOT)/binl64/wcl
ENV = WATCOM=$(WATCOM_ROOT) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: ne_crt_test.exe ne_crt_test_l.exe

ne_crt_test.exe: ne_crt_test.c
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	$(ENV) $(WCL) -q -bt=os2 -l=os2 -ms ne_crt_test.c -fe=ne_crt_test.exe

ne_crt_test_l.exe: ne_crt_test.c
	$(ENV) $(WCL) -q -bt=os2 -l=os2 -ml ne_crt_test.c -fo=ne_crt_test_l.obj -fe=ne_crt_test_l.exe

clean:
	rm -f *.exe *.o *.obj *.err *.map
