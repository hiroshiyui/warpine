# samples/pm_dlgres_test/Makefile
#
# A dialog's SS_BITMAP control takes its picture from the dialog's module:
# pm_dlgres_test.exe and DLGRES.DLL hold the same dialog and each a bitmap
# of the same id (round seven P5).
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
RC          = $(WATCOM_ROOT)/binl64/wrc
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_dlgres_test.exe
DLL    = dlgres.dll

all: $(TARGET) $(DLL)

$(TARGET): pm_dlgres_test.c pm_dlgres_test.rc pm_dlgres_test.h exebmp.bmp
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_dlgres_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(RC) -q -bt=os2 -i=$(WATCOM_ROOT)/h/os2 -i=$(WATCOM_ROOT)/h pm_dlgres_test.rc $(TARGET)

$(DLL): dlgres.c dlgres.rc pm_dlgres_test.h dllbmp.bmp
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bd -bt=os2 -l=os2v2_dll dlgres.c -fe=$(DLL)
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(RC) -q -bt=os2 -i=$(WATCOM_ROOT)/h/os2 -i=$(WATCOM_ROOT)/h dlgres.rc $(DLL)

clean:
	rm -f *.exe *.dll *.obj *.o *.res *.err

.PHONY: all clean
