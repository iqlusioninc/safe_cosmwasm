/* Copyright 2026 iqlusion
   SPDX-License-Identifier: Apache-2.0
   Tests ../src/guest.c, which no proof covers: it runs a small piece of code that asks once, and refuses what the engine must never do.
     python3 switch.py > switch.h && cc -O2 -Wall -Werror -I. -o guest guest.c && ./guest */
#define _GNU_SOURCE
#include "../src/guest.c"
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>
#include "switch.h"

/* Asks with 7 in the first word, and ends with the first word of the answer plus the first byte of the memory. */
extern const uint8_t asks[], asks_end[];
__asm__(".pushsection .rodata\nasks: sub $48, %rsp\nmovq $7, (%rsp)\nmov %rsp, %rsi\nlea 1f(%rip), %r13\nmov $11, %ebx\njmp *0x2010000(%r15)\n"
        "1: mov (%rsp), %rdi\nmovzbl (%r15), %eax\nadd %rax, %rdi\ncmp $11, %ebx\nje 2f\nxor %edi, %edi\n2: jmp *0x2010008(%r15)\nasks_end:\n.popsection");

#define ROOM (STACK + SPACE + 8 * WORDS)
static size_t size;
static uint8_t *pages(size_t n, int prot) {
    uint8_t *p = mmap(0, n, prot, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED) exit(2);
    return p;
}
static uint8_t *code(void) {
    uint8_t *p = pages(4096, PROT_READ | PROT_WRITE);
    size = SWITCH + (asks_end - asks);
    memcpy(p, GO, SWITCH); memcpy(p + SWITCH, asks, asks_end - asks);
    if (mprotect(p, 4096, PROT_READ | PROT_EXEC)) exit(2);
    return p;
}
static uint8_t *place(void) { return pages(ROOM, PROT_READ | PROT_WRITE); }
static uint64_t *words(uint8_t *p) { return (uint64_t *)(p + STACK + SPACE); }
static void mode(uint32_t m) { __asm__ volatile("ldmxcsr %0" : : "m"(m)); }

static int run(uint32_t m) {
    uint8_t *c = code(), *p = place();
    mode(m);
    if (guest_begin(c, size, p, ROOM) != 1) return 10;
    uint64_t *question = (uint64_t *)words(p)[QUESTION_AT];
    if (question[0] != 7 || (uint8_t *)question < p || (uint8_t *)question + 48 > p + STACK) return 11;
    question[0] = 5; p[STACK] = 9;
    if (guest_resume(c, size, p, ROOM) != 0) return 12;
    return words(p)[STATUS_AT] == 14 && words(p)[GAS_AT] == 11 ? 0 : 13;
}
static int plain(void) { return run(0x1f80); }
static int flags(void) { return run(0x1fbf); } /* Past exceptions are no setting. */
static int rounds(void) { return run(0x3f80); }
static int flushes(void) { return run(0x9f80); }
static int zeros(void) { return run(0x1fc0); }
static int traps(void) { return run(0x1f00); }
static int begins(uint8_t *c, size_t n, uint8_t *p, size_t room) { guest_begin(c, n, p, room); return 20; }
static int no_code(void) { return begins(code(), SWITCH, place(), ROOM); }
static int short_place(void) { return begins(code(), size, place(), ROOM - 8); }
static int odd_place(void) { uint8_t *p = pages(ROOM + 8, PROT_READ | PROT_WRITE); return begins(code(), size, p + 4, ROOM); }
static int resumes(int which) {
    uint8_t *c = code(), *p = place();
    if (guest_begin(c, size, p, ROOM) != 1) return 21;
    uint8_t *q = place();
    if (which == 0) c = code();
    if (which == 1) { memcpy(q, p, ROOM); p = q; }
    if (which == 2) p = q;
    if (which == 3) words(p)[LEAVES] += 1;
    if (which == 4) mode(0x3f80);
    guest_resume(c, size, p, which == 5 ? ROOM - 8 : ROOM);
    return 22;
}
static int other_code(void) { return resumes(0); }
static int moved(void) { return resumes(1); }
static int blank(void) { return resumes(2); }
static int table(void) { return resumes(3); }
static int later_mode(void) { return resumes(4); }
static int later_short(void) { return resumes(5); }

int main(void) {
    struct { const char *name; int (*f)(void); int refused; } all[] = {
        {"one question and an end", plain, 0}, {"flags of past exceptions", flags, 0}, {"another rounding", rounds, 1}, {"results flushed to zero", flushes, 1},
        {"operands taken for zero", zeros, 1}, {"an exception that traps", traps, 1}, {"no code after the switch", no_code, 1}, {"a short place", short_place, 1},
        {"a place at an odd address", odd_place, 1}, {"the code has moved", other_code, 1}, {"the place has moved", moved, 1}, {"a later call with a blank place", blank, 1},
        {"another address in the table", table, 1}, {"another rounding at a later call", later_mode, 1}, {"a short place at a later call", later_short, 1}};
    int wrong = 0, n = sizeof all / sizeof *all;
    for (int k = 0; k < n; k++) {
        int s; pid_t child = fork();
        if (!child) _exit(all[k].f());
        waitpid(child, &s, 0);
        int right = all[k].refused ? WIFSIGNALED(s) && WTERMSIG(s) == SIGABRT : WIFEXITED(s) && !WEXITSTATUS(s);
        printf("%s%s: %s %d\n", right ? "" : "WRONG ", all[k].name, WIFSIGNALED(s) ? "signal" : "exit", WIFSIGNALED(s) ? WTERMSIG(s) : WEXITSTATUS(s)); wrong += !right;
    }
    printf("tried: %d wrong: %d\n", n, wrong);
    return wrong > 0;
}
