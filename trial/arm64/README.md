# ARM64: a model of the processor and of Linux, an encoder, and `wasmc`

This is an ARM64 version of [`../compiler`](../compiler). It includes the processor and Linux model, the proved
encoder, and the ARM64 `wasmc` compiler, proved end-to-end against that model for both standalone functions and
hosted contracts.

- `ArmThread/` is the model that the proof stands on, and `ArmThread/Proofs` is what is proved about the model itself.
- `encoder/` is the crate `arm64`: the instructions that the compiler uses, their words, and their proof.
- `wasmc/` is the ARM64 compiler crate, adapted from `../compiler/wasmc` to emit ARM64 machine code using `arm64`.
- `tests/` compares the model and compiled programs with qemu, and puts deliberate mistakes into the encoder.

`./try TOOLCHAIN WORK [dev|logic|encoder|library|goals|prove]` checks the parts or all of it, with the toolchain that
`../compiler/scripts/setup.sh` makes. `prove` (the default) checks `ArmThread` (`logic`), proves `arm64` (`encoder`),
proves `sig` and `wasm` (`library`), proves `wasmc` (`goals`), and runs `rattle verdict` to write the verified
executable `WORK/out/wasmc`. `dev` builds `WORK/out/dev` without proofs. `tests/bugs.py TOOLCHAIN WORK` and
`tests/qemu.sh TOOLCHAIN OTHER_WORK` run the tests.

## The model

The model is to the ARM64 compiler what `WasmThread` and Rattle's x86 model are to the one for x86-64.
Nothing proves that this model is right. It is a definition, and the proof would trust it, so it is kept
small and is tested against qemu.

| module | what it says |
|---|---|
| `Numbers` | the fields of a word, rotations, counts of bits, and Arm's `AddWithCarry` and `ConditionHolds` |
| `Floats` | Arm's floating point on bit patterns, with FPCR zero: which NaN comes out (`FPProcessNaNs`), the default NaN, `FPMax`/`FPMin` on zeros, conversions that saturate. The values that are not NaNs are IEEE 754's, from `RattleIeee` |
| `Decoding` | 26 classes of A64 instructions, with their fields as Arm's encoding index has them. A word that is none of them, or whose fields the model leaves out, decodes to nothing |
| `Execution` | the registers, memory with what the program may do at each address, and what each class does, after the `Operation` sections of Arm's reference manual |
| `Linux` | `write`, `recvfrom` and `exit_group`, with the events of Rattle's model of Linux (`X86User.Linux.Interface`), so that what is said of a run can be the same for both processors; and `Runs`, every run reaching a goal or ending, in finitely many steps |
| `Loading` | what Linux sets up from an ELF file whose program headers are all loadable segments |

## What it assumes

The model claims nothing about a run once it gets stuck. It gets stuck at a word it doesn't decode, at a fault, at a call it doesn't cover, and at any floating-point instruction while FPCR isn't zero. A proof would show that no run of the compiler's programs gets stuck. What the model does assume of the processor and of Linux:

- **The processor:**
  - It is an ARMv8-A processor at EL0, with little-endian data.
  - Unaligned accesses to normal memory are allowed (SCTLR_EL1.A is zero, as Linux sets it).
  - BTI, PAC and MTE are off for the program. The file asks for none of them.
  - Linux ignores the top byte of an address (TBI), and the model needs nothing about that. An address with any top bit set is outside every segment, so the model claims nothing of a run that uses one.
- **Running alone:** the program has one thread, and no signal comes. Nothing else maps or unmaps its memory or writes to it.
- **Linux at the start:**
  - The thread starts at the file's entry point.
  - Each segment holds the file's bytes from its offset, then zeros, with the access that its flags give.
  - Everything else is left open: the registers, the flags, FPCR, and all other memory. The compiler's programs set FPCR themselves.
- **Linux at a call:**
  - Linux lets `write` (64), `recvfrom` (207) and `exit_group` (94) through.
  - It returns with every register as it was, except X0, which holds the result. This includes the flags, the low 128 bits of the vector registers, and FPCR.
  - A `write` result is an error or at most the count. A `recvfrom` reply's bytes fit the buffer. These are the replies that Rattle's model of Linux admits.

## How it is checked

The tools in `tests` compare the model with qemu 10.0. They don't prove anything, but they make mistakes in the model unlikely.

- **One instruction at a time:** `gen.py` makes random words of every class the model decodes, including fields that the compiler never uses. It gives each word a random state, biased toward edge values: NaNs with payloads, signaling NaNs, subnormals, the least integer divided by −1, shift counts past the width, and addresses that wrap. It runs each word once on qemu and records the state before and after. Each case becomes a declaration `test … ≡ true`, which `antt check` proves by computing the model. Words that the model must refuse become `refused … ≡ true`.
- **Whole programs:**
  - `whole.py WORK/out/wasmc qemu-aarch64 OUT.antt SEED COUNT` compiles small WebAssembly functions for ARM64 and runs each file on qemu.
  - In the model, the program runs from what `Loading` sets up, with FPCR zero or not zero at the start (`FPCR=62914560` checks `0x03C00000`), through every step and every call, to its exit.
  - The model must give the same output and the same exit status.
- **Receiving:** `recv.py` runs `echo.s`, which receives from a socket with `MSG_WAITALL` and writes back what came. On qemu, the system calls go to the real kernel.

On 28 December 2026, every test agreed:

- **One instruction at a time:** 41,040 cases, 14,400 of them floating point, and 10,260 refused words (checked with `--no-cache`).
- **Whole programs:** 220 compiled programs in the earlier unproved build, plus 100 programs from the verified `WORK/out/wasmc` executable (50 with FPCR zero, 50 with FPCR `0x03C00000`).
- **Receiving:** 30 `echo` runs.

## What is proved on it

- **In `ArmThread/Proofs`, about the model alone:**
  - `Words`: for each of the 26 classes, a word made of the class's fields decodes to that instruction with those fields.
  - `Running`: a thread at an instruction's bytes takes the step that `execute` gives, and is then at the next bytes. No store changes code, since a store needs an address that the program may write, and code is at addresses that it may only read and run.
  - `Straight`: plain-number `State`s, `does`, `taken` showing that the model agrees on the 20 straight-line instruction classes, `state_of`, and `Fits` bounds (register 31 is zero and registers/vectors/bytes fit their widths) preserved by updates.
- **In the crate `arm64`, about the compiler's encoder and instruction rules:**
  - `encode`: each word that it returns decodes to what the instruction stands for (`specs/Meaning.antt`), and each branch distance is in reach.
  - `add`, `add_all`: the bytes that are added spell the instructions.
  - `constant`: its instructions leave the number in the register, for every number of 64 bits, and change nothing else but the program counter.
  - `exit`: its instructions end the process with the status, and make no other system call.
  - `invert`, `mov`, `low`, `cset`, `cmp`, `tst`, `shift_by`: each returns the instruction form specified in `specs/Forms.antt`.
  - Instruction rules under `specs/Lemmas`:
    - `Blocks`: `block_runs` executes any list of straight-line instructions matching `all`.
    - `Jumps`: `B`, `BCond` and `Cbnz` (taken and passed), `Ret`, and `Adr`.
    - `Calls`: `WriteFpcr` (establishing `Stands` once FPCR is cleared), and `Svc` for `exit_group`, `write` and `recvfrom`.
    - `Values`: comparisons (10 conditions), `tst`, add/sub, signed and unsigned division and remainder (`Msub`), known shifts (left, right, arithmetic), register shifts, rotations (`Ror`/`Rotl`), sign extension (8, 16 and 32 bits), and bit counts (`Clz`, `Rbit`, `Cnt`, `Addv`) in the terms of the runtime's `Numerics`.
    - `Forms`: state rules for the instruction forms, conditional select, ALU (register and immediate), multiply/divide/remainder, shifts/rotates, bit counts (`clz`, `ctz`, `popcnt` 64 and 32), and `loading`.
    - `Memory`: loads and stores (register, unscaled down-offset, `Push` and `Pop`, including signed loads) against `load_bytes` and `store_bytes` of `RattleLemmas.Memory`.
    - `Floats`: canonical NaN settling (`settle_all`), float unary/binary operations (`Add`, `Sub`, `Mul`, `Div`, `Max`, `Min`, `Sqrt`, `Ceil`, `Floor`, `Trunc`, `Nearest`) including `fmin`/`fmax` NaN and signed-zero rules, comparisons (`Fcmp` + `Cset`), bitwise `fabs`/`fneg`/`fcopysign`, `fpromote`/`fdemote`, `int -> float` (`OfInt`), saturating `float -> int` (`ToInt`), and the 8 trapping-truncation bound lemmas (`trunc_bounds_is`).

- **In the crate `wasmc`, about the whole ARM64 compiler:**
  - `compile` (`body.rt`): if it returns a file, `Shows` holds by `ArmThread` — loading via `ArmThread.Loading`, decoding and executing every instruction, printing the result or remaining gas, and exiting with the specified status (`Prints` or `Fails_with`).
  - `hosted` (`body.rt`): if it returns a file, every import has a host number in `1..=29` (`named`) and `Ends_so` / `Served_by` holds on descriptor 3 for any host replies.
  - `elf.rt`: the generated 176-byte ELF64 AArch64 header satisfies `Parses` against `ArmThread.Loading`.
  - `link.rt`: decimal printing and exit code emitted at the end of a standalone program behave as specified.
  - `rattle verdict` links `arm64`, `sig`, `wasm`, and `wasmc` with their theorems into the verified executable `WORK/out/wasmc`.

`tests/bugs.py` makes 20 deliberate mistakes in the encoder crate, one at a time. The proof refuses each of them. The first run let one through, a branch one instruction out of reach, because the specification did not ask for that. Now it does.

## Not yet

- Deliberate compiler-bug tests for ARM64 `wasmc` beyond the 20 encoder bugs in `tests/bugs.py`: `../tools/compiler_bugs.py` currently targets the x86-64 compiler in `../compiler/wasmc`.
- Running the CosmWasm contract suites (`../tools/contracts.py`, `../host`) against ARM64 `wasmc`, and joining the ARM64 theorem with the host in `../joined` (which currently targets `../compiler`).
- The model has not been compared with Arm's own model (Sail), or with a real ARM64 processor (tested on qemu 10.0 only).
- Two names are x86-only, and nothing in the model needs them: `SampleSource` in the events, and the numbering of `Sysno`.
- The same front-end and compiler limits apply as in [`../compiler/README.md`](../compiler/README.md): `job.rt` is only tested, imports with more than 4 arguments, `bls12_381_aggregate_g2`, and `abort` are not supported, and decoding/instantiation limits remain the same.
