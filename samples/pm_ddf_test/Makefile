# samples/pm_ddf_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
RC          = $(WATCOM_ROOT)/binl64/wrc
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_ddf_test.exe

all: $(TARGET)

$(TARGET): pm_ddf_test.c pm_ddf_test.rc pm_ddf_test.h pm_ddf_test.hlp
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_ddf_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(RC) -q -bt=os2 -i=$(WATCOM_ROOT)/h/os2 -i=$(WATCOM_ROOT)/h pm_ddf_test.rc $(TARGET)

# The help library (committed), compiled from pm_ddf_test.ipf.
help:
	WATCOM=$(WATCOM_ROOT) WIPFC=$(WATCOM_ROOT)/wipfc $(WATCOM_ROOT)/binl64/wipfc -q pm_ddf_test.ipf -o pm_ddf_test.hlp

# The same program as a WE one (we.mk).
we:
	$(MAKE) -f we.mk

clean:
	rm -f *.exe *.obj *.o *.res *.err

.PHONY: all we help clean
