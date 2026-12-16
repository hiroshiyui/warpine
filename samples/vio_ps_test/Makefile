# samples/vio_ps_test/Makefile — advanced VIO: presentation spaces in a window
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
include ../bsesub32.mk
WCL386 = $(WATCOM_ROOT)/binl64/wcl386
# bsesub32.mk's bsesub.h, and pmavio.h the same way: the Vio* calls
# _Pascal instead of APIENTRY16, direct 32-bit imports.
PMAVIO32_H = $(BSESUB32_DIR)/pmavio.h
INCLUDE = $(BSESUB32_DIR):$(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h

all: vio_ps_test.exe

$(PMAVIO32_H): $(WATCOM_ROOT)/h/os2/pmavio.h $(BSESUB32_H)
	sed 's/APIENTRY16/_Pascal/' $< > $@

vio_ps_test.exe: vio_ps_test.c $(BSESUB32_H) $(PMAVIO32_H)
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	INCLUDE=$(INCLUDE) WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm vio_ps_test.c

clean:
	rm -rf build-bsesub32
	rm -f *.exe *.obj *.err
