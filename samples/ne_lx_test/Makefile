# samples/ne_lx_test/Makefile — a 16-bit program (Open Watcom's 16-bit C runtime, small model)
# calling a 32-bit DLL with 16-bit entry points, written in assembly (ADR-0138)
WATCOM_ROOT = $(CURDIR)/../../vendor/watcom
BIN = $(WATCOM_ROOT)/binl64
ENV = WATCOM=$(WATCOM_ROOT) INCLUDE=$(WATCOM_ROOT)/h/os21x:$(WATCOM_ROOT)/h PATH=$(BIN):$(PATH)

all: ne_lx_test.exe ne32dll.dll ne32dyn.dll

check_watcom:
	@if [ ! -d "$(WATCOM_ROOT)" ]; then \
		echo "Error: Open Watcom not found. Please run ../../vendor/setup_watcom.sh first."; \
		exit 1; \
	fi

ne32dll.o: ne32dll.asm | check_watcom
	$(ENV) $(BIN)/wasm -q ne32dll.asm -fo=ne32dll.o

# One object, two DLLs: NE32DYN is loaded only at run time.
%.dll: ne32dll.o %.lnk
	$(ENV) $(BIN)/wlink @$*.lnk op q

ne32dll.lib: ne32dll.dll
	$(ENV) $(BIN)/wlib -q -n ne32dll.lib +ne32dll.dll

ne_lx_test.exe: ne_lx_test.c ne32dll.lib | check_watcom
	$(ENV) $(BIN)/wcl -q -bt=os2 -l=os2 -ms ne_lx_test.c ne32dll.lib -fe=ne_lx_test.exe

clean:
	rm -f *.exe *.dll *.lib *.o *.obj *.err *.map

.PHONY: all clean check_watcom
