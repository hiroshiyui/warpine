/* SPDX-License-Identifier: GPL-3.0-or-later */
/* rexxwps.cmd - REXXUTIL's Workplace Shell functions in the built-in
   CMD.EXE (ADR-0084 addendum): objects created, changed and destroyed,
   classes registered and listed; then, with the Workplace Shell installed
   in C:\WARPINE\SHELL and none running, SysOpenObject starts one, which
   moves, copies and shadows an object. Each check writes "ok: name" or
   "FAIL: name", then "rexxwps: done <passed>/<total>". */
'@echo off'
passed = 0; total = 0

/* Objects on the records (no shell runs yet) */
setup = 'EXENAME=C:\TEA.EXE;OBJECTID=<RX_TEA>'
call check "create", SysCreateObject('WPProgram', 'Tea timer', '<WP_DESKTOP>', setup) = 1
call check "create fails when it exists", SysCreateObject('WPProgram', 'Tea timer', '<WP_DESKTOP>', setup) = 0
call check "create updates", SysCreateObject('WPProgram', 'Tea timer', '<WP_DESKTOP>', setup, 'Update') = 1
call check "set object data", SysSetObjectData('<RX_TEA>', 'TITLE=Tea') = 1
call check "set data of no object", SysSetObjectData('<RX_NONE>', 'TITLE=x') = 0

/* Classes */
call check "register a class", SysRegisterObjectClass('RxClass', 'RXDLL') = 1
call SysQueryClassList 'list.'
found = 0
do k = 1 to list.0
  if list.k = 'RxClass RXDLL' then found = 1
end
call check "class list", found & list.1 = 'WPObject PMWP'
call check "deregister", SysDeregisterObjectClass('RxClass') = 1 & SysDeregisterObjectClass('RxClass') = 0

/* Through the shell, started on demand */
call SysMkDir 'C:\RXBOX'
call SysMkDir 'C:\RXCOPY'
call check "open starts the shell", SysOpenObject('C:\RXBOX', 'ICON', 'FALSE') = 1
call check "move", SysMoveObject('<RX_TEA>', 'C:\RXBOX') = 1
call check "copy", SysCopyObject('<RX_TEA>', 'C:\RXCOPY') = 1
call check "shadow", SysCreateShadow('<RX_TEA>', 'C:\RXCOPY') = 1
call check "move into no folder", SysMoveObject('<RX_TEA>', 'C:\NOWHERE') = 0
call check "destroy", SysDestroyObject('<RX_TEA>') = 1 & SysDestroyObject('<RX_TEA>') = 0

say 'rexxwps: done' passed'/'total
exit total - passed

check: procedure expose passed total
  parse arg what, good
  total = total + 1
  if good then do; passed = passed + 1; say "ok:" what; end
  else say "FAIL:" what
  return
