# SPDX-License-Identifier: GPL-3.0-or-later
# apps/Makefile - Warpine's own applications (ADR-0148), built with the
# SDK by GCC (or `make CC=clang`). Build the tools first:
# cargo build --bin lx_link --bin os2rc.
APPS = textedit

all:
	@for a in $(APPS); do $(MAKE) -C $$a || exit 1; done

clean:
	@for a in $(APPS); do $(MAKE) -C $$a clean; done

.PHONY: all clean
