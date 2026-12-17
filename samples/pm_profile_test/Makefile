# samples/pm_profile_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_profile_test.exe

all: $(TARGET)

$(TARGET): pm_profile_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_profile_test.c

# The same program as a WE one (we.mk, round nine follow-ups).
we:
	$(MAKE) -f we.mk

clean:
	rm -f *.exe *.obj *.o *.res *.err

.PHONY: all we clean
