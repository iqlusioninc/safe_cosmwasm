#!/usr/bin/env python3
"""wasmer_safety_tests.py TOOLCHAIN WORK_INSIDE WORK_COMPILER WORK_HOST [--skip-mutations] [--only PATTERN]

Adversarial Wasmer-class CVE runtime & proof-mutation regression suite for safe_cosmwasm.
Exercises:
  1. ghsa_xv44_vp5v_pq59_zero_page_load    (0-page dynamic memory load/store traps OOB)
  2. u32_wraparound_load_store             (addr=0xffff_fff0, offset=0x20 traps OOB)
  3. memory_grow_past_512_pages            (grow past 512 returns -1; OOB access traps)
  4. type_invalid_stack_underflow          (malformed/type-invalid Wasm does not crash/UB)
  5. ghsa_w8cf_q8hp_4933_deep_end_compile_bomb (deep nested block..end compiles/refuses cleanly)
  6. wasmvm_744_deep_recursion             (exceeding STACK_WORDS=65556 stops with status 4)
  7. call_indirect_oob_null_wrong_sig      (OOB, null slot, wrong signature all trap cleanly)
  8. malicious_region_pointers             (offset=0, offset+cap>=2^32, len>cap, ptr at end)
  9. abort_2mb_and_gas                     (env.abort("boom") message + exact gas; >2MiB refused)
 10. trap_gas_reported                     (work then trap reports exact remaining gas)
And targeted proof-mutation checks (using AnTT/rattle on temp copies under WORK_INSIDE):
  - removing GAS_AT save from ending
  - removing GAS_AT save from hearing
  - dropping r15 restore in leaving_code
  - weakening host callee-save room from 48 to 40 bytes
"""
import argparse
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import call as call_bytes, jobs

# Gas constants from trial/runtime/wasm/specs/Gas.antt and trial/runtime/wasm/src/gas.rt
HOST_CALL_GAS = 18000
INIT_GAS = 10_000_000
BIG_GAS = 1_000_000_000
FUEL = 2 ** 62
PAGES = 512


def region_price(n: int) -> int:
    return 520 * n if n > 8_000_000 else 200_000 + 115 * n


def text_price(n: int) -> int:
    return 28_700 + 1400 * n


# ---- Minimal WebAssembly binary encoder ----

def uleb(n: int) -> bytes:
    assert n >= 0
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def sleb(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if (n == 0 and not (b & 0x40)) or (n == -1 and (b & 0x40)):
            out.append(b)
            return bytes(out)
        out.append(b | 0x80)


def vec(items) -> bytes:
    items = list(items)
    return uleb(len(items)) + b"".join(items)


def name_bytes(s: str) -> bytes:
    b = s.encode("utf-8")
    return uleb(len(b)) + b


def sec(sec_id: int, payload: bytes) -> bytes:
    return bytes([sec_id]) + uleb(len(payload)) + payload


I32 = b"\x7f"
I64 = b"\x7e"
VOID = b"\x40"
FUNCREF = b"\x70"


def func_type(params, results) -> bytes:
    return b"\x60" + vec(params) + vec(results)


def func_body(locals_list, code: bytes) -> bytes:
    loc = vec(uleb(cnt) + ty for cnt, ty in locals_list)
    body = loc + code + b"\x0b"
    return uleb(len(body)) + body


def build_wasm(
    types,
    imports=(),
    funcs=(),
    table=None,
    memory=None,
    exports=(),
    elems=(),
    datas=(),
) -> bytes:
    """Assemble a valid WebAssembly module binary."""
    out = bytearray(b"\x00asm\x01\x00\x00\x00")
    if types:
        out += sec(1, vec(func_type(p, r) for p, r in types))
    if imports:
        out += sec(
            2,
            vec(
                name_bytes(mod) + name_bytes(fld) + b"\x00" + uleb(ty_idx)
                for mod, fld, ty_idx in imports
            ),
        )
    if funcs:
        out += sec(3, vec(uleb(ty_idx) for ty_idx, _, _ in funcs))
    if table is not None:
        lo, hi = table
        lim = (b"\x01" + uleb(lo) + uleb(hi)) if hi is not None else (b"\x00" + uleb(lo))
        out += sec(4, vec([FUNCREF + lim]))
    if memory is not None:
        lo, hi = memory
        lim = (b"\x01" + uleb(lo) + uleb(hi)) if hi is not None else (b"\x00" + uleb(lo))
        out += sec(5, vec([lim]))
    if exports:
        out += sec(
            7,
            vec(
                name_bytes(nm) + bytes([kind]) + uleb(idx)
                for nm, kind, idx in exports
            ),
        )
    if elems:
        out += sec(
            9,
            vec(
                b"\x00\x41" + sleb(off) + b"\x0b" + vec(uleb(f) for f in fidxs)
                for off, fidxs in elems
            ),
        )
    if funcs:
        out += sec(10, vec(func_body(locs, code) for _, locs, code in funcs))
    if datas:
        out += sec(
            11,
            vec(
                b"\x00\x41" + sleb(off) + b"\x0b" + uleb(len(data)) + data
                for off, data in datas
            ),
        )
    return bytes(out)


def region_bytes(offset: int, cap: int, size: int) -> bytes:
    return struct.pack("<III", offset, cap, size)


# ---- Engine & wasmc invocation helpers ----

def run_engine(engine_bin: str, wasm: bytes, entry: str, args=(), gas=BIG_GAS, storage=None, timeout=30):
    payload = jobs(
        wasm,
        [call_bytes(entry, list(args), FUEL, gas), b"\3"],
        storage or {},
        read_only=False,
        answers={},
        pages=PAGES,
        priced=True,
    )
    framed = struct.pack("<I", len(payload)) + payload
    p = subprocess.run([engine_bin], input=framed, capture_output=True, timeout=timeout)
    if p.returncode != 0:
        return None, f"engine exit {p.returncode}: {p.stderr.decode(errors='replace')[:200]}"
    out = p.stdout
    if len(out) < 5:
        return None, f"short output ({len(out)} bytes)"
    n = struct.unpack("<I", out[:4])[0]
    status = out[4]
    text = out[5:5 + n].decode("utf-8", errors="replace")
    return status, text


def run_wasmc(wasmc_bin: str, wasm: bytes, entry: str = "execute", timeout=30):
    data = entry.encode() + b"\n" + wasm
    t0 = time.monotonic()
    p = subprocess.run([wasmc_bin], input=data, capture_output=True, timeout=timeout)
    elapsed = time.monotonic() - t0
    return p.returncode, len(p.stdout), elapsed, p.stderr.decode("utf-8", errors="replace")


def parse_gas(text: str):
    m = re.search(r"^gas (\d+)$", text, re.M)
    return int(m.group(1)) if m else None


# ---- Runtime Adversarial Exploit Tests ----

def test_zero_page_load(engine, wasmc):
    """GHSA-xv44-vp5v-pq59: 0-page dynamic memory loads and stores must trap OOB cleanly."""
    cases = [
        ("i32.load@0", b"\x41\x00\x28\x02\x00"),
        ("i32.load@4096", b"\x41\x00\x28\x02" + uleb(4096)),
        ("i64.load@0", b"\x41\x00\x29\x03\x00\x1a\x41\x00"),
        ("i32.store@0", b"\x41\x00\x41\x2a\x36\x02\x00\x41\x00"),
        ("i32.store@4096", b"\x41\x00\x41\x2a\x36\x02" + uleb(4096) + b"\x41\x00"),
    ]
    for label, code in cases:
        wasm = build_wasm(
            types=[([], [I32])],
            funcs=[(0, [], code)],
            memory=(0, 512),
            exports=[("execute", 0, 0), ("memory", 2, 0)],
        )
        status, text = run_engine(engine, wasm, "execute")
        if status != 2 or not text.startswith("module: ok\nended\n"):
            return False, f"{label}: expected status 2 (guest trap ended), got {status}: {text!r}"
        if parse_gas(text) is None:
            return False, f"{label}: missing gas line in output: {text!r}"
    return True, f"all {len(cases)} 0-page load/store cases trapped in guest code (status=2, ended) with gas reported"


def test_u32_wraparound_load_store(engine, wasmc):
    """u32 wraparound: 1-page memory, addr=0xffff_fff0, offset=0x20 must trap OOB."""
    cases = [
        ("i32.load wrap", b"\x41" + sleb(-16) + b"\x28\x02\x20"),
        ("i32.store wrap", b"\x41" + sleb(-16) + b"\x41\x7f\x36\x02\x20\x41\x00"),
        ("i64.load wrap", b"\x41" + sleb(-8) + b"\x29\x03\x10\x1a\x41\x00"),
    ]
    for label, code in cases:
        wasm = build_wasm(
            types=[([], [I32])],
            funcs=[(0, [], code)],
            memory=(1, 512),
            exports=[("execute", 0, 0), ("memory", 2, 0)],
        )
        status, text = run_engine(engine, wasm, "execute")
        if status != 2 or not text.startswith("module: ok\nended\n"):
            return False, f"{label}: expected status 2 (guest trap ended), got {status}: {text!r}"
    return True, f"all {len(cases)} u32 wraparound cases trapped in guest code (status=2, ended)"


def test_memory_grow_past_512_pages(engine, wasmc):
    """memory.grow past 512 pages must return -1 (0xffffffff); OOB access past 1 page traps."""
    code = (
        b"\x41" + sleb(512)
        + b"\x40\x00"              # memory.grow
        + b"\x41" + sleb(-1)
        + b"\x46"                  # i32.eq
        + b"\x04\x40"              # if (result == -1)
        + b"\x41" + sleb(65536)
        + b"\x28\x02\x00\x1a"      # i32.load (OOB) -> trap
        + b"\x0b"                  # end
        + b"\x41\x00"
    )
    wasm = build_wasm(
        types=[([], [I32])],
        funcs=[(0, [], code)],
        memory=(1, 512),
        exports=[("execute", 0, 0), ("memory", 2, 0)],
    )
    status, text = run_engine(engine, wasm, "execute")
    if status != 2 or not text.startswith("module: ok\nended\n"):
        return False, f"expected grow=-1 then guest trap (status=2, ended), got status={status}: {text!r}"
    return True, "memory.grow(512) on 1-page/512-max returned -1 and OOB load at 65536 trapped (status=2, ended)"


def test_type_invalid_stack_underflow(engine, wasmc):
    """Malformed/type-invalid Wasm fed directly to wasmc must not crash with a signal/UB."""
    cases = [
        ("empty_stack_i32_add", build_wasm(
            types=[([], [])],
            funcs=[(0, [], b"\x6a")],  # i32.add with 0 args on stack
            memory=(1, 512),
            exports=[("execute", 0, 0)],
        )),
        ("truncated_wasm", b"\x00asm\x01\x00\x00\x00\x01\x05\x01\x60"),
        ("bad_opcode_0xfe", build_wasm(
            types=[([], [])],
            funcs=[(0, [], b"\xfe\x00")],
            memory=(1, 512),
            exports=[("execute", 0, 0)],
        )),
        ("garbage_bytes", b"NOT_A_WASM_MODULE\x00\xff\xff"),
    ]
    results = []
    for label, wasm in cases:
        rc, out_len, elapsed, err = run_wasmc(wasmc, wasm, "execute", timeout=15)
        if rc < 0:
            return False, f"{label}: wasmc killed by signal {-rc}!"
        results.append(f"{label}:rc={rc}")
    return True, "no crash/signal on malformed Wasm (" + ", ".join(results) + ")"


def test_deep_end_compile_bomb(engine, wasmc):
    """GHSA-w8cf-q8hp-4933: deeply nested block ... end compiles or refuses cleanly in bounded time."""
    results = []
    for depth in (500, 999):
        code = (b"\x02\x40" * depth) + (b"\x0b" * depth)
        wasm = build_wasm(
            types=[([], [])],
            funcs=[(0, [], code)],
            memory=(1, 512),
            exports=[("execute", 0, 0)],
        )
        rc, out_len, elapsed, err = run_wasmc(wasmc, wasm, "execute", timeout=30)
        if rc < 0:
            return False, f"depth={depth}: wasmc killed by signal {-rc}!"
        if elapsed > 20:
            return False, f"depth={depth}: took too long ({elapsed:.2f}s)"
        results.append(f"d={depth}:rc={rc},bytes={out_len},{elapsed:.2f}s")
    return True, "bounded compile without crash/OOM (" + "; ".join(results) + ")"


def test_deep_recursion(engine, wasmc):
    """wasmvm #744: recursion exceeding STACK_WORDS=65556 must stop cleanly with status 4 (StackFull)."""
    wasm = build_wasm(
        types=[([], [I32])],
        funcs=[(0, [], b"\x10\x00")],  # call 0 (infinite recursion)
        memory=(1, 512),
        exports=[("execute", 0, 0), ("memory", 2, 0)],
    )
    status, text = run_engine(engine, wasm, "execute", gas=10 ** 12)
    if status != 4:
        return False, f"expected status 4 (StackFull), got {status}: {text!r}"
    return True, f"deep recursion stopped cleanly with status=4 (StackFull), gas={parse_gas(text)}"


def test_call_indirect_oob_null_wrong_sig(engine, wasmc):
    """call_indirect with OOB index, null slot, and wrong signature must all trap (status 2)."""
    cases = [
        ("oob_index_5", 5),
        ("null_slot_1", 1),
        ("wrong_sig_slot_2", 2),
    ]
    for label, idx in cases:
        # Type 0: () -> (i32)
        # Type 1: (i32) -> (i32)
        # Func 0: execute -> call_indirect type 0 with idx
        # Func 1: (i32) -> (i32) returning param 0 (wrong signature for type 0)
        # Table len 3: slot 0 = func 0, slot 1 = null, slot 2 = func 1
        wasm = build_wasm(
            types=[([], [I32]), ([I32], [I32])],
            funcs=[
                (0, [], b"\x41" + sleb(idx) + b"\x11\x00\x00"),
                (1, [], b"\x20\x00"),
            ],
            table=(3, 3),
            memory=(1, 512),
            elems=[(0, [0]), (2, [1])],
            exports=[("execute", 0, 0), ("memory", 2, 0)],
        )
        status, text = run_engine(engine, wasm, "execute")
        if status != 2 or not text.startswith("module: ok\nended\n"):
            return False, f"{label}: expected status 2 (guest trap ended), got {status}: {text!r}"
    return True, "OOB index, null slot, and wrong signature call_indirect all trapped in guest (status=2, ended)"


def test_malicious_region_pointers(engine, wasmc):
    """db_read / abort with malicious Region pointers must trap/end cleanly with no crash."""
    cases = [
        ("db_read offset=0", "db_read", 100, region_bytes(0, 16, 4)),
        ("db_read offset+cap>=2^32", "db_read", 100, region_bytes(0xFFFF_FFF0, 0x20, 4)),
        ("db_read len>cap", "db_read", 100, region_bytes(256, 8, 16)),
        ("db_read ptr_at_mem_end", "db_read", 65532, b""),
        ("abort offset=0", "abort", 100, region_bytes(0, 16, 4)),
        ("abort offset+cap>=2^32", "abort", 100, region_bytes(0xFFFF_FFF0, 0x20, 4)),
        ("abort len>cap", "abort", 100, region_bytes(256, 8, 16)),
        ("abort ptr_at_mem_end", "abort", 65532, b""),
    ]
    for label, imp_name, ptr, data in cases:
        if imp_name == "db_read":
            types = [([I32], [I32]), ([], [I32])]
            imports = [("env", "db_read", 0)]
            body = b"\x41" + sleb(ptr) + b"\x10\x00"
        else:
            types = [([I32], []), ([], [I32])]
            imports = [("env", "abort", 0)]
            body = b"\x41" + sleb(ptr) + b"\x10\x00\x41\x00"
        datas = [(ptr, data)] if data else []
        wasm = build_wasm(
            types=types,
            imports=imports,
            funcs=[(1, [], body)],
            memory=(1, 512),
            datas=datas,
            exports=[("execute", 0, 1), ("memory", 2, 0)],
        )
        status, text = run_engine(engine, wasm, "execute", gas=INIT_GAS)
        if status != 2 or ("trap: refused by the host" not in text and not text.startswith("module: ok\nended\n")):
            return False, f"{label}: expected status=2 (refused or guest OOB trap), got status={status}: {text!r}"
    return True, f"all {len(cases)} malicious region pointer cases trapped/refused cleanly (status=2)"


def test_abort_2mb_and_gas(engine, wasmc):
    """env.abort('boom') emits abort 626f6f6d with exact gas; >2MiB abort is refused cleanly."""
    msg = b"boom"
    ptr = 100
    data_ptr = 200
    wasm_ok = build_wasm(
        types=[([I32], []), ([], [I32])],
        imports=[("env", "abort", 0)],
        funcs=[(1, [], b"\x41" + sleb(ptr) + b"\x10\x00\x41\x00")],
        memory=(1, 512),
        datas=[(ptr, region_bytes(data_ptr, len(msg), len(msg))), (data_ptr, msg)],
        exports=[("execute", 0, 1), ("memory", 2, 0)],
    )
    status, text = run_engine(engine, wasm_ok, "execute", gas=INIT_GAS)
    if status != 2:
        return False, f"abort('boom'): expected status=2, got {status}: {text!r}"
    if "abort 626f6f6d" not in text:
        return False, f"abort('boom'): missing 'abort 626f6f6d' in output: {text!r}"
    left = parse_gas(text)
    if left is None:
        return False, f"abort('boom'): missing gas line in output: {text!r}"
    abort_host_cost = HOST_CALL_GAS + region_price(len(msg)) + text_price(len(msg))
    expected_with_inst = INIT_GAS - (1725 + abort_host_cost)
    if left != expected_with_inst:
        return False, f"abort('boom'): gas left={left}, expected {expected_with_inst} (host_cost={abort_host_cost}, used={INIT_GAS - left})"

    # > 2 MiB abort region (2_097_153 bytes) on 33-page memory (2_162_688 bytes)
    big_len = 2_097_152 + 1
    wasm_big = build_wasm(
        types=[([I32], []), ([], [I32])],
        imports=[("env", "abort", 0)],
        funcs=[(1, [], b"\x41" + sleb(ptr) + b"\x10\x00\x41\x00")],
        memory=(33, 512),
        datas=[(ptr, region_bytes(data_ptr, big_len, big_len))],
        exports=[("execute", 0, 1), ("memory", 2, 0)],
    )
    st_big, txt_big = run_engine(engine, wasm_big, "execute", gas=BIG_GAS)
    if st_big != 2 or "trap: refused by the host" not in txt_big:
        return False, f"abort(>2MiB): expected status=2 refused by host, got status={st_big}: {txt_big!r}"
    return True, f"abort('boom') matched gas={abort_host_cost}+1725 (left={left}); >2MiB refused (status={st_big})"


def test_trap_gas_reported(engine, wasmc):
    """Contract computes metered work then traps -> engine reports exact remaining gas."""
    code = (
        b"\x02\x40"                 # block (void)
        + (b"\x41\x01\x1a" * 10)    # 20 plain ops = 2300
        + b"\x0b"                   # end (control: 20*115 + 1610 = 3910)
        + b"\x00"                   # unreachable (trap)
        + b"\x41\x00"
    )
    wasm = build_wasm(
        types=[([], [I32])],
        funcs=[(0, [], code)],
        memory=(1, 512),
        exports=[("execute", 0, 0), ("memory", 2, 0)],
    )
    status, text = run_engine(engine, wasm, "execute", gas=INIT_GAS)
    if status != 2 or not text.startswith("module: ok\nended\n"):
        return False, f"expected status 2 (guest trap ended), got {status}: {text!r}"
    left = parse_gas(text)
    if left is None:
        return False, f"missing gas line in trapped output: {text!r}"
    # Gas: block (115) + 20 plain ops (20*115) + end (1610) = 21*115 + 1610 = 4025
    used = INIT_GAS - left
    if used != 4025:
        return False, f"expected exact metered gas used=4025, got used={used}, left={left}, text={text!r}"
    status2, text2 = run_engine(engine, wasm, "execute", gas=INIT_GAS + 50000)
    left2 = parse_gas(text2)
    if status2 != 2 or left2 is None or (INIT_GAS + 50000 - left2) != used:
        return False, f"gas used not invariant across limits: {used} vs {INIT_GAS + 50000 - (left2 or 0)}"
    return True, f"trapped in guest with status=2, exact gas reported (used={used}, left={left})"


# ---- Proof-mutation checks ----

def run_mutation_checks(toolchain: str, work_inside: str):
    """Verify AnTT refuses synthetic Wasmer-class compiler/switch mutations."""
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    sys.path.insert(0, os.path.join(repo_root, "inside"))
    # Import `spelled` from switch_bugs logic cleanly via helper execution
    switch_bugs_path = os.path.join(repo_root, "inside", "switch_bugs.py")
    crate_dir = os.path.join(repo_root, "inside", "wasmc")
    jail = os.path.join(repo_root, "tools", "jail")

    # Assemble helper copied from switch_bugs.py
    AT = dict(HOST_STACK=16, STACK_AT=24, GAS_AT=32, NEXT_AT=40, QUESTION_AT=48, STATUS_AT=56)
    REG = {0: "rax", 3: "rbx", 4: "rsp", 5: "rbp", 6: "rsi", 7: "rdi", 12: "r12", 13: "r13", 14: "r14", 15: "r15"}

    def assembled(list_):
        lines = []
        pat = (
            r"Inst\.(?:Push|Pop|JmpTo) \(reg \d+\)|Inst\.Ret|"
            r"Op\.Mov Size\.S64 \(reg \d+\) \(Rm\.Reg \(reg \d+\)\)|"
            r"Op\.Const \(reg \d+\) \d+|puts \w+ \d+|gets \d+ \w+"
        )
        for i in re.findall(pat, list_):
            n = re.findall(r"\b\d+\b", i)
            if i.startswith("puts"):
                _, at, r = i.split()
                lines.append(f"mov [r15+{0x2010000 + AT[at]}], {REG[int(r)]}")
            elif i.startswith("gets"):
                _, r, at = i.split()
                lines.append(f"mov {REG[int(r)]}, [r15+{0x2010000 + AT[at]}]")
            elif "Push" in i:
                lines.append("push " + REG[int(n[0])])
            elif "Pop" in i:
                lines.append("pop " + REG[int(n[0])])
            elif "JmpTo" in i:
                lines.append("jmp " + REG[int(n[0])])
            elif "Mov" in i:
                lines.append(f"{{load}} mov {REG[int(n[0])]}, {REG[int(n[1])]}")
            elif "Const" in i:
                lines.append(f'mov {REG[int(n[0])].replace("r", "e")}, {n[1]}')
            else:
                lines.append("ret")
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["as", "-o", f"{d}/o"], input=".intel_syntax noprefix\n" + "\n".join(lines) + "\n", text=True, check=True)
            subprocess.run(["objcopy", "-O", "binary", "-j", ".text", f"{d}/o", f"{d}/b"], check=True)
            return list(open(f"{d}/b", "rb").read())

    def spelled(text):
        lists = {
            n: re.search(rf"\n{n} = \[(.*?)\n?\](?: \+\+ leaving_code)?\n", text, re.S).group(1)
            for n in ("entering_code", "leaving_code", "hearing", "ending")
        }
        out = assembled(lists["leaving_code"])
        for name, bytes_ in (
            ("ENTER", assembled(lists["entering_code"])),
            ("HEAR", assembled(lists["hearing"]) + out),
            ("LEAVE", assembled(lists["ending"]) + out),
        ):
            text = re.sub(rf"\n{name} = \[.*?\]", lambda _: f"\n{name} = [ " + ", ".join(map(str, bytes_)) + " ]", text, flags=re.S)
        return text

    mutations = [
        ("mut_ending_drops_gas_save", "specs/Switch.antt", "ending = [ puts GAS_AT 3,", "ending = [ puts GAS_AT 0,", True),
        ("mut_hearing_drops_gas_save", "specs/Switch.antt", "puts STACK_AT 4, puts GAS_AT 3", "puts STACK_AT 4, puts GAS_AT 0", True),
        ("mut_leaving_drops_r15_restore", "specs/Switch.antt", "Inst.Pop (reg 15), Inst.Pop (reg 14),", "Inst.Pop (reg 14), Inst.Pop (reg 14),", True),
        ("mut_called_room_40_bytes", "specs/Called.antt", "pub room : (a : ℕ) → c.core.gpr 4 - 48 ≤ a", "pub room : (a : ℕ) → c.core.gpr 4 - 40 ≤ a", False),
    ]
    results = []
    mut_dir = os.path.join(work_inside, "_ws_mut")
    mut_out = os.path.join(work_inside, "_ws_mut_out")
    try:
        for name, rel_file, old, new, respell in mutations:
            shutil.rmtree(mut_dir, ignore_errors=True)
            shutil.rmtree(mut_out, ignore_errors=True)
            shutil.copytree(crate_dir, mut_dir)
            os.makedirs(mut_out, exist_ok=True)
            target = os.path.join(mut_dir, rel_file)
            text = open(target).read()
            if text.count(old) != 1:
                results.append((name, False, f"pattern count {text.count(old)} != 1"))
                continue
            text = text.replace(old, new)
            if respell:
                text = spelled(text)
            open(target, "w").write(text)
            p = subprocess.run(
                [jail, toolchain, work_inside, "env", "OUT=/w/_ws_mut_out", "THREADS=4", "bash", "scripts/theorem.sh", "_ws_mut"],
                capture_output=True,
                text=True,
                timeout=300,
            )
            errors = re.findall(r"^error.*(?:\n(?!error|\n).*)*", p.stdout + p.stderr, re.M)
            refused = p.returncode != 0 and bool(errors)
            detail = " ".join(errors[0].split())[:140] if errors else f"PROVED UNEXPECTEDLY (rc={p.returncode})"
            results.append((name, refused, f"refused: {detail}" if refused else detail))
    finally:
        shutil.rmtree(mut_dir, ignore_errors=True)
        shutil.rmtree(mut_out, ignore_errors=True)
    return results


RUNTIME_TESTS = [
    ("ghsa_xv44_vp5v_pq59_zero_page_load", test_zero_page_load),
    ("u32_wraparound_load_store", test_u32_wraparound_load_store),
    ("memory_grow_past_512_pages", test_memory_grow_past_512_pages),
    ("type_invalid_stack_underflow", test_type_invalid_stack_underflow),
    ("ghsa_w8cf_q8hp_4933_deep_end_compile_bomb", test_deep_end_compile_bomb),
    ("wasmvm_744_deep_recursion", test_deep_recursion),
    ("call_indirect_oob_null_wrong_sig", test_call_indirect_oob_null_wrong_sig),
    ("malicious_region_pointers", test_malicious_region_pointers),
    ("abort_2mb_and_gas", test_abort_2mb_and_gas),
    ("trap_gas_reported", test_trap_gas_reported),
]


def main():
    ap = argparse.ArgumentParser(description="Wasmer-class adversarial CVE runtime & proof-mutation suite")
    ap.add_argument("toolchain")
    ap.add_argument("work_inside")
    ap.add_argument("work_compiler")
    ap.add_argument("work_host")
    ap.add_argument("--skip-mutations", action="store_true")
    ap.add_argument("--only", default="")
    args = ap.parse_args()

    toolchain = os.path.realpath(args.toolchain)
    work_inside = os.path.realpath(args.work_inside)
    work_compiler = os.path.realpath(args.work_compiler)
    engine = os.path.join(work_inside, "out", "engine")
    wasmc = os.path.join(work_compiler, "out", "wasmc")
    if not os.path.exists(wasmc):
        wasmc = os.path.join(work_inside, "out", "wasmc")

    if not os.path.isfile(engine):
        print(f"ERROR: missing engine binary at {engine}", file=sys.stderr)
        return 2
    if not os.path.isfile(wasmc):
        print(f"ERROR: missing wasmc binary at {wasmc}", file=sys.stderr)
        return 2

    rows = []
    failed = 0
    for name, fn in RUNTIME_TESTS:
        if args.only and not re.search(args.only, name):
            continue
        try:
            ok, detail = fn(engine, wasmc)
        except Exception as exc:
            ok, detail = False, f"exception: {exc}"
        rows.append((name, "PASS" if ok else "FAIL", detail))
        if not ok:
            failed += 1

    if not args.skip_mutations and (not args.only or re.search(args.only, "mut_")):
        for name, ok, detail in run_mutation_checks(toolchain, work_inside):
            rows.append((name, "PASS" if ok else "FAIL", detail))
            if not ok:
                failed += 1

    print(f"{'TEST':<44} {'RESULT':<6} DETAIL")
    print("-" * 110)
    for name, status, detail in rows:
        print(f"{name:<44} {status:<6} {detail}")
    print("-" * 110)
    print(f"total: {len(rows)}, passed: {len(rows) - failed}, failed: {failed}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
