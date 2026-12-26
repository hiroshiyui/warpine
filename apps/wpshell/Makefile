# SPDX-License-Identifier: GPL-3.0-or-later
# apps/wpshell/Makefile - WPSHELL.EXE, the Workplace Shell process
# (ADR-0162), built with Warpine's SDK by GCC or clang (make CC=clang) and
# linked with WPSCLS.DLL, the SDK's Workplace classes as a DLL; BUILD is
# where everything goes. Build the tools first:
# cargo build --bin lx_link --bin somidl --bin os2rc.
include ../../sdk/os2.mk

BUILD  ?= .
# The bindings of Warpine's bus services (sdk/include/wrpsvc.idl, ADR-0166).
GEN     = $(BUILD)/gen
CFLAGS  = $(OS2_CFLAGS) -std=gnu11 -Wall -Wextra -I$(GEN) -iquote .
# Its texts, those of its classes in WPSCLS.DLL, and their translations
# (ADR-0237).
$(eval $(call OS2_TRANSLATE,wpshell.rc,WPSHELL,../../texts,wpshell))
$(eval $(call OS2_TRANSLATE,$(WARPINE_SDK)/wps/wpscls.rc,WPSCLS.DLL,../../texts,wpscls))
$(OS2_TRANSLATIONS): $(WARPINE_SDK)/wps/wptexts.def
TEXTS   = texts.def ../common/texts.h

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL)),$(wildcard $(OS2_RC))),)
all:
	@echo "wpshell: skipped, lx-link, somidl or os2rc not built (cargo build --bin lx_link --bin somidl --bin os2rc)"
else
all: $(BUILD)/wpshell.exe translations
endif

# WPSCLS.DLL first: building it generates the classes' headers.
$(GEN)/wrpsvc.h $(GEN)/wrpsvc.ih $(GEN)/wrpsvc_bus.h &: $(WARPINE_SDK)/include/wrpsvc.idl $(SOMIDL)
	mkdir -p $(GEN)
	$(SOMIDL) -I $(WARPINE_SDK)/include -s h,ih,bus -o $(GEN) $<

$(BUILD)/wpshell.o: wpshell.c session.h recovery.h palette.h ../common/syscolors.h ../common/pkgversion.h $(TEXTS) $(GEN)/wrpsvc_bus.h $(GEN)/wrpsvc.ih $(OS2_WPS_DLL) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

# The Task Bar (ADR-0192).
$(BUILD)/taskbar.o: taskbar.c taskbar.h palette.h $(TEXTS) $(OS2_WPS_DLL) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

# The Color and Wallpaper Palettes (ADR-0208).
$(BUILD)/palette.o: palette.c palette.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

# The desktop's archives at its start (round eight S7).
$(BUILD)/recovery.o: recovery.c recovery.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

# Session restore (ADR-0199).
$(BUILD)/session.o: session.c session.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	$(CC) $(CFLAGS) -c $< -o $@

# The Task Bar's Warpine button picture (assets/src/brand.sh cuts it) and
# its Window List window.
$(BUILD)/wpshell.res: wpshell.rc taskbar.h palette.h $(TEXTS) brand.bmp brand_mask.bmp
	$(OS2_RC) $(OS2_RCFLAGS) $< -o $@

$(BUILD)/wpshell.exe: $(BUILD)/wpshell.o $(BUILD)/taskbar.o $(BUILD)/session.o $(BUILD)/recovery.o $(BUILD)/palette.o $(BUILD)/wpshell.res $(OS2_CRT0) $(OS2_WPS_DLL) $(OS2_LIBC)
	$(LX_LINK) --gc-sections $(OS2_CRT0) $(BUILD)/wpshell.o $(BUILD)/taskbar.o $(BUILD)/session.o $(BUILD)/recovery.o $(BUILD)/palette.o $(BUILD)/wpshell.res $(OS2_WPS_DLL) $(OS2_LIBC) -o $@

# The same program as a WE program (round eight W5, ADR-0148 addendum):
# `make we` builds $(BUILD)/we/wpshell.exe, linked with the SDK's
# Workplace classes as a WE DLL ($(OS2_WE_WPS_DLL), `make -C ../../sdk we`).
WE_CFLAGS = $(OS2_WE_CFLAGS) -std=gnu11 -Wall -Wextra -I$(GEN) -iquote .
WE_OBJS   = $(BUILD)/we/wpshell.o $(BUILD)/we/taskbar.o $(BUILD)/we/session.o $(BUILD)/we/recovery.o $(BUILD)/we/palette.o

ifeq ($(and $(wildcard $(LX_LINK)),$(wildcard $(SOMIDL)),$(wildcard $(OS2_RC))),)
we:
	@echo "wpshell: WE build skipped, lx-link, somidl or os2rc not built"
else
we: $(BUILD)/we/wpshell.exe translations
endif

$(BUILD)/we/wpshell.o: wpshell.c session.h recovery.h palette.h ../common/syscolors.h ../common/pkgversion.h $(TEXTS) $(GEN)/wrpsvc_bus.h $(GEN)/wrpsvc.ih $(OS2_WE_WPS_DLL) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/taskbar.o: taskbar.c taskbar.h palette.h $(TEXTS) $(OS2_WE_WPS_DLL) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/recovery.o: recovery.c recovery.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/palette.o: palette.c palette.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@
$(BUILD)/we/session.o: session.c session.h $(TEXTS) $(wildcard $(WARPINE_SDK)/include/*.h $(WARPINE_SDK)/include/*/*.h)
	mkdir -p $(BUILD)/we
	$(CC) $(WE_CFLAGS) -c $< -o $@

$(BUILD)/we/wpshell.exe: $(WE_OBJS) $(BUILD)/wpshell.res $(OS2_WE_CRT0) $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC)
	$(LX_LINK) --we --gc-sections $(OS2_WE_CRT0) $(WE_OBJS) $(BUILD)/wpshell.res $(OS2_WE_WPS_DLL) $(OS2_WE_LIBC) -o $@

# `make install-we`: the WE program and the WE WPSCLS.DLL in the 32-bit
# ones' places.
install-we: $(BUILD)/we/wpshell.exe translations
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/we/wpshell.exe "$(INSTALL_DIR)/WPSHELL.EXE"
	cp $(OS2_WE_WPS_DLL) "$(INSTALL_DIR)/WPSCLS.DLL"
	cp -r $(BUILD)/LANG "$(INSTALL_DIR)/"
	mkdir -p "$(SERVICES_DIR)"
	cp WPSHELL.SVC "$(SERVICES_DIR)/WPSHELL.SVC"
	mkdir -p "$(WALLPAPER_DIR)"
	cp $(WALLPAPERS) "$(WALLPAPER_DIR)/"

# `make install` (ADR-0162): C:\WARPINE\SHELL on Warpine's drive C, with
# WPSCLS.DLL beside it, and WPSHELL.SVC in C:\WARPINE\SERVICES, which
# starts it with the session showing the desktop (ADR-0190).
XDG_DATA_HOME ?= $(HOME)/.local/share
DRIVE_C       ?= $(XDG_DATA_HOME)/warpine/drive_c
INSTALL_DIR    = $(DRIVE_C)/WARPINE/SHELL
SERVICES_DIR   = $(DRIVE_C)/WARPINE/SERVICES
# The wallpapers (assets/wallpapers, CC0): the desktop's default picture,
# wallpaper-07.png, and the Wallpaper Palette's (ADR-0208).
WALLPAPER_DIR  = $(DRIVE_C)/WARPINE/WALLPAPERS
WALLPAPERS     = $(wildcard ../../assets/wallpapers/wallpaper-*.png)

install: $(BUILD)/wpshell.exe translations
	mkdir -p "$(INSTALL_DIR)"
	cp $(BUILD)/wpshell.exe "$(INSTALL_DIR)/WPSHELL.EXE"
	cp $(OS2_WPS_DLL) "$(INSTALL_DIR)/WPSCLS.DLL"
	cp -r $(BUILD)/LANG "$(INSTALL_DIR)/"
	mkdir -p "$(SERVICES_DIR)"
	cp WPSHELL.SVC "$(SERVICES_DIR)/WPSHELL.SVC"
	mkdir -p "$(WALLPAPER_DIR)"
	cp $(WALLPAPERS) "$(WALLPAPER_DIR)/"

clean:
	rm -rf *.o *.res *.exe gen we LANG

.PHONY: all clean install we install-we
