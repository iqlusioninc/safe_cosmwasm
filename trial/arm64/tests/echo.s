// Copyright 2026 iqlusion
// SPDX-License-Identifier: Apache-2.0
// Receives up to 64 bytes from descriptor 3, twice, writes what came, and exits with the two counts.
.text
.global _start
_start:
  msr fpcr, xzr
  adr x19, buf
  mov x20, #0
  mov x22, #0
again:
  mov x0, #3
  mov x1, x19
  mov x2, #64
  mov x3, #256
  mov x4, #0
  mov x5, #0
  mov x8, #207
  svc #0
  mov x23, x0
  add x20, x20, x0
  mov x0, #1
  mov x1, x19
  mov x2, x23
  mov x8, #64
  svc #0
  add x22, x22, #1
  cmp x22, #2
  b.lo again
  mov x0, x20
  mov x8, #94
  svc #0
.bss
buf: .skip 64
