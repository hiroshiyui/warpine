# samples/etc_files_test/Makefile — TCP/IP database files in %ETC%
# -za99: the sample declares variables after statements (C99).
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
WCL386      = $(WATCOM_ROOT)/binl64/wcl386
INCLUDE     = $(WATCOM_ROOT)/h/os2:$(WATCOM_ROOT)/h

all: etc_files_test.exe

etc_files_test.exe: etc_files_test.c
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi
	INCLUDE=$(INCLUDE) WATCOM=$(WATCOM_ROOT) PATH=$(WATCOM_ROOT)/binl64:$(PATH) \
	$(WCL386) -q -za99 -bt=os2 -l=os2v2 etc_files_test.c

clean:
	rm -f *.exe *.obj *.err
