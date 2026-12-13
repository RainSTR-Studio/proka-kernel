; AP Start Trampoline.
;
; This file is the assembly code which switches AP from
; real mode to long mode.
;
; Also, all you need to notice is: we will reuse the BSP's 
; page table, GDT, ...
[bits 16]

_start:
	; Set up stack
	mov sp, 0x7c00
	mov bp, sp

	jmp $
