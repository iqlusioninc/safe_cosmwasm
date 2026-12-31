//! Modules made by hand for each rule, at its limit and just past it. Each verdict and its kind has to be that of cosmwasm-vm.
#![allow(
    missing_docs,
    deprecated,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

mod common;

use common::{Both, Parts, Theirs, Wasmc, all, compare, theirs, theirs_unchecked, unchecked};
use cw_admission::{Entry, Function, Limits, Reason, admit, describe, shim};

struct Case {
    name: String,
    wasm: Vec<u8>,
    want: Both,
}

fn case(name: impl Into<String>, wasm: Vec<u8>, want: Both) -> Case {
    Case {
        name: name.into(),
        wasm,
        want,
    }
}

/// `n` functions with this declaration
fn functions(n: usize, what: &str) -> String {
    format!("(func {what})").repeat(n)
}

fn custom(wasm: &mut Vec<u8>, name: &str, data: &[u8]) {
    let mut body = Vec::new();
    wasm_encoder::Encode::encode(name, &mut body);
    body.extend_from_slice(data);
    wasm.push(0);
    wasm_encoder::Encode::encode(body.as_slice(), wasm);
}

const SIGNATURE_AND_OTHER_IMPORTS: [(&str, &str); 24] = [
    ("abort", "(param i32)"),
    ("db_read", "(param i32) (result i32)"),
    ("db_write", "(param i32 i32)"),
    ("db_remove", "(param i32)"),
    ("addr_validate", "(param i32) (result i32)"),
    ("addr_canonicalize", "(param i32 i32) (result i32)"),
    ("addr_humanize", "(param i32 i32) (result i32)"),
    ("bls12_381_aggregate_g1", "(param i32 i32) (result i32)"),
    ("bls12_381_aggregate_g2", "(param i32 i32) (result i32)"),
    (
        "bls12_381_pairing_equality",
        "(param i32 i32 i32 i32) (result i32)",
    ),
    (
        "bls12_381_hash_to_g1",
        "(param i32 i32 i32 i32) (result i32)",
    ),
    (
        "bls12_381_hash_to_g2",
        "(param i32 i32 i32 i32) (result i32)",
    ),
    ("secp256k1_verify", "(param i32 i32 i32) (result i32)"),
    (
        "secp256k1_recover_pubkey",
        "(param i32 i32 i32) (result i64)",
    ),
    ("secp256r1_verify", "(param i32 i32 i32) (result i32)"),
    (
        "secp256r1_recover_pubkey",
        "(param i32 i32 i32) (result i64)",
    ),
    ("ed25519_verify", "(param i32 i32 i32) (result i32)"),
    ("ed25519_batch_verify", "(param i32 i32 i32) (result i32)"),
    ("debug", "(param i32)"),
    ("query_chain", "(param i32) (result i32)"),
    ("db_scan", "(param i32 i32 i32) (result i32)"),
    ("db_next", "(param i32) (result i32)"),
    ("db_next_key", "(param i32) (result i32)"),
    ("db_next_value", "(param i32) (result i32)"),
];

/// The rules of cosmwasm-vm, 1 to 10
fn rules() -> Vec<Case> {
    use Both::{Refuse, Take};
    use Reason::*;
    let mut out = vec![case("the usual module", Parts::default().wasm(), Take)];
    let mut add = |name: &str, want: Both, change: &dyn Fn(&mut Parts)| {
        out.push(case(name, Parts::with(change), want))
    };

    // 3
    add("a table of 2500", Take, &|p| {
        p.table = "(table 2500 2500 funcref)".into()
    });
    add("a table of 0 to 2500", Take, &|p| {
        p.table = "(table 0 2500 funcref)".into()
    });
    add("a table of 2501", Refuse(Table), &|p| {
        p.table = "(table 2501 2501 funcref)".into()
    });
    add("a table of 0 to 2501", Refuse(Table), &|p| {
        p.table = "(table 0 2501 funcref)".into()
    });
    add("a table without a maximum", Refuse(Table), &|p| {
        p.table = "(table 1 funcref)".into()
    });
    add("a table of 0 without a maximum", Refuse(Table), &|p| {
        p.table = "(table 0 funcref)".into()
    });
    // Without the proposal for reference types a second table isn't valid.
    add("two tables", Refuse(Invalid), &|p| {
        p.table = "(table 1 1 funcref) (table 1 1 funcref)".into()
    });
    // 4
    add("a memory of 0 pages", Take, &|p| {
        p.memory = "(memory 0)".into()
    });
    add("a memory of 512 pages", Take, &|p| {
        p.memory = "(memory 512)".into()
    });
    add("a memory of 513 pages", Refuse(Memory), &|p| {
        p.memory = "(memory 513)".into()
    });
    add("a memory of 65536 pages", Refuse(Memory), &|p| {
        p.memory = "(memory 65536)".into()
    });
    add("a memory with a maximum", Refuse(Memory), &|p| {
        p.memory = "(memory 1 512)".into()
    });
    add("no memory", Refuse(Memory), &|p| p.memory.clear());
    add("two memories", Refuse(Invalid), &|p| {
        p.memory = "(memory 1) (memory 1)".into()
    });
    // 5
    let version = |v: &str| format!("(export \"interface_version_{v}\" (func $none))");
    add("no version", Refuse(InterfaceVersion), &|p| {
        p.version.clear()
    });
    for v in ["", "7", "9", "08", "8 "] {
        add(&format!("version {v:?}"), Refuse(InterfaceVersion), &|p| {
            p.version = version(v)
        });
    }
    add("versions 7 and 8", Refuse(InterfaceVersion), &|p| {
        p.version = version("7") + &version("8")
    });
    add("version 8 twice", Refuse(InterfaceVersion), &|p| {
        p.version = version("8") + &version("8b")
    });
    add("a memory named for a version", Take, &|p| {
        p.version = version("8") + "(export \"interface_version_9\" (memory 0))"
    });
    add(
        "only a memory named for the version",
        Refuse(InterfaceVersion),
        &|p| p.version = "(export \"interface_version_8\" (memory 0))".into(),
    );
    // 6
    add("no allocate", Refuse(Exports), &|p| {
        p.needed = "(export \"deallocate\" (func $deallocate))".into()
    });
    add("no deallocate", Refuse(Exports), &|p| {
        p.needed = "(export \"allocate\" (func $allocate))".into()
    });
    add("neither", Refuse(Exports), &|p| p.needed.clear());
    add("a memory named allocate", Refuse(Exports), &|p| {
        p.needed =
            "(export \"allocate\" (memory 0)) (export \"deallocate\" (func $deallocate))".into()
    });
    // 7
    for (name, ty) in SIGNATURE_AND_OTHER_IMPORTS {
        add(&format!("the import {name}"), Take, &|p| {
            p.imports = format!("(import \"env\" \"{name}\" (func {ty}))")
        });
    }
    let read = r#"(import "env" "db_read" (func (param i32) (result i32)))"#;
    add("100 imports", Take, &|p| p.imports = read.repeat(100));
    add("101 imports", Refuse(Imports), &|p| {
        p.imports = read.repeat(101)
    });
    for (module, name) in [
        ("env", "db_reads"),
        ("env", ""),
        ("", "db_read"),
        ("env2", "db_read"),
        ("ENV", "db_read"),
        ("wasi_snapshot_preview1", "fd_write"),
    ] {
        add(
            &format!("the import {module}.{name}"),
            Refuse(Imports),
            &|p| p.imports = format!("(import \"{module}\" \"{name}\" (func))"),
        );
    }
    add("a global as an import", Refuse(Imports), &|p| {
        p.imports = r#"(import "env" "db_read" (global i32))"#.into()
    });
    add("a table as an import", Refuse(Imports), &|p| {
        p.imports = r#"(import "env" "db_read" (table 1 1 funcref))"#.into()
    });
    add("the only memory as an import", Refuse(Memory), &|p| {
        p.imports = r#"(import "env" "memory" (memory 1))"#.into();
        p.memory.clear();
    });
    // 8
    let requires = |x: &str| format!("(export \"requires_{x}\" (func $none))");
    add("every capability", Take, &|p| {
        p.capabilities = Limits::default()
            .capabilities
            .iter()
            .map(|x| requires(x))
            .collect()
    });
    add("another capability", Refuse(Capabilities), &|p| {
        p.capabilities = requires("staking") + &requires("token_factory")
    });
    add("a capability in capitals", Refuse(Capabilities), &|p| {
        p.capabilities = requires("Staking")
    });
    add("a capability without a name", Take, &|p| {
        p.capabilities = requires("")
    });
    add("a memory named for a capability", Take, &|p| {
        p.capabilities = "(export \"requires_x\" (memory 0))".into()
    });
    // 9. The usual module has 4 functions with 5 parameters in all.
    add("20000 functions", Take, &|p| {
        p.more += &functions(19_996, "")
    });
    add("20001 functions", Refuse(Functions), &|p| {
        p.more += &functions(19_997, "")
    });
    add("20000 functions and an import", Take, &|p| {
        p.imports = read.into();
        p.more += &functions(19_996, "");
    });
    let i32s = |n: usize| "i32 ".repeat(n);
    add("100 parameters", Take, &|p| {
        p.more += &format!("(func (param {}))", i32s(100))
    });
    add("101 parameters", Refuse(Functions), &|p| {
        p.more += &format!("(func (param {}))", i32s(101))
    });
    add(
        "101 parameters of a type that nothing has",
        Refuse(Functions),
        &|p| p.more += &format!("(type (func (param {})))", i32s(101)),
    );
    add(
        "2 results of a type that nothing has",
        Refuse(Functions),
        &|p| p.more += "(type (func (result i32 i32)))",
    );
    add("2 results", Refuse(Functions), &|p| {
        p.more += "(func (result i32 i32) i32.const 0 i32.const 0)"
    });
    let many = |last: usize| {
        functions(99, &format!("(param {})", i32s(100))) + &format!("(func (param {}))", i32s(last))
    };
    add("10000 parameters in all", Take, &|p| p.more += &many(95));
    add("10001 parameters in all", Refuse(Functions), &|p| {
        p.more += &many(96)
    });
    add("100 locals", Take, &|p| {
        p.more += &format!("(func (local {}))", i32s(100))
    });
    add("100 locals and 100 parameters", Take, &|p| {
        p.more += &format!("(func (param {0}) (local {0}))", i32s(100))
    });
    add("101 locals", Refuse(Functions), &|p| {
        p.more += &format!("(func (local {}))", i32s(101))
    });
    add("101 locals of 2 types", Refuse(Functions), &|p| {
        p.more += &format!("(func (local {}) (local i64))", i32s(100))
    });
    add("10000 locals in all", Take, &|p| {
        p.more += &functions(100, &format!("(local {})", i32s(100)))
    });
    add("10001 locals in all", Refuse(Functions), &|p| {
        p.more += &(functions(100, &format!("(local {})", i32s(100))) + "(func (local i32))")
    });

    // 2 and 10: everything that is newer than what cosmwasm-vm takes
    for (name, code) in LATER {
        add(name, Refuse(Invalid), &|p| p.more += code);
    }
    for (name, code) in ALLOWED {
        add(name, Take, &|p| p.more += code);
    }
    add("a body of the wrong type", Refuse(Invalid), &|p| {
        p.more += "(func (result i32) i64.const 0)"
    });
    add("a body that uses what isn't there", Refuse(Invalid), &|p| {
        p.more += "(func (result i32) i32.add)"
    });
    add("a call of no function", Refuse(Invalid), &|p| {
        p.more += "(func call 99)"
    });
    add("two exports of a name", Refuse(Invalid), &|p| {
        p.more += "(export \"a\" (func 0)) (export \"a\" (func 1))"
    });
    // Bodies are checked after everything else, so another rule comes first.
    add(
        "a bad body and no version",
        Refuse(InterfaceVersion),
        &|p| {
            p.version.clear();
            p.more += "(func (result i32) i64.const 0)";
        },
    );
    add("a bad body and 101 locals", Refuse(Functions), &|p| {
        p.more += &format!("(func (result i32) (local {}) i64.const 0)", i32s(101))
    });

    // The migrate version, 2
    for (text, want) in [
        ("42", Take),
        ("0", Take),
        ("+7", Take),
        ("007", Take),
        ("18446744073709551615", Take),
        ("18446744073709551616", Refuse(Invalid)),
        ("", Refuse(Invalid)),
        ("-1", Refuse(Invalid)),
        ("1 ", Refuse(Invalid)),
        ("x", Refuse(Invalid)),
        ("\u{661}", Refuse(Invalid)),
    ] {
        let mut wasm = Parts::default().wasm();
        custom(&mut wasm, "cw_migrate_version", text.as_bytes());
        out.push(case(format!("the migrate version {text:?}"), wasm, want));
    }
    let mut wasm = Parts::default().wasm();
    custom(&mut wasm, "cw_migrate_version", &[0xff]);
    out.push(case(
        "a migrate version that isn't UTF-8",
        wasm,
        Refuse(Invalid),
    ));
    let mut wasm = Parts::default().wasm();
    custom(&mut wasm, "name", &[1, 200, 3]);
    out.push(case("a bad section with names", wasm, Take));

    // 1
    let limit = Limits::default().max_size.unwrap();
    for size in [limit, limit + 1] {
        let mut wasm = Parts::default().wasm();
        // The section takes 1 byte for its number, 3 for its size and 2 for its name.
        let rest = size - wasm.len() - 6;
        custom(&mut wasm, "x", &vec![0; rest]);
        assert_eq!(wasm.len(), size);
        out.push(case(
            format!("{size} bytes"),
            wasm,
            if size > limit { Refuse(TooLarge) } else { Take },
        ));
    }
    out.push(case("no bytes", vec![], Refuse(Invalid)));
    out.push(case(
        "only the header",
        b"\0asm\x01\0\0\0".to_vec(),
        Refuse(Memory),
    ));
    out.push(case(
        "a component",
        b"\0asm\x0d\0\x01\0".to_vec(),
        Refuse(Invalid),
    ));
    out
}

/// Features that cosmwasm-vm doesn't have. The first part of the list is what an unchecked module gets as far as the gatekeeper with.
const LATER: [(&str, &str); 26] = [
    (
        "memory.copy",
        "(func i32.const 0 i32.const 0 i32.const 0 memory.copy)",
    ),
    (
        "memory.fill",
        "(func i32.const 0 i32.const 0 i32.const 0 memory.fill)",
    ),
    ("ref.null", "(func ref.null func drop)"),
    ("ref.is_null", "(func (result i32) unreachable ref.is_null)"),
    (
        "select with a type",
        "(func (result i32) i32.const 0 i32.const 0 i32.const 0 select (result i32))",
    ),
    ("i32x4.splat", "(func i32.const 0 i32x4.splat drop)"),
    ("v128.const", "(func v128.const i64x2 0 0 drop)"),
    ("i32.atomic.load", "(func i32.const 0 i32.atomic.load drop)"),
    ("atomic.fence", "(func atomic.fence)"),
    ("a passive data segment", "(data \"x\")"),
    (
        "memory.init",
        "(data $d \"x\") (func i32.const 0 i32.const 0 i32.const 0 memory.init $d)",
    ),
    ("a passive element segment", "(elem func $none)"),
    ("a declared element segment", "(elem declare func $none)"),
    ("a local that is a reference", "(func (local funcref))"),
    ("a local that is a vector", "(func (local v128))"),
    (
        "a block that gives a reference",
        "(func block (result funcref) unreachable end drop)",
    ),
    (
        "a global that is a reference",
        "(global funcref (ref.null func))",
    ),
    (
        "a global that adds",
        "(global i32 (i32.add (i32.const 1) (i32.const 1)))",
    ),
    (
        "a global that takes another",
        "(global $a i32 (i32.const 1)) (global i32 (global.get $a))",
    ),
    ("return_call", "(func return_call $none)"),
    ("throw", "(tag $t) (func throw $t)"),
    ("try_table", "(func try_table end)"),
    (
        "i8x16.relaxed_swizzle",
        "(func v128.const i64x2 0 0 v128.const i64x2 0 0 i8x16.relaxed_swizzle drop)",
    ),
    (
        "i64.add128",
        "(func i64.const 0 i64.const 0 i64.const 0 i64.const 0 i64.add128 drop drop)",
    ),
    ("struct", "(type (struct))"),
    ("a second memory of 64 bits", "(memory i64 1)"),
];

const ALLOWED: [(&str, &str); 9] = [
    (
        "sign extension",
        "(func (result i64) i64.const 1 i64.extend32_s)",
    ),
    (
        "saturating conversion",
        "(func (result i64) f64.const 1 i64.trunc_sat_f64_u)",
    ),
    ("floats", "(func (result f32) f32.const 1 f32.sqrt)"),
    (
        "an exported global that changes",
        "(global (export \"g\") (mut i32) (i32.const 1))",
    ),
    (
        "a block with 2 parameters",
        "(func i32.const 0 i32.const 0 block (param i32 i32) drop drop end)",
    ),
    (
        "a loop with 1 parameter",
        "(func i32.const 0 loop (param i32) drop i32.const 0 i32.const 0 br_if 0 drop end)",
    ),
    (
        "a loop with 2 parameters without a branch",
        "(func i32.const 0 i32.const 0 loop (param i32 i32) drop drop end)",
    ),
    (
        "a branch in dead code",
        "(func i32.const 0 i32.const 0 loop (param i32 i32) unreachable br 0 end)",
    ),
    ("br_table", "(func block i32.const 9 br_table 0 1 0 end)"),
];

/// What only the compiled engine refuses, 11, next to what it takes
fn engine() -> Vec<Case> {
    use Both::{OnlyTheyTake, Take};
    let mut out = Vec::new();
    let mut add = |name: &str, want: Both, change: &dyn Fn(&mut Parts)| {
        out.push(case(name, Parts::with(change), want))
    };
    add("a start function", OnlyTheyTake, &|p| {
        p.more += "(start $none)"
    });
    for (name, ty) in SIGNATURE_AND_OTHER_IMPORTS {
        for other in [
            ty.replacen("i32", "i64", 1),
            ty.replacen("(param ", "(param i32 ", 1),
            format!("{} (result i32)", ty.split(" (result").next().unwrap()),
            "".into(),
        ] {
            let want = if other == ty { Take } else { OnlyTheyTake };
            add(&format!("the import {name} {other}"), want, &|p| {
                p.imports = format!("(import \"env\" \"{name}\" (func {other}))")
            });
        }
    }
    let globals = |n: usize| "(global i32 (i32.const 0))".repeat(n);
    add("8190 globals", Take, &|p| p.more += &globals(8190));
    add("8191 globals", OnlyTheyTake, &|p| p.more += &globals(8191));
    let around = |code: &str| {
        format!("(func (param i32) i32.const 0 i32.const 0 loop (param i32 i32) {code} end)")
    };
    add("a br with 2 values", OnlyTheyTake, &|p| {
        p.more += &around("br 0")
    });
    add("a br_if with 2 values", OnlyTheyTake, &|p| {
        p.more += &around("local.get 0 br_if 0 drop drop")
    });
    add("a br_table with 2 values", OnlyTheyTake, &|p| {
        p.more += &around("local.get 0 br_table 0 0")
    });
    add("a br out of a block in such a loop", Take, &|p| {
        p.more += &around("drop drop block br 0 end")
    });
    add("a br with 2 values from a block", OnlyTheyTake, &|p| {
        p.more += &around("drop drop block i32.const 0 i32.const 0 br 1 end")
    });
    let entry = |n: usize| {
        format!(
            "(func (export \"execute\") (param {}) (result i32) i32.const 0)",
            "i32 ".repeat(n)
        )
    };
    add("an entry point with 3 arguments", Take, &|p| {
        p.more = entry(3)
    });
    add("an entry point with 4 arguments", OnlyTheyTake, &|p| {
        p.more = entry(4)
    });
    add("another export with 4 arguments", Take, &|p| {
        p.more += "(func (export \"other\") (param i32 i32 i32 i32))"
    });
    add("allocate with 4 arguments", OnlyTheyTake, &|p| {
        p.needed = "(func (export \"allocate\") (param i32 i32 i32 i32)) (export \"deallocate\" (func $deallocate))".into()
    });
    add("an entry point that is an import", OnlyTheyTake, &|p| {
        p.imports =
            r#"(import "env" "db_scan" (func $scan (param i32 i32 i32) (result i32)))"#.into();
        p.more = "(export \"execute\" (func $scan))".into();
    });
    add("another export that is an import", Take, &|p| {
        p.imports =
            r#"(import "env" "db_scan" (func $scan (param i32 i32 i32) (result i32)))"#.into();
        p.more += "(export \"other\" (func $scan))";
    });
    add("data up to the end of the memory", Take, &|p| {
        p.more += "(data (i32.const 65535) \"x\")"
    });
    add("data past the end of the memory", OnlyTheyTake, &|p| {
        p.more += "(data (i32.const 65536) \"x\")"
    });
    add("no data at the end of the memory", Take, &|p| {
        p.more += "(data (i32.const 65536) \"\")"
    });
    add("no data past the end of the memory", OnlyTheyTake, &|p| {
        p.more += "(data (i32.const 65537) \"\")"
    });
    add("data at a negative place", OnlyTheyTake, &|p| {
        p.more += "(data (i32.const -1) \"\")"
    });
    let table = |p: &mut Parts, at: i32| {
        p.table = "(table 3 10 funcref)".into();
        p.more += &format!("(elem (i32.const {at}) $none $allocate)");
    };
    add("functions up to the end of the table", Take, &|p| {
        table(p, 1)
    });
    add("functions past the end of the table", OnlyTheyTake, &|p| {
        table(p, 2)
    });
    let deep = |n: usize| format!("(func {} unreachable)", "i32.const 0 ".repeat(n));
    add("a frame of 65557 words", OnlyTheyTake, &|p| {
        p.more += &deep(65_556)
    });
    // What takes `wasmc` too long: this function has a frame of n + 1 words and n + 2 instructions, and the usual ones add 19 to the product.
    add("500 million words times instructions", Take, &|p| {
        p.more += &deep(22_359)
    });
    add("more words times instructions", OnlyTheyTake, &|p| {
        p.more += &deep(22_360)
    });
    add("a deep stack in dead code", Take, &|p| {
        p.more += &format!(
            "(func unreachable {} unreachable)",
            "i32.const 0 ".repeat(30_000)
        )
    });
    // The usual module has 4 types and 6 instructions. Its type () is the first of these.
    let types = |n: usize, code: &str| {
        format!(
            "{} (func {code})",
            (0..n)
                .map(|k| format!("(type $t{k} (func))"))
                .collect::<String>()
        )
    };
    let nops = |n: usize| "nop ".repeat(n);
    add("250 million types times instructions", Take, &|p| {
        p.more += &types(9_997, &nops(24_993))
    });
    add("more types times instructions", OnlyTheyTake, &|p| {
        p.more += &types(9_997, &nops(24_994))
    });
    let calls = |n: usize| {
        types(
            n,
            &(0..n)
                .map(|k| format!("i32.const 0 call_indirect (type $t{k}) "))
                .collect::<String>(),
        )
    };
    add("a full table and 40 types", Take, &|p| {
        p.table = "(table 2500 2500 funcref)".into();
        p.more += &calls(40);
    });
    add("a full table and 41 types", OnlyTheyTake, &|p| {
        p.table = "(table 2500 2500 funcref)".into();
        p.more += &calls(41);
    });
    let branches = |n: usize| {
        format!(
            "(func block i32.const 0 br_table {} end)",
            "0 ".repeat(n + 1)
        )
    };
    add("a br_table of 1024", Take, &|p| p.more += &branches(1024));
    add("a br_table of 1025", OnlyTheyTake, &|p| {
        p.more += &branches(1025)
    });
    out
}

/// Checks the cases, and says all that went wrong
fn check(cases: &[Case]) {
    let limits = Limits::default();
    let wrong: Vec<String> = all(cases, |c| match compare(&c.wasm, &limits) {
        Ok(both) if both == c.want => None,
        other => Some(format!(
            "{}: {other:?}, not {:?}. We say {:?}",
            c.name,
            c.want,
            admit(&c.wasm, &limits).map(drop)
        )),
    })
    .into_iter()
    .flatten()
    .collect();
    println!("{} modules, {} wrong", cases.len(), wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn each_rule() {
    check(&rules());
}

#[test]
fn only_the_engine_refuses() {
    check(&engine());
}

/// Every two rules broken together, to have the order of the checks
#[test]
fn the_first_of_two_rules() {
    let i32s = "i32 ".repeat(101);
    let long = format!("(func (param {i32s}))");
    type Break = Box<dyn Fn(&mut Parts)>;
    let breaks: [(&str, Break); 10] = [
        (
            "a table without a maximum",
            Box::new(|p| p.table = "(table 1 funcref)".into()),
        ),
        (
            "a memory with a maximum",
            Box::new(|p| p.memory = "(memory 1 2)".into()),
        ),
        ("no version", Box::new(|p| p.version.clear())),
        ("no allocate", Box::new(|p| p.needed.clear())),
        (
            "an unknown import",
            Box::new(|p| p.imports = "(import \"env\" \"x\" (func))".into()),
        ),
        (
            "a capability",
            Box::new(|p| p.capabilities = "(export \"requires_x\" (func $none))".into()),
        ),
        ("101 parameters", Box::new(move |p| p.more += &long)),
        (
            "a bad body",
            Box::new(|p| p.more += "(func (result i32) i64.const 0)"),
        ),
        (
            "a later feature",
            Box::new(|p| p.more += "(func atomic.fence)"),
        ),
        ("a start function", Box::new(|p| p.more += "(start $none)")),
    ];
    let limits = Limits::default();
    let mut wrong = Vec::new();
    let mut tried = 0;
    for (a, (first, f)) in breaks.iter().enumerate() {
        for (second, g) in breaks.iter().skip(a + 1) {
            let wasm = Parts::with(|p| {
                f(p);
                g(p);
            });
            tried += 1;
            if let Err(e) = compare(&wasm, &limits) {
                wrong.push(format!("{first} and {second}: {e}"));
            }
        }
    }
    println!("{tried} pairs, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A module that the chain took before skips the limits, in cosmwasm-vm too.
#[test]
fn unchecked_modules() {
    let limits = Limits::default();
    let mut counts = std::collections::BTreeMap::new();
    let cases: Vec<Case> = rules().into_iter().chain(engine()).collect();
    for (c, both) in cases.iter().zip(all(&cases, |c| unchecked(&c.wasm))) {
        *counts
            .entry(both.unwrap_or_else(|e| panic!("{}: {e}", c.name)))
            .or_insert(0) += 1;
    }
    println!("{counts:?}");
    let old = Parts::with(|p| p.version = "(export \"interface_version_7\" (func $none))".into());
    assert_eq!(
        admit(&old, &limits).unwrap_err().reason,
        Reason::InterfaceVersion
    );
    assert!(describe(&old).is_ok());
    // The gatekeeper refuses these, once the whole module is valid with the features of wasmer.
    for (name, code) in LATER.iter().take(9) {
        let wasm = Parts::and(code);
        assert_eq!(
            describe(&wasm).unwrap_err().reason,
            Reason::Feature,
            "{name}"
        );
        assert!(
            matches!(
                theirs_unchecked(&wasm),
                Theirs::Uncompiled(Reason::Feature, _)
            ),
            "{name}"
        );
    }
    assert!(
        describe(&Parts::with(|p| p.needed.clear())).is_err(),
        "the host needs allocate"
    );
}

/// `call_indirect`, `memory.size` and loads can name table or memory 0 in a longer way, which only newer features allow.
#[test]
fn longer_numbers_of_the_table_and_memory() {
    let change = |code: &str, from: &[u8], to: &[u8]| {
        let mut wasm = Parts::with(|p| {
            p.table = "(table 1 1 funcref)".into();
            p.more += code;
        });
        let at = wasm.windows(from.len()).rposition(|w| w == from).unwrap();
        assert_eq!(from.len(), to.len());
        wasm[at..at + from.len()].copy_from_slice(to);
        wasm
    };
    let limits = Limits::default();
    // After the index of the type come the table's number and a nop.
    let table = change(
        "(type $t (func)) (func i32.const 0 call_indirect (type $t) nop)",
        &[0x11, 0, 0, 1],
        &[0x11, 0, 0x80, 0],
    );
    assert_eq!(compare(&table, &limits), Ok(Both::Refuse(Reason::Invalid)));
    assert_eq!(unchecked(&table), Ok(Both::Take));
    let size = change(
        "(func memory.size nop drop)",
        &[0x3f, 0, 1],
        &[0x3f, 0x80, 0],
    );
    assert_eq!(compare(&size, &limits), Ok(Both::Refuse(Reason::Invalid)));
    assert_eq!(unchecked(&size), Ok(Both::OnlyTheyTake));
    let load = change(
        "(func i32.const 0 i32.load offset=1 nop drop)",
        &[0x28, 2, 1, 1],
        &[0x28, 0x42, 0, 1],
    );
    assert_eq!(compare(&load, &limits), Ok(Both::Refuse(Reason::Invalid)));
    assert_eq!(unchecked(&load), Ok(Both::OnlyTheyTake));
}

/// Other limits than the usual ones
#[test]
fn limits_are_those_given() {
    let wasm = Parts::with(|p| p.capabilities = "(export \"requires_mine\" (func $none))".into());
    let mut limits = Limits::default();
    assert_eq!(
        admit(&wasm, &limits).unwrap_err().reason,
        Reason::Capabilities
    );
    limits.capabilities.insert("mine".into());
    assert_eq!(admit(&wasm, &limits).unwrap().capabilities, ["mine"]);
    assert_eq!(theirs(&wasm, &limits), Theirs::Takes);
    limits.max_size = Some(wasm.len());
    assert!(admit(&wasm, &limits).is_ok());
    limits.max_size = Some(wasm.len() - 1);
    assert_eq!(admit(&wasm, &limits).unwrap_err().reason, Reason::TooLarge);
    limits.max_size = None;
    assert!(admit(&wasm, &limits).is_ok());
}

#[test]
fn osmosis_v33_limits() {
    let default = Limits::default();
    let osmo = Limits::osmosis_v33();

    // Size > 800 KiB and up to 3 MiB
    let mut big = Parts::default().wasm();
    let target = 1_552_529usize;
    let rest = target - big.len() - 6;
    custom(&mut big, "x", &vec![0; rest]);
    assert_eq!(big.len(), target);
    assert_eq!(admit(&big, &default).unwrap_err().reason, Reason::TooLarge);
    assert!(admit(&big, &osmo).is_ok());

    let mut too_big = Parts::default().wasm();
    let max_osmo = 3 * 1024 * 1024;
    let rest = max_osmo + 1 - too_big.len() - 6;
    custom(&mut too_big, "x", &vec![0; rest]);
    assert_eq!(
        admit(&too_big, &osmo).unwrap_err().reason,
        Reason::TooLarge
    );

    // > 100 locals/fn (up to 283+) and > 10,000 total locals
    let many_locals = Parts::and(&format!(
        "(func (local {}))",
        "i32 ".repeat(283)
    ));
    assert_eq!(
        admit(&many_locals, &default).unwrap_err().reason,
        Reason::Functions
    );
    assert!(admit(&many_locals, &osmo).is_ok());

    let many_total_locals = Parts::and(&functions(101, &format!("(local {})", "i32 ".repeat(100))));
    assert_eq!(
        admit(&many_total_locals, &default).unwrap_err().reason,
        Reason::Functions
    );
    assert!(admit(&many_total_locals, &osmo).is_ok());

    // Capability "osmosis"
    let needs_osmo =
        Parts::with(|p| p.capabilities = r#"(export "requires_osmosis" (func $none))"#.into());
    assert_eq!(
        admit(&needs_osmo, &default).unwrap_err().reason,
        Reason::Capabilities
    );
    assert_eq!(admit(&needs_osmo, &osmo).unwrap().capabilities, ["osmosis"]);
}

#[test]
fn bulk_memory_and_table_ops_rejected() {
    let osmo = Limits::osmosis_v33();
    let cases = [
        (
            "memory.copy",
            Parts::and("(func i32.const 0 i32.const 0 i32.const 0 memory.copy)"),
        ),
        (
            "memory.fill",
            Parts::and("(func i32.const 0 i32.const 0 i32.const 0 memory.fill)"),
        ),
        (
            "table.grow",
            Parts::with(|p| {
                p.table = "(table 1 10 funcref)".into();
                p.more += "(func ref.null func i32.const 1 table.grow drop)";
            }),
        ),
        (
            "table.fill",
            Parts::with(|p| {
                p.table = "(table 1 10 funcref)".into();
                p.more += "(func i32.const 0 ref.null func i32.const 1 table.fill)";
            }),
        ),
    ];
    for (name, wasm) in cases {
        assert_eq!(
            admit(&wasm, &osmo).unwrap_err().reason,
            Reason::Invalid,
            "admit should reject {name}"
        );
        assert_eq!(
            describe(&wasm).unwrap_err().reason,
            Reason::Feature,
            "describe/gatekeeper should reject {name}"
        );
    }
}

#[test]
fn the_report() {
    let mut wasm = Parts::with(|p| {
        p.imports = r#"(import "env" "abort" (func (param i32))) (import "env" "ed25519_verify" (func (param i32 i32 i32) (result i32)))
            (import "env" "secp256k1_verify" (func (param i32 i32 i32) (result i32)))"#
            .into();
        p.capabilities =
            r#"(export "requires_staking" (func $none)) (export "requires_iterator" (func $none))"#
                .into();
        for e in Entry::ALL {
            let params = if matches!(e, Entry::Instantiate | Entry::Execute) {
                "i32 i32 i32"
            } else {
                "i32 i32"
            };
            if e == Entry::Instantiate {
                p.more.clear();
            }
            p.more += &format!(
                "(func (export \"{}\") (param {params}) (result i32) i32.const 0)",
                e.name()
            );
        }
    });
    custom(&mut wasm, "cw_migrate_version", b"42");
    let report = admit(&wasm, &Limits::default()).unwrap();
    assert_eq!(
        report.entries,
        Entry::ALL.map(|e| (e, if e.code() < 2 { 3 } else { 2 }))
    );
    assert_eq!(report.capabilities, ["iterator", "staking"]);
    assert!(report.has_ibc && report.abort);
    assert_eq!(report.migrate_version, Some(42));
    assert_eq!(
        report.signatures,
        [Function::Secp256k1Verify, Function::Ed25519Verify]
    );
    let code: String = report.code.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(code, cosmwasm_std::Checksum::generate(&wasm).to_hex());
}

/// All that `admit` takes `wasmc` compiles whole, and of what it refuses for the engine `wasmc` refuses or leaves out something.
#[test]
#[ignore = "needs the compiler in CW_WASMC"]
fn wasmc_agrees() {
    let wasmc = Wasmc::new("rules");
    let cases: Vec<Case> = rules()
        .into_iter()
        .chain(engine())
        .filter(|c| matches!(c.want, Both::Take | Both::OnlyTheyTake))
        // `wasmc` takes more than two minutes for each of its functions. `README.md` has what it says of frames of this size.
        .filter(|c| c.name != "a frame of 65557 words")
        .collect();
    let limits = Limits::default();
    let wrong: Vec<String> = all(&cases, |c| {
        let complete = wasmc
            .takes_functions("execute", &c.wasm, |k, n| k < 10 || k + 10 >= n)
            .is_ok();
        (complete != admit(&c.wasm, &limits).is_ok())
            .then(|| format!("{}: wasmc takes all of it: {complete}", c.name))
    })
    .into_iter()
    .flatten()
    .collect();
    // These it takes, but it doesn't do what the module asks.
    println!(
        "{} modules, {} that wasmc takes and we refuse:\n{}",
        cases.len(),
        wrong.len(),
        wrong.join("\n")
    );
    let known = |w: &String| {
        w.starts_with("a start function")
            || is_own_limit(w)
            || w.starts_with("an entry point that is an import")
            || is_signature_type(w)
    };
    assert!(wrong.iter().all(known));
}

/// `wasmc` takes these if it has the time.
fn is_own_limit(name: &str) -> bool {
    [
        "more words times",
        "more types times",
        "a full table and 41",
        "a br_table of 1025",
    ]
    .iter()
    .any(|n| name.starts_with(n))
}

/// `wasmc` doesn't know the types of `abort` and the signature functions.
fn is_signature_type(name: &str) -> bool {
    name.strip_prefix("the import ").is_some_and(|n| {
        n.starts_with("abort") || Function::ALL.iter().any(|f| n.starts_with(f.name()))
    })
}

/// The shim changes only what it says, and the engine takes what comes out.
#[test]
fn shimmed_modules() {
    let plain = Parts::default().wasm();
    assert_eq!(shim(&plain), Ok(None));
    let all: String = SIGNATURE_AND_OTHER_IMPORTS
        .iter()
        .map(|(n, t)| format!("(import \"env\" \"{n}\" (func ${n} {t}))"))
        .collect();
    let calls: String = SIGNATURE_AND_OTHER_IMPORTS
        .iter()
        .map(|(n, t)| {
            let args = "i32.const 1 ".repeat(t.split(')').next().unwrap().matches("i32").count());
            format!(
                "{args} call ${n} {}",
                if t.contains("result") { "drop " } else { "" }
            )
        })
        .collect();
    let wasm = Parts::with(|p| {
        p.imports = all;
        p.table = "(table 4 4 funcref)".into();
        p.more += &format!(
            "(func {calls}) (elem (i32.const 1) $ed25519_verify $abort $bls12_381_hash_to_g2) (export \"other\" (func $secp256k1_verify))
             (data (i32.const 3) \"abc\")"
        );
    });
    let done = shim(&wasm).unwrap().unwrap();
    assert!(describe(&done).is_err(), "the imports have other types now");
    wasmparser::Validator::new().validate_all(&done).unwrap();
    let (before, after) = (Uses::of(&wasm), Uses::of(&done));
    let first = before.functions + 24;
    let to = |f: u32| {
        Function::ALL.iter().position(|x| {
            x.name()
                == SIGNATURE_AND_OTHER_IMPORTS
                    .get(f as usize)
                    .map_or("", |s| s.0)
        })
    };
    // The new functions stand in the order of the imports.
    let mut order: Vec<u32> = (0..24).filter(|f| to(*f).is_some()).collect();
    order.sort_unstable();
    let to = |f: &u32| {
        order
            .iter()
            .position(|x| x == f)
            .map_or(*f, |k| first + k as u32)
    };
    assert_eq!(after.functions, before.functions + 11);
    assert_eq!(
        after.exports,
        before.exports.iter().map(to).collect::<Vec<_>>()
    );
    assert_eq!(after.table, before.table.iter().map(to).collect::<Vec<_>>());
    let mut calls: Vec<u32> = before.calls.iter().map(to).collect();
    calls.extend(&order);
    assert_eq!(after.calls, calls);
    let codes: Vec<i64> = order
        .iter()
        .map(|f| {
            Function::ALL
                .iter()
                .find(|x| x.name() == SIGNATURE_AND_OTHER_IMPORTS[*f as usize].0)
                .unwrap()
                .code()
        })
        .map(|c| i64::from(c) << 32)
        .collect();
    assert_eq!(after.constants, codes);
    assert_eq!(cw_admission::shim_gas(3), 115 * 6 + 3220);
}

/// All uses of functions in a module
#[derive(Default)]
struct Uses {
    functions: u32,
    exports: Vec<u32>,
    table: Vec<u32>,
    calls: Vec<u32>,
    constants: Vec<i64>,
}

impl Uses {
    fn of(wasm: &[u8]) -> Self {
        use wasmparser::{ElementItems, ExternalKind, Operator, Parser, Payload};
        let mut out = Self::default();
        for p in Parser::new(0).parse_all(wasm) {
            match p.unwrap() {
                Payload::FunctionSection(f) => out.functions = f.count(),
                Payload::ExportSection(e) => {
                    out.exports = e
                        .into_iter()
                        .map(|e| e.unwrap())
                        .filter(|e| e.kind == ExternalKind::Func)
                        .map(|e| e.index)
                        .collect();
                }
                Payload::ElementSection(e) => {
                    for e in e {
                        let ElementItems::Functions(f) = e.unwrap().items else {
                            panic!()
                        };
                        out.table.extend(f.into_iter().map(|f| f.unwrap()));
                    }
                }
                Payload::CodeSectionEntry(body) => {
                    for op in body.get_operators_reader().unwrap() {
                        match op.unwrap() {
                            Operator::Call { function_index } => out.calls.push(function_index),
                            Operator::I64Const { value } => out.constants.push(value),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Prints what `wasmc` takes though cosmwasm-vm refuses it. `admit` refuses all of it, which `each_rule` checks.
#[test]
#[ignore = "needs the compiler in CW_WASMC"]
fn what_only_wasmc_takes() {
    let wasmc = Wasmc::new("others");
    let cases: Vec<Case> = rules()
        .into_iter()
        .filter(|c| matches!(c.want, Both::Refuse(_)))
        .collect();
    let results = all(&cases, |c| {
        let entry = wasmc.takes("execute", &c.wasm);
        // It says nothing of functions that it leaves out, so they are compiled one by one if the module can be taken apart.
        let whole = entry
            && std::panic::catch_unwind(|| {
                wasmc
                    .takes_functions("execute", &c.wasm, |k, n| k < 10 || k + 10 >= n)
                    .is_ok()
            })
            .unwrap_or(false);
        (entry, whole)
    });
    let named = |want: (bool, bool)| -> Vec<&str> {
        cases
            .iter()
            .zip(&results)
            .filter(|(_, r)| **r == want)
            .map(|(c, _)| c.name.as_str())
            .collect()
    };
    let (whole, part, none) = (
        named((true, true)),
        named((true, false)),
        named((false, false)),
    );
    println!("{} modules that cosmwasm-vm refuses", cases.len());
    println!(
        "wasmc takes {} whole:\n  {}",
        whole.len(),
        whole.join("\n  ")
    );
    println!(
        "and {} without some function:\n  {}",
        part.len(),
        part.join("\n  ")
    );
    println!("and refuses {}:\n  {}", none.len(), none.join("\n  "));
}
