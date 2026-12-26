# samples/pm_processes_test/Makefile
#
# Programs for the user to end in the process manager (ADR-0231): one that
# refuses to close, one that hangs, some with children, some without a window.
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_processes_test.exe

all: $(TARGET)

$(TARGET): pm_processes_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_processes_test.c

clean:
	rm -f *.exe *.obj *.o *.res *.err

.PHONY: all clean
