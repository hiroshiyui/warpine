# SPDX-License-Identifier: GPL-3.0-or-later
# samples/gl_glu_test/Makefile - GLU's calls into the program (ADR-0217), a 32-bit program
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386 = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE = $(WATCOM_ROOT)/h/os2;$(WATCOM_ROOT)/h

all: gl_glu_test.exe

gl_glu_test.exe: gl_glu_test.c
	INCLUDE="$(INCLUDE)" WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -bt=os2 -l=os2v2_pm gl_glu_test.c opengl.lib

clean:
	rm -f *.exe *.obj *.err
