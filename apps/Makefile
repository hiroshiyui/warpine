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

# The applications built as packages too (ADR-0165, step 8; build the
# packaging utility first: cargo build --bin wap). `make package` packs
# each; `make install-package` drops each into C:\WARPINE\APPS. The
# command-line tools stay plain programs on the PATH: CMD.EXE does not
# start a package by name.
PACKAGES = textedit

package:
	@for a in $(PACKAGES); do $(MAKE) -C $$a package || exit 1; done

install-package:
	@for a in $(PACKAGES); do $(MAKE) -C $$a install-package || exit 1; done

clean:
	@for a in $(APPS); do $(MAKE) -C $$a clean; done

.PHONY: all clean install package install-package
