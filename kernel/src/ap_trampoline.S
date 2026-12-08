// Copied into one reserved low page by paging::prepare_ap_page. All internal
// references are offsets from the copied start; only BSP-patched fields are absolute.
.section .text
.balign 16
.global ap_trampoline_start, ap_trampoline_end
.global ap_trampoline_32, ap_trampoline_64, ap_trampoline_gdt
.global ap_trampoline_gdt_base, ap_trampoline_jump32, ap_trampoline_jump64
.global ap_trampoline_params
.code16
ap_trampoline_start:
    cli
    cld
    mov ax, cs
    mov ds, ax
    mov es, ax
    movzx ebp, ax
    shl ebp, 4
    lgdt [ap_gdt_offset]
    mov eax, 0x31
    mov cr0, eax
    .byte 0x66, 0xEA
ap_trampoline_jump32:
    .long 0
    .word 8
.code32
ap_trampoline_32:
    mov ax, 24
    mov ds, ax
    mov es, ax
    mov ss, ax
    cmp dword ptr [ebp + ap_params_offset + 48], 0
    je 6f
    mov eax, 1
    cpuid
    test edx, 0x10000
    jz ap_park32
    mov eax, 0x40000031
    mov cr0, eax
    wbinvd
    mov ecx, 0x277
    mov eax, [ebp + ap_params_offset + 40]
    mov edx, [ebp + ap_params_offset + 44]
    wrmsr
    wbinvd
    mov eax, 0x31
    mov cr0, eax
6:
    mov eax, 0x6B0
    mov cr4, eax
    mov eax, [ebp + ap_params_offset]
    mov cr3, eax
    mov ecx, 0xC0000080
    mov eax, 0x100
    xor edx, edx
    wrmsr
    mov eax, 0x80000031
    mov cr0, eax
    .byte 0xEA
ap_trampoline_jump64:
    .long 0
    .word 16
ap_park32:
    cli
7:
    hlt
    jmp 7b
.code64
ap_trampoline_64:
    mov ax, 24
    mov ss, ax
    mov ds, ax
    mov es, ax
    fninit
    ldmxcsr [rbp + ap_mxcsr_offset]
    mov rax, [rbp + ap_params_offset + 32]
    mov edx, [rax + 0x20]
    shr edx, 24
    mov rsi, [rbp + ap_params_offset + 16]
    mov edi, [rbp + ap_params_offset + 8]
2:
    test edi, edi
    jz 5f
    cmp [rsi], edx
    je 3f
    add rsi, {slot_size}
    dec edi
    jmp 2b
3:
    mov eax, {pending}
    mov ecx, {starting}
    lock cmpxchg [rsi + {state}], ecx
    jne 5f
    mov rsp, [rsi + {stack}]
    and rsp, -16
    mov rdi, rsi
    mov rax, [rbp + ap_params_offset + 24]
    xor ebp, ebp
    call rax
5:
    cli
4:
    hlt
    jmp 4b
.balign 8
ap_trampoline_gdt:
    .quad 0
    .quad 0x00CF9A000000FFFF
    .quad 0x00209A0000000000
    .quad 0x00CF92000000FFFF
ap_trampoline_gdt_pointer:
    .word 31
ap_trampoline_gdt_base:
    .long 0
.balign 8
ap_trampoline_mxcsr:
    .long 0x1F80
.balign 8
ap_trampoline_params:
    .quad 0, 0, 0, 0, 0, 0, 0
ap_trampoline_end:
.set ap_gdt_offset, ap_trampoline_gdt_pointer - ap_trampoline_start
.set ap_params_offset, ap_trampoline_params - ap_trampoline_start
.set ap_mxcsr_offset, ap_trampoline_mxcsr - ap_trampoline_start
.code64
