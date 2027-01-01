# SPDX-License-Identifier: GPL-3.0-or-later
# samples/dll_circle_test/pairs.mk - what makes pair.c each of the DLLs, for
# the Makefile and we.mk. (../build_sdk.sh has the same lines.)
DLLS = paira pairb bada badb

DEFS_paira = NUMBER=PairaNumber ASKS=PairaAsks VALUE=1 PARTNER=PairbNumber
DEFS_pairb = NUMBER=PairbNumber ASKS=PairbAsks VALUE=2 PARTNER=PairaNumber
DEFS_bada  = NUMBER=BadaNumber ASKS=BadaAsks VALUE=1 PARTNER=BadbNumber FAILS
DEFS_badb  = NUMBER=BadbNumber ASKS=BadbAsks VALUE=2 PARTNER=BadaNumber

EXPORTS_paira = PairaNumber.1,PairaAsks.2
EXPORTS_pairb = PairbNumber.1,PairbAsks.2
EXPORTS_bada  = BadaNumber.1,BadaAsks.2
EXPORTS_badb  = BadbNumber.1,BadbAsks.2

IMPORT_paira = PairbNumber PAIRB.1
IMPORT_pairb = PairaNumber PAIRA.1
IMPORT_bada  = BadbNumber BADB.1
IMPORT_badb  = BadaNumber BADA.1

comma := ,
