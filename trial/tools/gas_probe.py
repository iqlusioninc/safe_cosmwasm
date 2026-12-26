"""gas_probe.py OUT: copies the runtime and its tools to OUT, a new directory, and patches the copy to count its fuel and the
gas that cosmwasm-vm would charge. Only for measuring: build it with `OUT/tools/try TOOLCHAIN WORK dev`, without proofs."""
import os, shutil, sys
src = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); dst = sys.argv[1]
os.makedirs(dst)
for x in('tools','runtime'): shutil.copytree(f'{src}/{x}',f'{dst}/{x}')
def sub(f,*rs):
    p=f'{dst}/runtime/wasm/src/{f}'; t=open(p).read()
    for a,b,*n in rs:
        assert t.count(a)==(n[0] if n else 1),(f,t.count(a),a[:80]); t=t.replace(a,b)
    open(p,'w').write(t)
sub('host.rt',
('    pub iterators: Vec<Iter>,\n    pub room: usize,\n}','    pub iterators: Vec<Iter>,\n    pub room: usize,\n    pub g: Count,\n}'),
('#[derive(Drop)]\npub struct Host<','''/// Measurement only. All in CosmWasm gas but fuel, steps and control.
#[derive(Clone, Copy)]
pub struct Count {
    pub gas: u64, pub pending: u64, pub skip: bool,
    pub fuel: u64, pub steps: u64, pub control: u64, pub host: u64, pub locals: u64, pub calls: u64, pub k: [u64; 6],
}

#[total]
pub fn spend(h: &mut Host<'_>, n: u64) {
    h.g.gas = h.g.gas.wrapping_add(n);
    h.g.host = h.g.host.wrapping_add(n);
}

#[total]
fn gas_length(mem: &Memory, ptr: u32) -> u32 {
    match mem.read(ptr, 8, 4) {
        Some(b) => if b.len() == 4 { b[0] as u32 | ((b[1] as u32) << 8) | ((b[2] as u32) << 16) | ((b[3] as u32) << 24) } else { 0 },
        None => 0,
    }
}

#[total]
pub fn gas_read(h: &mut Host<'_>, mem: &Memory, ptr: u32) {
    spend(h, (gas_length(mem, ptr) as u64).wrapping_mul(115).wrapping_add(200000));
}

/// What cosmwasm-vm charges for a call of a host function.
#[total]
pub fn gas_host(h: &mut Host<'_>, mem: &Memory, id: u8, stack: &Vec<u64>) {
    let n = stack.len();
    let top = if n >= 1 { (stack[n - 1] & 0xffff_ffff) as u32 } else { 0 };
    let under = if n >= 2 { (stack[n - 2] & 0xffff_ffff) as u32 } else { 0 };
    let third = if n >= 3 { (stack[n - 3] & 0xffff_ffff) as u32 } else { 0 };
    h.g.calls = h.g.calls.wrapping_add(1);
    spend(h, 18000);
    if h.read_only && (id == DB_WRITE || id == DB_REMOVE) {
        return;
    }
    if id == 7 || id == DB_REMOVE || id == QUERY_CHAIN || id == DEBUG || id == ADDR_VALIDATE {
        gas_read(h, mem, top);
    } else if id == DB_WRITE {
        gas_read(h, mem, under);
        gas_read(h, mem, top);
    } else if id == DB_SCAN {
        if third != 0 { gas_read(h, mem, third); }
        if under != 0 { gas_read(h, mem, under); }
    } else if id == ADDR_CANONICALIZE || id == ADDR_HUMANIZE {
        gas_read(h, mem, under);
    }
    if id == ADDR_VALIDATE || id == ADDR_CANONICALIZE {
        let ptr = if id == ADDR_VALIDATE { top } else { under };
        if let Ok(s) = region::read(mem, ptr, MAX_ADDRESS) {
            if !s.is_empty() {
                spend(h, (s.len() as u64).wrapping_mul(1400).wrapping_add(28700));
                if core::str::from_utf8(s).is_ok() {
                    spend(h, 700000);
                    if id == ADDR_VALIDATE && address::canonical(h.prefix, s).is_ok() {
                        spend(h, 560000);
                    }
                }
            }
        }
    }
    if id == ADDR_HUMANIZE {
        spend(h, 560000);
    }
    if id == DB_NEXT || id == DB_NEXT_KEY || id == DB_NEXT_VALUE {
        let i = top as usize;
        if i >= 1 && i <= h.iterators.len() {
            let len = h.iterators[i - 1].entries.len();
            let at = h.iterators[i - 1].at;
            if at < len {
                let k = if h.iterators[i - 1].back { len - 1 - at } else { at };
                let bytes = (h.iterators[i - 1].entries[k].key.len() as u64)
                    .wrapping_add(h.iterators[i - 1].entries[k].value.len() as u64);
                spend(h, bytes);
            }
        }
    }
}

#[derive(Drop)]
pub struct Host<'''))
sub('exec.rt',
('        if imp.host == host::DB_READ {\n            return db_read','        host::gas_host(h, &inst.memory, imp.host, &m.stack);\n        if imp.host == host::DB_READ {\n            return db_read'),
('    let op = ins.op;\n    if is_numeric(op) {','''    let op = ins.op;
    h.g.steps = h.g.steps.wrapping_add(1);
    if m.pc == 1 {
        let many = inst.module.funcs[m.fi].locals as u64;
        if many > 29 {
            let cost = (many - 29).wrapping_mul(115);
            h.g.gas = h.g.gas.wrapping_add(cost);
            h.g.locals = h.g.locals.wrapping_add(cost);
        }
    }
    let skipped = h.g.skip && (op == 0x0b || op == 0x03);
    let was = m.pc;
    h.g.skip = false;
    if !skipped {
        let control = op == 0x03 || op == 0x04 || op == 0x05 || (op >= 0x0b && op <= 0x11);
        h.g.pending = h.g.pending.wrapping_add(if control { 1610 } else { 115 });
        if control {
            h.g.control = h.g.control.wrapping_add(1);
            // Function ends, other ends, ifs, elses, loops, returns.
            let c = if op == 0x0b { if ins.a == 1 { 0 } else { 1 } } else if op == 0x04 { 2 } else if op == 0x05 { 3 } else if op == 0x03 { 4 } else { 5 };
            h.g.k[c] = h.g.k[c].wrapping_add(1);
            h.g.gas = h.g.gas.wrapping_add(h.g.pending);
            h.g.pending = 0;
        }
    }
    if is_numeric(op) {'''),
('            jump(m, ins.v as usize, fuel)?;','''            jump(m, ins.v as usize, fuel)?;
            // Without an else, the end that this goes to is not paid for.
            let to = ins.v as usize;
            if to >= 1 && to <= code.len() && code[to - 1].op != 0x05 {
                h.g.skip = true;
            }'''),
('        jump(m, ins.x, fuel)?;\n    } else if op == 0x0b','        jump(m, ins.x, fuel)?;\n        h.g.skip = true;\n    } else if op == 0x0b'),
('        branch(m, ins.a as usize, fuel)?;\n    } else if op == 0x0d','        branch(m, ins.a as usize, fuel)?;\n        h.g.skip = m.pc < was || (m.pc + 1 == code.len() && m.labels.len() == m.label_base);\n    } else if op == 0x0d'),
('            branch(m, ins.a as usize, fuel)?;\n        }','            branch(m, ins.a as usize, fuel)?;\n            h.g.skip = m.pc < was || (m.pc + 1 == code.len() && m.labels.len() == m.label_base);\n        }'),
('        branch(m, depth, fuel)?;\n    } else if op == 0x0f','        branch(m, depth, fuel)?;\n        h.g.skip = m.pc < was || (m.pc + 1 == code.len() && m.labels.len() == m.label_base);\n    } else if op == 0x0f'),
('        left -= 1;\n        if step(&mut m, inst, h, &mut left)? {','''        left -= 1;
        let done = step(&mut m, inst, h, &mut left);
        h.g.fuel = before.wrapping_add(fuel - left);
        if done? {'''),
('    let mut left = fuel;\n','    let mut left = fuel;\n    let before = h.g.fuel;\n    h.g.pending = 0;\n    h.g.skip = false;\n'))
sub('job.rt',
('iterators: Vec::new(), room: ITERATOR_ROOM };','iterators: Vec::new(), room: ITERATOR_ROOM, g: crate::host::Count { gas: 0, pending: 0, skip: false, fuel: 0, steps: 0, control: 0, host: 0, locals: 0, calls: 0, k: [0; 6] } };'),
('iterators: _, room: _ }','iterators: _, room: _, g: _ }',2),
('''    let data = region::read(&inst.memory, (results[0] & 0xffff_ffff) as u32, MAX_RESULT)?;
    Ok(copied(data))
''','''    let ptr = (results[0] & 0xffff_ffff) as u32;
    crate::host::gas_read(h, &inst.memory, ptr);
    let data = copied(region::read(&inst.memory, ptr, MAX_RESULT)?);
    let mark = h.g;
    push_str(&mut h.out, b"#main ");
    say(h, mark);
    if let Some(f) = inst.module.find_export(b"deallocate", 0) {
        let _ = exec::invoke(inst, h, f, &[ptr as u64], fuel)?;
    }
    Ok(data)
'''),
('/// One call of a CosmWasm entry point.','''#[total]
fn say(h: &mut Host<'_>, g: crate::host::Count) {
    for n in [g.gas, g.fuel, g.steps, g.control, g.host, g.locals, g.calls, g.pending, g.k[0], g.k[1], g.k[2], g.k[3], g.k[4], g.k[5]] {
        crate::text::push_signed(&mut h.out, n);
        h.out.push(b' ');
    }
    h.out.push(b'\\n');
}

/// One call of a CosmWasm entry point.'''),
('    match enter(inst, h, f, &args, fuel) {\n        Ok(data) => {\n            push_str','    let given = enter(inst, h, f, &args, fuel);\n    let all = h.g;\n    push_str(&mut h.out, b"#all ");\n    say(h, all);\n    match given {\n        Ok(data) => {\n            push_str'))
