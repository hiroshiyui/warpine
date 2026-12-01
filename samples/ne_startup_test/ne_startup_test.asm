; ne_startup_test.asm — what a 16-bit OS/2 program gets at its start
;
; SPDX-License-Identifier: GPL-3.0-or-later
;
; OS/2 1.x starts a program with AX = its environment segment's selector
; and BX = the command line's offset in it (Open Watcom's 16-bit startup
; reads them so). This program checks:
;   - AX, CS and DS being LDT tile selectors at RPL 3 (OS/2's tiling,
;     ADR-0134);
;   - AX and BX against DosGetEnv and the LINFOSEG of DosGetInfoSeg;
;   - the environment starting at offset 0 of its segment (a NAME=VALUE
;     string there) and the command line following a NUL;
;   - DosGetPID (the LINFOSEG's ids, thread 1), DosGetVersion (major 20 in
;     the high byte), DosGetHugeShift (3) and DosGetMachineMode (1, OS/2).
;
; Output: "ne_startup_test: <check>: ok" (or FAIL) per check, then
; "ne_startup_test: done"; the exit code is the number of failures.
; No C runtime (see ne_hello.asm); OS/2 Pascal calls.

        .286

EXTRN   DosWrite          : FAR
EXTRN   DosExit           : FAR
EXTRN   DosGetEnv         : FAR
EXTRN   DosGetPID         : FAR
EXTRN   DosGetInfoSeg     : FAR
EXTRN   DosGetVersion     : FAR
EXTRN   DosGetHugeShift   : FAR
EXTRN   DosGetMachineMode : FAR

LIS_PID     EQU 0       ; LINFOSEG pidCurrent
LIS_PPID    EQU 2       ; pidParent
LIS_ENV     EQU 16      ; selEnvironment
LIS_CMD     EQU 18      ; offCmdLine

_DATA   SEGMENT WORD PUBLIC 'DATA'
prefix     DB   "ne_startup_test: "
PREFIX_LEN EQU  $ - prefix
ok_msg     DB   ": ok", 0DH, 0AH
fail_msg   DB   ": FAIL", 0DH, 0AH
done_msg   DB   "ne_startup_test: done", 0DH, 0AH
DONE_LEN   EQU  $ - done_msg

m_ax       DB   "AX holds a selector"
M_AX_LEN   EQU  $ - m_ax
m_ldt      DB   "AX, CS and DS are LDT selectors at RPL 3"
M_LDT_LEN  EQU  $ - m_ldt
m_getenv   DB   "DosGetEnv -> NO_ERROR"
M_GETENV_LEN EQU $ - m_getenv
m_same     DB   "DosGetEnv gives AX and BX"
M_SAME_LEN EQU  $ - m_same
m_env0     DB   "the environment starts at offset 0"
M_ENV0_LEN EQU  $ - m_env0
m_cmd      DB   "the command line follows a NUL"
M_CMD_LEN  EQU  $ - m_cmd
m_pid      DB   "DosGetPID: thread 1, the LINFOSEG's ids"
M_PID_LEN  EQU  $ - m_pid
m_lis      DB   "the LINFOSEG has AX and BX"
M_LIS_LEN  EQU  $ - m_lis
m_ver      DB   "DosGetVersion: major 20"
M_VER_LEN  EQU  $ - m_ver
m_huge     DB   "DosGetHugeShift: 3"
M_HUGE_LEN EQU  $ - m_huge
m_mode     DB   "DosGetMachineMode: OS/2 mode"
M_MODE_LEN EQU  $ - m_mode

env_sel    DW   0
cmd_off    DW   0
got_sel    DW   0
got_off    DW   0
pidinfo    DW   3 DUP (0)
gsel       DW   0
lsel       DW   0
version    DW   0
shift      DW   0
mode       DB   0FFH
           DB   0
failures   DW   0
written    DW   0
_DATA   ENDS

_STACK  SEGMENT PARA STACK 'STACK'
        DB      2048 DUP (0)
_STACK  ENDS

DGROUP  GROUP   _DATA, _STACK

_TEXT   SEGMENT BYTE PUBLIC 'CODE'
        ASSUME  CS:_TEXT, DS:DGROUP

; write(ds:si, cx)
write   PROC NEAR
        push    1
        push    ds
        push    si
        push    cx
        push    ds
        push    OFFSET written
        call    DosWrite
        ret
write   ENDP

; report: si = the check's text, cx = its length, ZF set = passed
report  PROC NEAR
        pushf
        push    si
        push    cx
        mov     si, OFFSET prefix
        mov     cx, PREFIX_LEN
        call    write
        pop     cx
        pop     si
        call    write
        popf
        jz      passed
        inc     failures
        mov     si, OFFSET fail_msg
        mov     cx, 8
        call    write
        ret
passed:
        mov     si, OFFSET ok_msg
        mov     cx, 6
        call    write
        ret
report  ENDP

CHECK   MACRO   msg, len
        mov     si, OFFSET msg
        mov     cx, len
        call    report
        ENDM

start:
        mov     env_sel, ax
        mov     cmd_off, bx

        cmp     env_sel, 0
        je      ax_zero
        xor     ax, ax                  ; ZF = 1: passed
        jmp     short ax_done
ax_zero:
        or      ax, 1                   ; ZF = 0
ax_done:
        CHECK   m_ax, M_AX_LEN

        ; TI = 1 and RPL = 3: the low three bits are 7.
        mov     ax, env_sel
        and     ax, 7
        cmp     ax, 7
        jne     ldt_done
        mov     ax, cs
        and     ax, 7
        cmp     ax, 7
        jne     ldt_done
        mov     ax, ds
        and     ax, 7
        cmp     ax, 7
ldt_done:
        CHECK   m_ldt, M_LDT_LEN

        push    ds
        push    OFFSET got_sel
        push    ds
        push    OFFSET got_off
        call    DosGetEnv
        or      ax, ax
        CHECK   m_getenv, M_GETENV_LEN
        mov     ax, got_sel
        cmp     ax, env_sel
        jne     same_done
        mov     ax, got_off
        cmp     ax, cmd_off
same_done:
        CHECK   m_same, M_SAME_LEN

        ; The first string of the environment, from offset 0, has an '='.
        mov     ax, env_sel
        or      ax, ax
        jz      env_bad
        mov     es, ax
        xor     di, di
env_scan:
        mov     al, es:[di]
        or      al, al
        jz      env_bad
        cmp     al, '='
        je      env_good
        inc     di
        cmp     di, 512
        jb      env_scan
env_bad:
        or      ax, 1
        jmp     short env_done
env_good:
        xor     ax, ax
env_done:
        CHECK   m_env0, M_ENV0_LEN

        ; ES:[BX - 1] is the NUL after the program's path; ES:[BX] is not.
        mov     ax, env_sel
        or      ax, ax
        jz      cmd_bad
        mov     es, ax
        mov     bx, cmd_off
        or      bx, bx
        jz      cmd_bad
        cmp     BYTE PTR es:[bx - 1], 0
        jne     cmd_bad
        cmp     BYTE PTR es:[bx], 0
        je      cmd_bad
        xor     ax, ax
        jmp     short cmd_done
cmd_bad:
        or      ax, 1
cmd_done:
        CHECK   m_cmd, M_CMD_LEN

        push    ds
        push    OFFSET gsel
        push    ds
        push    OFFSET lsel
        call    DosGetInfoSeg
        push    ds
        push    OFFSET pidinfo
        call    DosGetPID
        or      ax, ax
        jnz     pid_done
        mov     es, lsel
        mov     ax, pidinfo
        cmp     ax, es:[LIS_PID]
        jne     pid_done
        mov     ax, pidinfo + 4
        cmp     ax, es:[LIS_PPID]
        jne     pid_done
        cmp     WORD PTR pidinfo + 2, 1
pid_done:
        CHECK   m_pid, M_PID_LEN

        mov     es, lsel
        mov     ax, es:[LIS_ENV]
        cmp     ax, env_sel
        jne     lis_done
        mov     ax, es:[LIS_CMD]
        cmp     ax, cmd_off
lis_done:
        CHECK   m_lis, M_LIS_LEN

        push    ds
        push    OFFSET version
        call    DosGetVersion
        or      ax, ax
        jnz     ver_done
        cmp     BYTE PTR version + 1, 20
ver_done:
        CHECK   m_ver, M_VER_LEN

        push    ds
        push    OFFSET shift
        call    DosGetHugeShift
        or      ax, ax
        jnz     huge_done
        cmp     shift, 3
huge_done:
        CHECK   m_huge, M_HUGE_LEN

        push    ds
        push    OFFSET mode
        call    DosGetMachineMode
        or      ax, ax
        jnz     mode_done
        cmp     mode, 1
mode_done:
        CHECK   m_mode, M_MODE_LEN

        mov     si, OFFSET done_msg
        mov     cx, DONE_LEN
        call    write
        push    1                       ; EXIT_PROCESS
        push    failures
        call    DosExit
        hlt

_TEXT   ENDS

        END     start
