; ne32dll.asm — a 32-bit (LX) DLL that 16-bit programs call (ne_lx_test,
; ADR-0138), written by hand: no compiler at hand makes one. Its exports
; are 16-bit entry points (ENTRY16) in a 16-bit object; each switches to
; 32-bit code and back, as OS/2 2.x DLLs with 16-bit entry points do:
;  - the 16-bit stack's flat address is its selector's tile base plus SP
;    (OS/2's tiling: (selector >> 3) << 16);
;  - the flat code and data selectors come from 16:32 pointers the loader
;    fixes up;
;  - the 32-bit routine runs on the same stack, flat, and returns through
;    a 16:32 pointer into the 16-bit object.
; Exports (far Pascal, for 16-bit callers):
;   ADD32(a, b)          a + b, computed in 32-bit code
;   GREET32(buf)         copies "hello from 32-bit" to the 16:16 buffer
;   SYSVER32()           QSV_VERSION_MAJOR from the 32-bit DosQuerySysInfo
;   INITED32()           1 once the DLL's 32-bit initialization ran

.386p

        extrn   DosQuerySysInfo:near    ; DOSCALLS.348 (ne32dll.lnk)

QSV_VERSION_MAJOR equ 11

DGROUP  group   DATA32

DATA32  segment use32 dword public 'DATA'
greeting   db  "hello from 32-bit", 0
GREETING_LEN equ $ - greeting
inited     dd  0
sysinfo    dd  0
to_back16  df  back16           ; 16:32 into the 16-bit object
DATA32  ends

CODE32  segment use32 dword public 'CODE'
        assume  cs:CODE32, ds:DGROUP

; The 32-bit side of every call: EDI the routine; back to 16-bit after.
call32: call    edi
        jmp     fword ptr [to_back16]

do_add:  movsx   eax, bx
        movsx   ecx, cx
        add     eax, ecx
        ret

; EBX the buffer's flat address.
do_greet:
        mov     esi, offset greeting
        mov     edi, ebx
        mov     ecx, GREETING_LEN
        cld
        rep     movsb
        mov     eax, GREETING_LEN - 1
        ret

; DosQuerySysInfo(QSV_VERSION_MAJOR, QSV_VERSION_MAJOR, &sysinfo, 4)
do_sysver:
        push    4
        push    offset sysinfo
        push    QSV_VERSION_MAJOR
        push    QSV_VERSION_MAJOR
        call    DosQuerySysInfo
        add     esp, 16
        test    eax, eax
        jnz     sysver_failed
        mov     eax, sysinfo
        ret
sysver_failed:
        xor     eax, eax
        ret

do_inited:
        mov     eax, inited
        ret

; The DLL's initialization / termination: _DLL_InitTerm(hmod, flag), its
; result 1 (the DLL may load).
initterm:
        mov     eax, [esp + 8]
        test    eax, eax
        jnz     initterm_done
        mov     inited, 1
initterm_done:
        mov     eax, 1
        ret
CODE32  ends

CODE16  segment use16 word public 'CODE'
        assume  cs:CODE16

to_call32  df  call32           ; 16:32: the flat code selector
flat_data  df  greeting         ; 16:32: its selector is the flat data one
p_add32    dd  offset do_add            ; 32-bit offsets of the routines
p_greet32  dd  offset do_greet
p_sysver32 dd  offset do_sysver
p_inited32 dd  offset do_inited

; Switch to 32-bit: EDI the routine; BX, CX, EBX its arguments. The
; 16-bit SS is kept on the stack; its flat address goes to ESP.
to32:   push    ss
        mov     ax, ss
        shr     ax, 3
        movzx   eax, ax
        shl     eax, 16
        movzx   edx, sp
        add     eax, edx
        mov     dx, word ptr cs:flat_data + 4
        mov     ss, dx
        mov     esp, eax
        mov     ds, dx
        mov     es, dx
        jmp     fword ptr cs:to_call32
; Back from 32-bit, the stack still flat: the 16-bit SS again (SP is the
; low word of ESP: the tile base is a multiple of 64 KB).
back16: pop     dx
        mov     ss, dx
        ret

        public  ADD32, GREET32, SYSVER32, INITED32

; ADD32(int a, int b): Pascal, b at [bp+6], a at [bp+8].
ADD32   proc    far
        push    bp
        mov     bp, sp
        push    ds
        push    es
        push    si
        push    di
        mov     bx, [bp + 8]
        mov     cx, [bp + 6]
        mov     edi, cs:p_add32
        call    to32
        pop     di
        pop     si
        pop     es
        pop     ds
        pop     bp
        ret     4
ADD32   endp

; GREET32(char far *buf): its flat address in EBX.
GREET32 proc    far
        push    bp
        mov     bp, sp
        push    ds
        push    es
        push    si
        push    di
        mov     ax, [bp + 8]            ; selector
        shr     ax, 3
        movzx   ebx, ax
        shl     ebx, 16
        movzx   eax, word ptr [bp + 6]  ; offset
        add     ebx, eax
        mov     edi, cs:p_greet32
        call    to32
        pop     di
        pop     si
        pop     es
        pop     ds
        pop     bp
        ret     4
GREET32 endp

SYSVER32 proc   far
        push    bp
        mov     bp, sp
        push    ds
        push    es
        push    si
        push    di
        mov     edi, cs:p_sysver32
        call    to32
        pop     di
        pop     si
        pop     es
        pop     ds
        pop     bp
        ret
SYSVER32 endp

INITED32 proc   far
        push    bp
        mov     bp, sp
        push    ds
        push    es
        push    si
        push    di
        mov     edi, cs:p_inited32
        call    to32
        pop     di
        pop     si
        pop     es
        pop     ds
        pop     bp
        ret
INITED32 endp
CODE16  ends

        end     initterm
