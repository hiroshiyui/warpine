# samples/socket44_test/Makefile
# Open Watcom's own OS/2 TCP/IP headers (BSD 4.4 layouts, ADR-0181).
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h

all: socket44_test.exe

socket44_test.exe: socket44_test.c
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	INCLUDE=$(INCLUDE) WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -za99 -bt=os2 -l=os2v2 socket44_test.c $(WATCOM_ROOT)/lib386/os2/tcpip32.lib

clean:
	rm -f *.exe *.obj *.err
