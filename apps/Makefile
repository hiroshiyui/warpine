# SPDX-License-Identifier: GPL-3.0-or-later
# apps/Makefile - Warpine's own applications (ADR-0148, ADR-0150), built with the
# SDK by GCC (or `make CC=clang`). Build the tools first:
# cargo build --bin lx_link --bin os2rc.
APPS = textedit ping hostname host find sort more wpshell

all:
	@for a in $(APPS); do $(MAKE) -C $$a || exit 1; done

# Onto Warpine's drive C (ADR-0150): C:\WARPINE\APPS\<NAME>; DRIVE_C=...
# names another.
install:
	@for a in $(APPS); do $(MAKE) -C $$a install || exit 1; done

clean:
	@for a in $(APPS); do $(MAKE) -C $$a clean; done

.PHONY: all clean install
