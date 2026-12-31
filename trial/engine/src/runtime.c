/* Copyright 2026 iqlusion
   SPDX-License-Identifier: Apache-2.0
   Minimal zero-libc freestanding runtime for x86-64 Linux `wasm-engine`.
   Provides only the symbols referenced by Rattle's `imports.o` and `guest.c`,
   so `out/engine` links statically with `-nostdlib` and runs inside an empty
   `chroot` under a tight `seccomp-bpf` allowlist. */
#include <stddef.h>
#include <stdint.h>

#define SYS_mprotect   10L
#define SYS_getpid     39L
#define SYS_gettid     186L
#define SYS_exit_group 231L
#define SYS_tgkill     234L

#define SIGABRT 6L
#define EAGAIN  11
#define EINVAL  22
#define ENOSYS  38

#define TLS_SLOTS 64u

static inline long syscall0(long nr) {
    long ret;
    __asm__ volatile("syscall" : "=a"(ret) : "a"(nr) : "rcx", "r11", "memory");
    return ret;
}

static inline long syscall1(long nr, long a0) {
    long ret;
    __asm__ volatile("syscall" : "=a"(ret) : "a"(nr), "D"(a0) : "rcx", "r11", "memory");
    return ret;
}

static inline long syscall3(long nr, long a0, long a1, long a2) {
    long ret;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(nr), "D"(a0), "S"(a1), "d"(a2)
                     : "rcx", "r11", "memory");
    return ret;
}

int main(int argc, char **argv, char **envp);

__attribute__((noreturn)) void exit(int status) {
    for (;;) {
        syscall1(SYS_exit_group, status);
        __builtin_trap();
    }
}

__attribute__((noreturn)) void abort(void) {
    long pid = syscall0(SYS_getpid);
    long tid = syscall0(SYS_gettid);
    syscall3(SYS_tgkill, pid, tid, SIGABRT);
    for (;;) {
        __builtin_trap();
    }
}

__attribute__((naked, noreturn)) void _start(void) {
    __asm__ volatile(
        "xor %%ebp, %%ebp\n"
        "mov (%%rsp), %%rdi\n"
        "lea 8(%%rsp), %%rsi\n"
        "lea 16(%%rsp,%%rdi,8), %%rdx\n"
        "and $-16, %%rsp\n"
        "call main\n"
        "mov %%eax, %%edi\n"
        "call exit\n"
        "ud2\n"
        ::: "memory"
    );
}

int mprotect(void *addr, size_t len, int prot) {
    long r = syscall3(SYS_mprotect, (long)(uintptr_t)addr, (long)len, (long)prot);
    return ((unsigned long)r > (unsigned long)-4096L) ? -1 : 0;
}

/* Single-threaded TLS stubs for Rattle's `_hosted_main` / `_end_thread`. */
static void *tls_slots[TLS_SLOTS];
static unsigned int tls_next = 0;

int pthread_key_create(unsigned int *key, void (*destructor)(void *)) {
    (void)destructor;
    if (!key || tls_next >= TLS_SLOTS) return EAGAIN;
    *key = tls_next++;
    return 0;
}

void *pthread_getspecific(unsigned int key) {
    return key < TLS_SLOTS ? tls_slots[key] : (void *)0;
}

int pthread_setspecific(unsigned int key, const void *value) {
    if (key >= TLS_SLOTS) return EINVAL;
    tls_slots[key] = (void *)value;
    return 0;
}

unsigned long pthread_self(void) {
    return 1;
}

int pthread_create(unsigned long *thread, const void *attr, void *(*start)(void *), void *arg) {
    (void)thread;
    (void)attr;
    (void)start;
    (void)arg;
    return ENOSYS;
}

int pthread_detach(unsigned long thread) {
    (void)thread;
    return 0;
}
