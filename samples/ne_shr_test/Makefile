# SPDX-License-Identifier: GPL-3.0-or-later
# samples/ne_shr_test/Makefile — 16-bit shared segments: a 32-bit parent
# (ne_shr_test.exe) and a 16-bit child (ne_shr_c.exe), both Open Watcom
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
ENV = WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH)

all: ne_shr_test.exe ne_shr_c.exe

ne_shr_test.exe: ne_shr_test.c
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	$(ENV) INCLUDE="$(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h" $(WATCOM_ROOT)/binl64/wcl386 -q -bt=os2 -l=os2v2 ne_shr_test.c

ne_shr_c.exe: ne_shr_child.c
	$(ENV) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h $(WATCOM_ROOT)/binl64/wcl -q -bt=os2 -l=os2 -ms ne_shr_child.c -fe=ne_shr_c.exe

clean:
	rm -f *.exe *.o *.obj *.err *.map
