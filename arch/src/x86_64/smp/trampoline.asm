; AP Start Trampoline.
;
; This file is the assembly code which switches AP from
; real mode to long mode.
;
; Also, all you need to notice is: we will reuse the BSP's 
; page table, GDT, ...
[bits 16]
[org 0]

_start:
	; Set up stack
	mov sp, 0x7c00
	mov bp, sp

	; Setup DS
	mov ax, 0x2000
	mov ds, ax

	; Disable interrupts
	cli

	; Disable NMI
	in al, 0x70
	or al, 0x80
	out 0x70, al
	
	; Set up CRO.PE
	mov eax, cr0
	or eax, 1		; PE=1 
	mov cr0, eax

	; Load GDT
	lgdt [gdt32_ptr]

	; Protected Mode!
	jmp dword 0x08:(protected_mode+0x20000)

[bits 32]
protected_mode:
	; Set up segment
	mov ax, 0x10
	mov ds, ax
	mov es, ax
	mov fs, ax
	mov gs, ax
	mov ss, ax

	; Now ready to enable long mode

	; Setup page table
	mov eax, 0x100000	; Reuse kernel PT
	mov cr3, eax

	; Enable CR4.PAE, PGE, OSFXSR, OSXMMEXCPT
	mov eax, cr4 
	or eax, (1 << 3) | (1 << 5) | (1 << 6) | (1 << 9) |(1 << 10)
	mov cr4, eax

	; Enable EMER.LME
	mov ecx, 0xC0000080
	rdmsr
	or eax, 1 << 8
	wrmsr

	; Set up PAT
	mov ecx, 0x277
	mov eax, 0x06 | (0x01 << 8) | (0x07 << 16) | (0x00 << 24)
	mov edx, 0x06 | (0x04 << 8) | (0x05 << 16) | (0 << 24)
	wrmsr

	; Enable CR0.PG, WP, TS and EM
	mov eax, cr0
	or eax, (1 << 1) | (1 << 4) | (1 << 5) | (1 << 31) | (1 << 16)
	mov cr0, eax

	; Load GDT
	lgdt [gdt64_ptr+0x20000]

	; Jump to long mode!
	jmp dword 0x8:(long_mode+0x20000)

[bits 64]
long_mode:
	; Set up segment
	mov ax, 0x10
	mov ds, ax
	mov es, ax
	mov gs, ax
	mov fs, ax

	; Jump to rust
	mov rax, [0x30000]
	jmp rax

; The real GDT data
gdt32:
.gdt_null:
	dq 0
.gdt_code:
	dw 0xFFFF
	dw 0 
	db 0x00
	db 0b10011010
	db 0b11001111
	db 0 
.gdt_data:
	dw 0xFFFF
	dw 0 
	db 0x00
	db 0b10010010
	db 0b11001111
	db 0 
gdt32_end:

gdt32_ptr:
	dw gdt32_end - gdt32 - 1
	dd gdt32 + 0x20000

; 64-bit GDT
gdt64:
	dq 0x0000000000000000   ; null descriptor

	; code: E | S | P | L, DPL=0
	dq 0x0020980000000000

	; data: W | S | P | L, DPL=0
	dq 0x0020920000000000

gdt64_end:

gdt64_ptr:
	dw gdt64_end - gdt64 - 1   ; limit
	dq gdt64 + 0x20000                 ; base
