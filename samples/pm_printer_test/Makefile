# samples/pm_printer_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386 = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

all: pm_printer_test.exe

pm_printer_test.exe: pm_printer_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_printer_test.c

# The same program as a WE one (we.mk).
we:
	$(MAKE) -f we.mk

clean:
	rm -f *.exe *.obj *.o *.err

.PHONY: all we clean
