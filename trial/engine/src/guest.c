/* Copyright 2026 iqlusion
   SPDX-License-Identifier: Apache-2.0
   The jump from the engine into compiled code. ../specs/Foreign.antt says what each function does, and nothing proves that they do it.

   `code` is SWITCH of inside/wasmc/specs/Switch.antt and then the compiled code, and `place` is laid out as inside/README.md says. */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

#define STACK 524456u
#define SPACE 0x2010000u
#define SWITCH 131
enum { HEARS, LEAVES, HOST_STACK, STACK_AT, GAS_AT, NEXT_AT, QUESTION_AT, STATUS_AT, TOP_AT, WORDS };

static int has_sse41(void) {
    uint32_t eax = 1, ebx = 0, ecx = 0, edx = 0;
    __asm__("cpuid" : "+a"(eax), "=b"(ebx), "=c"(ecx), "=d"(edx));
    return (ecx >> 19) & 1u;
}

static uint64_t go(const uint8_t *code, uint8_t *top) {
    uint32_t mode;
    __asm__("stmxcsr %0" : "=m"(mode));
    /* Rounds to nearest, keeps subnormals, and no exception traps. */
    if ((mode & 0xffc0) != 0x1f80) abort();
    if (!has_sse41()) abort();
    return ((uint64_t(*)(void *))code)(top);
}

/* The first call for a place that is all zeros */
uint64_t guest_begin(const uint8_t *code, size_t size, uint8_t *place, size_t room) {
    uint8_t *top = place + STACK;
    uint64_t *at = (uint64_t *)(top + SPACE);
    if (size <= SWITCH || room != STACK + SPACE + 8 * WORDS || (uintptr_t)top % 8) abort();
    at[HEARS] = (uint64_t)code + 43;
    at[LEAVES] = (uint64_t)code + 94;
    at[STACK_AT] = (uint64_t)top - 8;
    at[NEXT_AT] = (uint64_t)code + SWITCH;
    at[TOP_AT] = (uint64_t)top;
    return go(code, top);
}

/* Any later one. It has to be the same code and place, at the same addresses. */
uint64_t guest_resume(const uint8_t *code, size_t size, uint8_t *place, size_t room) {
    uint8_t *top = place + STACK;
    uint64_t *at = (uint64_t *)(top + SPACE);
    if (size <= SWITCH || room != STACK + SPACE + 8 * WORDS || at[TOP_AT] != (uint64_t)top || at[HEARS] != (uint64_t)code + 43
        || at[LEAVES] != (uint64_t)code + 94) abort();
    return go(code, top);
}
