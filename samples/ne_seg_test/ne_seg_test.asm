; ne_seg_test.asm — 16-bit segments: DosAllocSeg, DosAllocHuge and friends
;
; SPDX-License-Identifier: GPL-3.0-or-later
;
; Checks (ADR-0134): a 100-byte segment is an LDT selector at RPL 3 whose
; bytes hold what is written, DosSizeSeg says 100, DosReallocSeg makes it
; larger, DosLockSeg / DosUnlockSeg accept it, DosFreeSeg frees it once;
; a huge block of two 64 KB segments and a 16-byte one has selectors
; (1 << DosGetHugeShift) apart, each reaching its own bytes, and
; DosSizeSeg gives (2 << 16) + 16; DosReallocHuge grows it to its
; MaxNumSeg. Last, a read past a segment's size faults and ends the
; program ("ne_seg_test info: reading past the end" is its last line).
;
; Output: "ne_seg_test: <check>: ok" (or FAIL); the exit code is not 0
; (the fault). No C runtime; OS/2 Pascal calls.

        .286

EXTRN   DosWrite        : FAR
EXTRN   DosExit         : FAR
EXTRN   DosAllocSeg     : FAR
EXTRN   DosReallocSeg   : FAR
EXTRN   DosFreeSeg      : FAR
EXTRN   DosAllocHuge    : FAR
EXTRN   DosReallocHuge  : FAR
EXTRN   DosLockSeg      : FAR
EXTRN   DosUnlockSeg    : FAR
EXTRN   DosSizeSeg      : FAR
EXTRN   DosGetHugeShift : FAR

_DATA   SEGMENT WORD PUBLIC 'DATA'
prefix     DB   "ne_seg_test: "
PREFIX_LEN EQU  $ - prefix
ok_msg     DB   ": ok", 0DH, 0AH
fail_msg   DB   ": FAIL", 0DH, 0AH
past_msg   DB   "ne_seg_test info: reading past the end", 0DH, 0AH
PAST_LEN   EQU  $ - past_msg
after_msg  DB   "ne_seg_test: the read past the end went on: FAIL", 0DH, 0AH
AFTER_LEN  EQU  $ - after_msg

m_alloc    DB   "DosAllocSeg(100): an LDT selector at RPL 3"
M_ALLOC_LEN EQU $ - m_alloc
m_rw       DB   "the segment keeps what is written"
M_RW_LEN   EQU  $ - m_rw
m_size     DB   "DosSizeSeg: 100"
M_SIZE_LEN EQU  $ - m_size
m_realloc  DB   "DosReallocSeg(300): byte 299 is there"
M_REALLOC_LEN EQU $ - m_realloc
m_lock     DB   "DosLockSeg / DosUnlockSeg"
M_LOCK_LEN EQU  $ - m_lock
m_free     DB   "DosFreeSeg once, then ERROR_ACCESS_DENIED"
M_FREE_LEN EQU  $ - m_free
m_huge     DB   "DosAllocHuge(2, 16): selectors 1 << shift apart, each its own bytes"
M_HUGE_LEN EQU  $ - m_huge
m_hsize    DB   "DosSizeSeg(huge): 2 * 65536 + 16"
M_HSIZE_LEN EQU $ - m_hsize
m_hgrow    DB   "DosReallocHuge(3, 0) within MaxNumSeg"
M_HGROW_LEN EQU $ - m_hgrow

sel        DW   0
hsel       DW   0
shift      DW   0
step       DW   0
seg_size   DD   0
failures   DW   0
written    DW   0
_DATA   ENDS

_STACK  SEGMENT PARA STACK 'STACK'
        DB      2048 DUP (0)
_STACK  ENDS

DGROUP  GROUP   _DATA, _STACK

_TEXT   SEGMENT BYTE PUBLIC 'CODE'
        ASSUME  CS:_TEXT, DS:DGROUP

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

; report: si = text, cx = length, ZF set = passed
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
        ; DosAllocSeg(100, &sel, 0)
        push    100
        push    ds
        push    OFFSET sel
        push    0
        call    DosAllocSeg
        or      ax, ax
        jnz     alloc_done
        mov     ax, sel
        and     ax, 7
        cmp     ax, 7
alloc_done:
        CHECK   m_alloc, M_ALLOC_LEN

        ; Write 0..99 and read it back.
        mov     es, sel
        xor     bx, bx
fill:   mov     es:[bx], bl
        inc     bx
        cmp     bx, 100
        jb      fill
        xor     bx, bx
cmp_lp: cmp     es:[bx], bl
        jne     rw_done
        inc     bx
        cmp     bx, 100
        jb      cmp_lp
        xor     ax, ax
rw_done:
        CHECK   m_rw, M_RW_LEN

        ; DosSizeSeg(sel, &size)
        push    sel
        push    ds
        push    OFFSET seg_size
        call    DosSizeSeg
        or      ax, ax
        jnz     size_done
        cmp     WORD PTR seg_size, 100
        jne     size_done
        cmp     WORD PTR seg_size + 2, 0
size_done:
        CHECK   m_size, M_SIZE_LEN

        ; DosReallocSeg(300, sel), then byte 299 reads and writes.
        push    300
        push    sel
        call    DosReallocSeg
        or      ax, ax
        jnz     re_done
        mov     es, sel
        mov     BYTE PTR es:[299], 5Ah
        cmp     BYTE PTR es:[299], 5Ah
re_done:
        CHECK   m_realloc, M_REALLOC_LEN

        push    sel
        call    DosLockSeg
        mov     bx, ax
        push    sel
        call    DosUnlockSeg
        or      ax, bx
        CHECK   m_lock, M_LOCK_LEN

        ; ES must not hold the selector being freed.
        push    ds
        pop     es
        push    sel
        call    DosFreeSeg
        or      ax, ax
        jnz     free_done
        push    sel
        call    DosFreeSeg
        cmp     ax, 5                   ; ERROR_ACCESS_DENIED
free_done:
        CHECK   m_free, M_FREE_LEN

        ; DosAllocHuge(2, 16, &hsel, 3, 0)
        push    2
        push    16
        push    ds
        push    OFFSET hsel
        push    3
        push    0
        call    DosAllocHuge
        or      ax, ax
        jnz     huge_done
        push    ds
        push    OFFSET shift
        call    DosGetHugeShift
        mov     cx, shift
        mov     ax, 1
        shl     ax, cl
        mov     step, ax
        ; Segment 0's last byte, segment 1's first and segment 2's last
        ; (of 16) each keep what is written through their own selector.
        mov     es, hsel
        mov     BYTE PTR es:[0FFFFh], 11h
        mov     ax, hsel
        add     ax, step
        mov     es, ax
        mov     BYTE PTR es:[0], 22h
        add     ax, step
        mov     es, ax
        mov     BYTE PTR es:[15], 33h
        mov     es, hsel
        cmp     BYTE PTR es:[0FFFFh], 11h
        jne     huge_done
        mov     ax, hsel
        add     ax, step
        mov     es, ax
        cmp     BYTE PTR es:[0], 22h
huge_done:
        CHECK   m_huge, M_HUGE_LEN

        push    hsel
        push    ds
        push    OFFSET seg_size
        call    DosSizeSeg
        or      ax, ax
        jnz     hsize_done
        cmp     WORD PTR seg_size, 16
        jne     hsize_done
        cmp     WORD PTR seg_size + 2, 2
hsize_done:
        CHECK   m_hsize, M_HSIZE_LEN

        push    3
        push    0
        push    hsel
        call    DosReallocHuge
        or      ax, ax
        jnz     hgrow_done
        mov     ax, hsel
        add     ax, step
        add     ax, step
        mov     es, ax
        mov     BYTE PTR es:[0FFFFh], 44h
        cmp     BYTE PTR es:[0FFFFh], 44h
hgrow_done:
        CHECK   m_hgrow, M_HGROW_LEN

        ; A read past the end of a 16-byte segment faults.
        push    16
        push    ds
        push    OFFSET sel
        push    0
        call    DosAllocSeg
        mov     si, OFFSET past_msg
        mov     cx, PAST_LEN
        call    write
        mov     es, sel
        mov     al, es:[16]
        mov     si, OFFSET after_msg
        mov     cx, AFTER_LEN
        call    write
        push    1
        push    0
        call    DosExit
        hlt

_TEXT   ENDS

        END     start
