# samples/pm_sendnest_test/Makefile
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386 = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

all: pm_sendnest_test.exe

# A stack of 1 MB: the nested sends' frames on the guest's own stack must
# not be what stops them.
pm_sendnest_test.exe: pm_sendnest_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm -k1048576 pm_sendnest_test.c

clean:
	rm -f *.exe *.obj *.o *.err
