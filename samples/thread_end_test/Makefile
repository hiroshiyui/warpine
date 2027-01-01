# samples/thread_end_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
WLINK       = $(WATCOM_ROOT)/binl64/wlink
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h
WCLENV      = INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: thread_end_test.exe

thread_end_test.exe: thread_end_test.c Makefile
	$(WCLENV) $(WCL386) -q -bt=os2 -c thread_end_test.c
	$(WCLENV) $(WLINK) option quiet system os2v2 file thread_end_test.o name $@ \
		import WrpAtThreadEnd WARPINE.67

# The same program as a WE one (we.mk).
we:
	$(MAKE) -f we.mk

clean:
	rm -f *.exe *.obj *.o *.err

.PHONY: all we clean
