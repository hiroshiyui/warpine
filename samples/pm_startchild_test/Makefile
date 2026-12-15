# samples/pm_startchild_test/Makefile
#
# WinStartApp's pszIcon on the started program's first frame, and
# SAF_STARTCHILDAPP programs ending with their starter (round seven P6).
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_startchild_test.exe

all: $(TARGET)

$(TARGET): pm_startchild_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_startchild_test.c

clean:
	rm -f *.exe *.obj *.o *.res *.err

.PHONY: all clean
