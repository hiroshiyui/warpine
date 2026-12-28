# samples/missing_call_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
WLINK       = $(WATCOM_ROOT)/binl64/wlink
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h
WCLENV      = INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: missing_call_test.exe

missing_call_test.exe: missing_call_test.c Makefile
	$(WCLENV) $(WCL386) -q -bt=os2 -c missing_call_test.c
	$(WCLENV) $(WLINK) option quiet system os2v2 file missing_call_test.o name $@ \
		import MissingCall DOSCALLS.114, GoneByOrdinal NOWHERE.7, GoneByName NOWHERE.GoneByName

clean:
	rm -f *.exe *.obj *.o *.err
	rm -rf we
