# samples/pm_mle_scroll_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

TARGET = pm_mle_scroll_test.exe

all: $(TARGET)

$(TARGET): pm_mle_scroll_test.c pm_mle_scroll_test.h pm_mle_scroll_test.rc udhr.txt
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm pm_mle_scroll_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WATCOM_ROOT)/binl64/wrc -q -bt=os2 -i=$(WATCOM_ROOT)/h/os2 -i=$(WATCOM_ROOT)/h pm_mle_scroll_test.rc $(TARGET)

clean:
	rm -f *.exe *.obj *.o *.res *.err
