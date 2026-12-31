//! The host's and `wasm-engine`'s job (`trial/runtime/wasm/src/job.rt`) and output.

use std::collections::BTreeMap;

use crate::config::from_hex;
use crate::state::Bytes;
use crate::{Entry, Fault, Prices};

/// The host counts messages by this, and has no other use for it. It is more than any run can send.
const FUEL: u64 = 1 << 62;
const STORAGE: u8 = 4;
const READ_ONLY: u8 = 8;
const CHAIN: u8 = 16;
const PRICED: u8 = 32;
/// Flag bit enabling cosmwasm-vm 2.2.11 legacy `ed25519_batch_verify` gas pricing.
pub(crate) const LEGACY_ED25519_BATCH: u8 = 128;

fn sized(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
}

fn head(wasm: &[u8], flags: u8) -> Vec<u8> {
    let mut out = b"WJOB".to_vec();
    sized(&mut out, wasm);
    sized(&mut out, b"");
    out.extend_from_slice(&512u32.to_le_bytes());
    out.push(flags);
    out.extend_from_slice(&0u64.to_le_bytes());
    out
}

/// A job with no calls, which only reads the module
pub(crate) fn empty(wasm: &[u8]) -> Vec<u8> {
    let mut out = head(wasm, 0);
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

fn push_prices(out: &mut Vec<u8>, p: &Prices, canonicalize: u64, humanize: u64) {
    for x in [
        p.read_flat,
        p.read_key,
        p.read_value,
        p.write_flat,
        p.write_key,
        p.write_value,
        p.remove_flat,
        p.remove_key,
        p.scan,
        p.next_flat,
        p.next_key,
        p.next_value,
        p.end,
        canonicalize,
        humanize,
    ] {
        out.extend_from_slice(&x.to_le_bytes());
    }
}

fn push_call(out: &mut Vec<u8>, entry: Entry, args: &[Vec<u8>], gas: u64) {
    out.extend_from_slice(&2u32.to_le_bytes());
    out.push(4);
    sized(out, entry.name().as_bytes());
    out.extend_from_slice(&(args.len() as u32).to_le_bytes());
    for a in args {
        sized(out, a);
    }
    out.extend_from_slice(&FUEL.to_le_bytes());
    out.extend_from_slice(&gas.to_le_bytes());
    out.push(3);
}

pub(crate) fn job(
    wasm: &[u8],
    entry: Entry,
    args: &[Vec<u8>],
    gas: u64,
    prices: &Prices,
    storage: &BTreeMap<Bytes, Bytes>,
) -> Vec<u8> {
    let flags = STORAGE
        | PRICED
        | if entry.read_only() { READ_ONLY } else { 0 }
        | if prices.legacy_ed25519_batch {
            LEGACY_ED25519_BATCH
        } else {
            0
        };
    let mut out = head(wasm, flags);
    out.extend_from_slice(&(storage.len() as u32).to_le_bytes());
    for (k, v) in storage {
        sized(&mut out, k);
        sized(&mut out, v);
    }
    // The last two are for addresses, which the relay answers in TwoProcess mode.
    push_prices(&mut out, prices, 0, 0);
    // No costs of answers, and two calls: the entry point, and writing out the storage
    out.extend_from_slice(&0u32.to_le_bytes());
    push_call(&mut out, entry, args, gas);
    out
}

/// Full `WJOB` for `BackendMode::Inside` (`wasm-engine`), including chain prefix, query answers, and costs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn full_job(
    wasm: &[u8],
    entry: Entry,
    args: &[Vec<u8>],
    gas: u64,
    prices: &Prices,
    prefix: &str,
    storage: &BTreeMap<Vec<u8>, Vec<u8>>,
    answers: &BTreeMap<Vec<u8>, Vec<u8>>,
    costs: &BTreeMap<Vec<u8>, u64>,
) -> Vec<u8> {
    let flags = STORAGE
        | CHAIN
        | PRICED
        | if entry.read_only() { READ_ONLY } else { 0 }
        | if prices.legacy_ed25519_batch {
            LEGACY_ED25519_BATCH
        } else {
            0
        };
    let mut out = head(wasm, flags);
    out.extend_from_slice(&(storage.len() as u32).to_le_bytes());
    for (k, v) in storage {
        sized(&mut out, k);
        sized(&mut out, v);
    }
    sized(&mut out, prefix.as_bytes());
    out.extend_from_slice(&(answers.len() as u32).to_le_bytes());
    for (k, v) in answers {
        sized(&mut out, k);
        sized(&mut out, v);
    }
    // Standard cosmwasm-vm 2.3.7 MockApi address costs (700_000 canonicalize, 560_000 humanize).
    push_prices(&mut out, prices, 700_000, 560_000);
    out.extend_from_slice(&(costs.len() as u32).to_le_bytes());
    for (k, cost) in costs {
        sized(&mut out, k);
        sized(&mut out, &cost.to_le_bytes());
    }
    push_call(&mut out, entry, args, gas);
    out
}

/// What the host or `wasm-engine` says of a run
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Said {
    pub end: Ended,
    pub gas: Option<u64>,
    pub storage: BTreeMap<Vec<u8>, Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    Reply(Vec<u8>),
    /// Native `abort <hex>` line from proved `host` / `wasm-engine` (`ABORT = 30`).
    Abort(Vec<u8>),
    Trap(String),
    /// The program ended by itself.
    Program,
    /// Pending `query_chain` request that wasn't in `answers`.
    Query(Vec<u8>),
    /// Pending BLS crypto request that wasn't in `crypto`.
    Crypto(Vec<u8>),
    /// Entry point doesn't exist on the module.
    NoSuchFunction,
}

pub(crate) fn read(output: &[u8]) -> Result<Said, Fault> {
    let bad = |line: &str| {
        Fault::Broken(format!(
            "the host says: {}",
            line.chars().take(200).collect::<String>()
        ))
    };
    let text = std::str::from_utf8(output).map_err(|_| bad("no text"))?;
    let mut lines = text.strip_suffix('\n').unwrap_or("").split('\n').peekable();
    let first = lines.next().unwrap_or_default();
    if first != "module: ok" {
        return Err(bad(first));
    }
    let line = lines.next().unwrap_or_default();
    let end = if let Some(reply) = line.strip_prefix("ok ") {
        Ended::Reply(from_hex(reply).ok_or_else(|| bad(line))?)
    } else if let Some(msg) = line.strip_prefix("abort ") {
        Ended::Abort(from_hex(msg).ok_or_else(|| bad(line))?)
    } else if let Some(why) = line.strip_prefix("trap: ") {
        Ended::Trap(why.into())
    } else if line == "ended" {
        Ended::Program
    } else if line == "error: no such function" {
        Ended::NoSuchFunction
    } else if let Some(n) = line.strip_prefix("gas ") {
        // When `query_chain` or `crypto` needs an answer, `gas <left>` comes right after `module: ok`,
        // followed by `query <hex>` or `crypto <hex>` (no trailing `ok`).
        let gas = Some(n.parse().map_err(|_| bad(n))?);
        let next = lines.next().unwrap_or_default();
        let req = if let Some(q) = next.strip_prefix("query ") {
            Ended::Query(from_hex(q).ok_or_else(|| bad(next))?)
        } else if let Some(c) = next.strip_prefix("crypto ") {
            Ended::Crypto(from_hex(c).ok_or_else(|| bad(next))?)
        } else {
            return Err(bad(next));
        };
        if lines.next().is_some() {
            return Err(bad("something after the request"));
        }
        return Ok(Said {
            end: req,
            gas,
            storage: BTreeMap::new(),
        });
    } else {
        return Err(bad(line));
    };
    let gas = match lines.peek().and_then(|l| l.strip_prefix("gas ")) {
        Some(n) => Some(n.parse().map_err(|_| bad(n))?),
        None => None,
    };
    if gas.is_some() {
        lines.next();
    }
    if let Some(next) = lines.peek().copied() {
        if let Some(q) = next.strip_prefix("query ") {
            let req = from_hex(q).ok_or_else(|| bad(next))?;
            lines.next();
            if lines.next().is_some() {
                return Err(bad("something after query"));
            }
            return Ok(Said {
                end: Ended::Query(req),
                gas,
                storage: BTreeMap::new(),
            });
        }
        if let Some(c) = next.strip_prefix("crypto ") {
            let req = from_hex(c).ok_or_else(|| bad(next))?;
            lines.next();
            if lines.next().is_some() {
                return Err(bad("something after crypto"));
            }
            return Ok(Said {
                end: Ended::Crypto(req),
                gas,
                storage: BTreeMap::new(),
            });
        }
    }
    let mut storage = BTreeMap::new();
    for line in lines.by_ref() {
        if line == "ok" {
            return if lines.next().is_none() {
                Ok(Said { end, gas, storage })
            } else {
                Err(bad("something after the end"))
            };
        }
        let entry = line
            .strip_prefix("entry ")
            .and_then(|l| l.split_once(' '))
            .and_then(|(k, v)| Some((from_hex(k)?, from_hex(v)?)));
        let Some((k, v)) = entry else {
            return Err(bad(line));
        };
        if storage.insert(k, v).is_some() {
            return Err(bad("a key twice"));
        }
    }
    if end == Ended::NoSuchFunction && lines.next().is_none() {
        return Ok(Said { end, gas, storage });
    }
    Err(bad("no end"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output() {
        let said = read(b"module: ok\nok 0102\ngas 7\nentry 61 62\nentry 63 \nok\n");
        let storage = BTreeMap::from([(b"a".to_vec(), b"b".to_vec()), (b"c".to_vec(), Vec::new())]);
        assert_eq!(
            said,
            Ok(Said {
                end: Ended::Reply(vec![1, 2]),
                gas: Some(7),
                storage
            })
        );
        assert_eq!(
            read(b"module: ok\nabort 6869\ngas 42\nok\n"),
            Ok(Said {
                end: Ended::Abort(b"hi".to_vec()),
                gas: Some(42),
                storage: BTreeMap::new()
            })
        );
        assert_eq!(
            read(b"module: ok\ngas 123\nquery deadbeef\n"),
            Ok(Said {
                end: Ended::Query(vec![0xde, 0xad, 0xbe, 0xef]),
                gas: Some(123),
                storage: BTreeMap::new()
            })
        );
        assert_eq!(
            read(b"module: ok\nended\ngas 55\nok\n"),
            Ok(Said {
                end: Ended::Program,
                gas: Some(55),
                storage: BTreeMap::new()
            })
        );
        assert_eq!(
            read(b"module: ok\nended\nok\n"),
            Ok(Said {
                end: Ended::Program,
                gas: None,
                storage: BTreeMap::new()
            })
        );
        for bad in [
            "",
            "module: ok\n",
            "error: bad job\n",
            "module: ok\nok 010\ngas 7\nok\n",
            "module: ok\nok 01\ngas x\nok\n",
            "module: ok\nok 01\ngas 7\n",
            "module: ok\nok 01\ngas 7\nentry 61\nok\n",
            "module: ok\nok 01\ngas 7\nok\nok\n",
            "module: ok\nok 01\ngas 7\nentry 61 62\nentry 61 63\nok\n",
            "module: ok\nerror: the program broke the rules\nok\n",
            "module: ok\nok 01\ngas 7\nok",
            "module: ok\nabort zz\ngas 1\nok\n",
        ] {
            assert!(read(bad.as_bytes()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn legacy_ed25519_flag_bit() {
        let mut p = Prices::WASMD;
        p.legacy_ed25519_batch = true;
        let bytes = job(b"\0asm", Entry::Execute, &[], 100, &p, &BTreeMap::new());
        // WJOB(4) + wasm_len(4) + wasm(4) + input_len(4) + cap(4) = offset 20 is flags
        assert_ne!(bytes[20] & LEGACY_ED25519_BATCH, 0);
        let normal = job(b"\0asm", Entry::Execute, &[], 100, &Prices::WASMD, &BTreeMap::new());
        assert_eq!(normal[20] & LEGACY_ED25519_BATCH, 0);
    }
}
