//! `inspect <file.wasm> [function index]`: translation statistics, or a listing of one function.
use rir::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let func: Option<u32> = args.get(1).and_then(|a| a.parse().ok());
    let files = if func.is_some() { &args[..1] } else { &args[..] };
    println!("{:<26}{:>8}{:>9}{:>9}{:>7}{:>8}{:>7}{:>7}{:>7}{:>9}", "file", "wasm KB", "wasm ops", "rir ops", "ratio", "rir KB", "funcs", "frame", "block", "ms");
    for f in files {
        let wasm = std::fs::read(f).unwrap();
        let mut ops = 0;
        for p in wasmparser::Parser::new(0).parse_all(&wasm) {
            if let wasmparser::Payload::CodeSectionEntry(b) = p.unwrap() {
                ops += b.get_operators_reader().unwrap().into_iter().count();
            }
        }
        let t = std::time::Instant::now();
        let name = f.rsplit('/').next().unwrap();
        let m = match translate(&wasm, &Limits::default()) {
            Ok(m) => m,
            Err(e) => {
                println!("{name:<26}{e}");
                continue;
            }
        };
        let ms = t.elapsed().as_secs_f64() * 1e3;
        if let Some(func) = func {
            println!("{}", m.disasm(func));
            let p = validate(m, &Limits::default(), &CostTable::default()).unwrap();
            return print!("{}", p.lowered(func));
        }
        println!(
            "{name:<26}{:>8}{ops:>9}{:>9}{:>7.2}{:>8}{:>7}{:>7}{:>7}{ms:>9.1}",
            wasm.len() / 1000,
            m.code.len(),
            m.code.len() as f64 / ops as f64,
            m.encode().len() / 1000,
            m.funcs.len(),
            m.funcs.iter().map(|f| f.slots + f.outs).max().unwrap(),
            m.funcs.iter().flat_map(|f| &f.blocks).max().unwrap(),
        );
        validate(m, &Limits::default(), &CostTable::default()).unwrap();
    }
}
