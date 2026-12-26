//! The CosmWasm profile: the `env.*` imports and `Region` layout that existing contracts use,
//! on top of the same `Backend` traits as cosmwasm-vm.

use cosmwasm_crypto as crypto;
use cosmwasm_vm::{Backend, BackendApi, BackendError, BackendResult, Querier, Storage};
use crypto::CryptoError;
use rir::{Host, Instance, Limits, Program, Trap, Vm};
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
use rir_native::{NativeInstance, NativeModule};
use std::sync::Arc;

const KI: usize = 1024;
const MI: usize = 1024 * 1024;
const MAX_KEY: usize = 64 * KI;
const MAX_VALUE: usize = 128 * KI;
const MAX_CANONICAL_ADDRESS: usize = 64;
const MAX_HUMAN_ADDRESS: usize = 256;
const MAX_QUERY: usize = 64 * KI;
const MAX_ED25519_MESSAGE: usize = 128 * KI;
const MAX_ED25519_BATCH: usize = 256;
const MAX_BLS_AGGREGATE: usize = 2 * MI;
const MAX_BLS_MESSAGE: usize = 5 * MI;
const MAX_BLS_DST: usize = 5 * KI;
/// Compressed BLS12-381 point sizes.
const G1_POINT: usize = 48;
const G2_POINT: usize = 96;
const MAX_MESSAGE: usize = 2 * MI;
/// Entry point plus one nested `allocate`.
const MAX_CALL_DEPTH: u32 = 2;

/// Host gas prices. Placeholders, like [`rir::CostTable`].
const GAS_PER_16_BYTES: u64 = 1;
const GAS_CRYPTO: u64 = 100_000;

macro_rules! imports {
    ($($name:ident $params:literal $results:literal),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Import { $($name),* }
        fn resolve(name: &str, params: u32, results: u32) -> Option<Import> {
            match name.strip_prefix("env.")? {
                $(stringify!($name) if (params, results) == ($params, $results) => Some(Import::$name),)*
                _ => None,
            }
        }
    };
}

imports! {
    abort 1 0, db_read 1 1, db_write 2 0, db_remove 1 0, addr_validate 1 1, addr_canonicalize 2 1,
    addr_humanize 2 1, bls12_381_aggregate_g1 2 1, bls12_381_aggregate_g2 2 1,
    bls12_381_pairing_equality 4 1, bls12_381_hash_to_g1 4 1, bls12_381_hash_to_g2 4 1,
    secp256k1_verify 3 1, secp256k1_recover_pubkey 3 1, secp256r1_verify 3 1,
    secp256r1_recover_pubkey 3 1, ed25519_verify 3 1, ed25519_batch_verify 3 1, debug 1 0,
    query_chain 1 1, db_scan 3 1, db_next 1 1, db_next_key 1 1, db_next_value 1 1,
}

#[derive(Debug)]
pub struct Error {
    /// All that consensus sees.
    pub trap: Trap,
    /// For local logs only.
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.trap, self.message)
    }
}

/// Translates and validates a stored contract, and checks its imports and exports.
pub fn load(wasm: &[u8], limits: &Limits) -> Result<Arc<Program>, String> {
    let module = rir::translate(wasm, limits)?;
    for i in &module.imports {
        resolve(&i.name, i.params, i.results).ok_or_else(|| format!("unsupported import {}", i.name))?;
    }
    for (name, params, results) in [("allocate", 1, 1), ("deallocate", 1, 0)] {
        let f = module.export(name).ok_or_else(|| format!("missing export {name}"))?;
        let t = module.types[module.funcs[f as usize].ty as usize];
        if (t.params, t.results) != (params, results) {
            return Err(format!("wrong signature for {name}"));
        }
    }
    Ok(Arc::new(rir::validate(module, limits, &Default::default())?))
}

pub struct Contract<A: BackendApi, S: Storage, Q: Querier> {
    vm: Box<dyn Vm>,
    host: CosmWasmHost<A, S, Q>,
}

impl<A: BackendApi, S: Storage, Q: Querier> Contract<A, S, Q> {
    pub fn new(program: Arc<Program>, backend: Backend<A, S, Q>, gas: u64) -> Self {
        Self::with(Box::new(Instance::new(program, gas)), backend)
    }

    /// Like [`Contract::new`], but runs the slow reference interpreter.
    pub fn new_reference(program: Arc<Program>, backend: Backend<A, S, Q>, gas: u64) -> Self {
        Self::with(Box::new(Instance::new_reference(program, gas)), backend)
    }

    /// Like [`Contract::new`], but runs native code. An error comes from the operating system and
    /// says nothing about the contract.
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    pub fn new_native(module: Arc<NativeModule>, backend: Backend<A, S, Q>, gas: u64) -> std::io::Result<Self> {
        Ok(Self::with(Box::new(NativeInstance::new(module, gas)?), backend))
    }

    fn with(vm: Box<dyn Vm>, backend: Backend<A, S, Q>) -> Self {
        let m = vm.program().module();
        let imports = m.imports.iter().map(|i| resolve(&i.name, i.params, i.results).expect("checked by load"));
        let host = CosmWasmHost {
            imports: imports.collect(),
            allocate: m.export("allocate").expect("checked by load"),
            backend,
            read_only: false,
            depth: 0,
            message: String::new(),
        };
        Contract { vm, host }
    }

    pub fn gas(&self) -> u64 {
        self.vm.gas()
    }

    pub fn backend(&mut self) -> &mut Backend<A, S, Q> {
        &mut self.host.backend
    }

    pub fn into_backend(self) -> Backend<A, S, Q> {
        self.host.backend
    }

    pub fn has_entry(&self, name: &str) -> bool {
        self.vm.program().module().export(name).is_some()
    }

    /// Calls an entry point with byte arguments and returns its raw result.
    pub fn call(&mut self, name: &str, args: &[&[u8]], read_only: bool, max_result: usize) -> Result<Vec<u8>, Error> {
        self.host.read_only = read_only;
        self.host.message.clear();
        self.host.depth = 1;
        self.call_inner(name, args, max_result)
            .map_err(|trap| Error { trap, message: std::mem::take(&mut self.host.message) })
    }

    fn call_inner(&mut self, name: &str, args: &[&[u8]], max_result: usize) -> Result<Vec<u8>, Trap> {
        let Contract { vm, host } = self;
        let vm = &mut **vm;
        let allocate = host.allocate;
        let mut ptrs = vec![];
        for a in args {
            let p = vm.call(host, allocate, &[a.len() as u64])?[0] as u32;
            if p == 0 {
                return host.fail("allocate returned a null pointer");
            }
            host.write(vm, p, a)?;
            ptrs.push(p as u64);
        }
        let m = vm.program().module();
        let f = match m.export(name) {
            Some(f) => f,
            None => return host.fail(format!("missing export {name}")),
        };
        let t = m.types[m.funcs[f as usize].ty as usize];
        if (t.params as usize, t.results) != (args.len(), 1) {
            return host.fail(format!("wrong signature for {name}"));
        }
        let r = vm.call(host, f, &ptrs)?[0] as u32;
        let data = host.read(vm, r, max_result)?;
        let dealloc = vm.program().module().export("deallocate").expect("checked by load");
        vm.call(host, dealloc, &[r as u64])?;
        Ok(data)
    }
}

struct CosmWasmHost<A, S, Q>
where
    A: BackendApi,
    S: Storage,
    Q: Querier,
{
    imports: Vec<Import>,
    allocate: u32,
    backend: Backend<A, S, Q>,
    read_only: bool,
    depth: u32,
    message: String,
}

/// Offset, capacity and length, each a little-endian u32.
struct Region {
    offset: u32,
    capacity: u32,
    length: u32,
}

impl<A: BackendApi, S: Storage, Q: Querier> CosmWasmHost<A, S, Q> {
    fn fail<T>(&mut self, message: impl std::fmt::Display) -> Result<T, Trap> {
        self.message = message.to_string();
        Err(Trap::HostFailed)
    }

    fn region(&mut self, vm: &dyn Vm, ptr: u32) -> Result<Region, Trap> {
        let p = ptr as usize;
        let Some(b) = vm.memory().get(p..p + 12) else { return self.fail("region pointer out of bounds") };
        let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let r = Region { offset: word(0), capacity: word(4), length: word(8) };
        if r.offset == 0 || r.length > r.capacity || r.capacity > u32::MAX - r.offset {
            return self.fail("invalid region");
        }
        Ok(r)
    }

    fn read(&mut self, vm: &mut dyn Vm, ptr: u32, max: usize) -> Result<Vec<u8>, Trap> {
        let r = self.region(vm, ptr)?;
        if r.length as usize > max {
            return self.fail("region too long");
        }
        vm.charge(r.length as u64 / 16 * GAS_PER_16_BYTES)?;
        let (o, n) = (r.offset as usize, r.length as usize);
        match vm.memory().get(o..o + n) {
            Some(b) => Ok(b.to_vec()),
            None => self.fail("region out of bounds"),
        }
    }

    fn read_optional(&mut self, vm: &mut dyn Vm, ptr: u32, max: usize) -> Result<Option<Vec<u8>>, Trap> {
        if ptr == 0 {
            return Ok(None);
        }
        self.read(vm, ptr, max).map(Some)
    }

    fn write(&mut self, vm: &mut dyn Vm, ptr: u32, data: &[u8]) -> Result<(), Trap> {
        let r = self.region(vm, ptr)?;
        if data.len() > r.capacity as usize {
            return self.fail("region too small");
        }
        vm.charge(data.len() as u64 / 16 * GAS_PER_16_BYTES)?;
        let (o, p) = (r.offset as usize, ptr as usize);
        let mem = vm.memory_mut();
        let Some(dst) = mem.get_mut(o..o + data.len()) else { return self.fail("region out of bounds") };
        dst.copy_from_slice(data);
        mem[p + 8..p + 12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        Ok(())
    }

    /// Allocates a region in the contract, which re-enters the guest, and fills it.
    fn give(&mut self, vm: &mut dyn Vm, data: &[u8]) -> Result<u64, Trap> {
        if self.depth >= MAX_CALL_DEPTH {
            return self.fail("host call depth exceeded");
        }
        self.depth += 1;
        let allocate = self.allocate;
        let r = vm.call(self, allocate, &[data.len() as u64]);
        self.depth -= 1;
        let p = r?[0] as u32;
        if p == 0 {
            return self.fail("allocate returned a null pointer");
        }
        self.write(vm, p, data)?;
        Ok(p as u64)
    }

    /// Accounts for the gas of a backend call and turns its error into a trap.
    fn settle<T>(&mut self, vm: &mut dyn Vm, (r, gas): BackendResult<T>) -> Result<T, Trap> {
        vm.charge(gas.cost.saturating_add(gas.externally_used))?;
        r.or_else(|e| self.fail(e))
    }

    /// Like `settle`, but user errors go back to the contract as a message.
    fn settle_user<T>(&mut self, vm: &mut dyn Vm, (r, gas): BackendResult<T>) -> Result<Result<T, u64>, Trap> {
        vm.charge(gas.cost.saturating_add(gas.externally_used))?;
        match r {
            Ok(v) => Ok(Ok(v)),
            Err(BackendError::UserErr { msg }) => Ok(Err(self.give(vm, msg.as_bytes())?)),
            Err(e) => self.fail(e),
        }
    }

    fn address(&mut self, vm: &mut dyn Vm, ptr: u32) -> Result<Result<String, u64>, Trap> {
        let b = self.read(vm, ptr, MAX_HUMAN_ADDRESS)?;
        if b.is_empty() {
            return Ok(Err(self.give(vm, b"Input is empty")?));
        }
        match String::from_utf8(b) {
            Ok(s) => Ok(Ok(s)),
            Err(_) => Ok(Err(self.give(vm, b"Input is not valid UTF-8")?)),
        }
    }

    fn writable(&mut self) -> Result<(), Trap> {
        if self.read_only {
            return self.fail("write access denied");
        }
        Ok(())
    }

    fn recovered(&mut self, vm: &mut dyn Vm, r: Result<impl AsRef<[u8]>, CryptoError>) -> Result<u64, Trap> {
        match r {
            Ok(key) => self.give(vm, key.as_ref()),
            Err(e) => Ok((e.code() as u64) << 32),
        }
    }
}

/// 0 for valid, 1 for invalid, otherwise an error code.
fn verdict(r: Result<bool, CryptoError>) -> u64 {
    match r {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => e.code() as u64,
    }
}

/// Each section is followed by its length as a big-endian u32.
fn encode_sections(sections: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![];
    for s in sections {
        out.extend(s);
        out.extend((s.len() as u32).to_be_bytes());
    }
    out
}

fn decode_sections(mut data: &[u8]) -> Option<Vec<&[u8]>> {
    let mut out = vec![];
    while !data.is_empty() {
        let (rest, len) = data.split_last_chunk::<4>()?;
        let at = rest.len().checked_sub(u32::from_be_bytes(*len) as usize)?;
        out.push(&rest[at..]);
        data = &rest[..at];
    }
    out.reverse();
    Some(out)
}

impl<A: BackendApi, S: Storage, Q: Querier> Host for CosmWasmHost<A, S, Q> {
    fn call(&mut self, vm: &mut dyn Vm, import: u32, args: [u64; 6]) -> Result<u64, Trap> {
        let [a, b, c, d, ..] = args.map(|x| x as u32);
        Ok(match self.imports[import as usize] {
            Import::abort => {
                let m = self.read(vm, a, MAX_MESSAGE)?;
                return self.fail(format!("aborted: {}", String::from_utf8_lossy(&m)));
            }
            Import::debug => {
                self.read(vm, a, MAX_MESSAGE)?;
                0
            }
            Import::db_read => {
                let k = self.read(vm, a, MAX_KEY)?;
                let r = self.backend.storage.get(&k);
                match self.settle(vm, r)? {
                    Some(v) => self.give(vm, &v)?,
                    None => 0,
                }
            }
            Import::db_write => {
                self.writable()?;
                let k = self.read(vm, a, MAX_KEY)?;
                let v = self.read(vm, b, MAX_VALUE)?;
                let r = self.backend.storage.set(&k, &v);
                self.settle(vm, r)?;
                0
            }
            Import::db_remove => {
                self.writable()?;
                let k = self.read(vm, a, MAX_KEY)?;
                let r = self.backend.storage.remove(&k);
                self.settle(vm, r)?;
                0
            }
            Import::db_scan => {
                let start = self.read_optional(vm, a, MAX_KEY)?;
                let end = self.read_optional(vm, b, MAX_KEY)?;
                let Ok(order) = (c as i32).try_into() else { return self.fail("invalid order") };
                let r = self.backend.storage.scan(start.as_deref(), end.as_deref(), order);
                self.settle(vm, r)? as u64
            }
            Import::db_next => {
                let r = self.backend.storage.next(a);
                let (k, v) = self.settle(vm, r)?.unwrap_or_default();
                self.give(vm, &encode_sections(&[k, v]))?
            }
            Import::db_next_key => {
                let r = self.backend.storage.next_key(a);
                match self.settle(vm, r)? {
                    Some(k) => self.give(vm, &k)?,
                    None => 0,
                }
            }
            Import::db_next_value => {
                let r = self.backend.storage.next_value(a);
                match self.settle(vm, r)? {
                    Some(v) => self.give(vm, &v)?,
                    None => 0,
                }
            }
            Import::query_chain => {
                let q = self.read(vm, a, MAX_QUERY)?;
                let r = self.backend.querier.query_raw(&q, vm.gas());
                let r = self.settle(vm, r)?;
                match serde_json::to_vec(&r) {
                    Ok(v) => self.give(vm, &v)?,
                    Err(e) => return self.fail(e),
                }
            }
            Import::addr_validate => match self.address(vm, a)? {
                Ok(s) => {
                    let r = self.backend.api.addr_validate(&s);
                    self.settle_user(vm, r)?.map_or_else(|e| e, |()| 0)
                }
                Err(e) => e,
            },
            Import::addr_canonicalize => match self.address(vm, a)? {
                Ok(s) => {
                    let r = self.backend.api.addr_canonicalize(&s);
                    match self.settle_user(vm, r)? {
                        Ok(v) => {
                            self.write(vm, b, &v)?;
                            0
                        }
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            },
            Import::addr_humanize => {
                let canonical = self.read(vm, a, MAX_CANONICAL_ADDRESS)?;
                let r = self.backend.api.addr_humanize(&canonical);
                match self.settle_user(vm, r)? {
                    Ok(v) => {
                        self.write(vm, b, v.as_bytes())?;
                        0
                    }
                    Err(e) => e,
                }
            }
            Import::secp256k1_verify | Import::secp256r1_verify => {
                let hash = self.read(vm, a, crypto::MESSAGE_HASH_MAX_LEN)?;
                let sig = self.read(vm, b, crypto::ECDSA_SIGNATURE_LEN)?;
                let key = self.read(vm, c, crypto::ECDSA_PUBKEY_MAX_LEN)?;
                vm.charge(GAS_CRYPTO)?;
                verdict(if self.imports[import as usize] == Import::secp256k1_verify {
                    crypto::secp256k1_verify(&hash, &sig, &key)
                } else {
                    crypto::secp256r1_verify(&hash, &sig, &key)
                })
            }
            Import::secp256k1_recover_pubkey | Import::secp256r1_recover_pubkey => {
                let hash = self.read(vm, a, crypto::MESSAGE_HASH_MAX_LEN)?;
                let sig = self.read(vm, b, crypto::ECDSA_SIGNATURE_LEN)?;
                let Ok(param) = u8::try_from(c) else {
                    return Ok((CryptoError::invalid_recovery_param().code() as u64) << 32);
                };
                vm.charge(GAS_CRYPTO)?;
                if self.imports[import as usize] == Import::secp256k1_recover_pubkey {
                    self.recovered(vm, crypto::secp256k1_recover_pubkey(&hash, &sig, param))?
                } else {
                    self.recovered(vm, crypto::secp256r1_recover_pubkey(&hash, &sig, param))?
                }
            }
            Import::ed25519_verify => {
                let msg = self.read(vm, a, MAX_ED25519_MESSAGE)?;
                let sig = self.read(vm, b, 64)?;
                let key = self.read(vm, c, crypto::EDDSA_PUBKEY_LEN)?;
                vm.charge(GAS_CRYPTO)?;
                verdict(crypto::ed25519_verify(&msg, &sig, &key))
            }
            Import::ed25519_batch_verify => {
                let msgs = self.read(vm, a, (MAX_ED25519_MESSAGE + 4) * MAX_ED25519_BATCH)?;
                let sigs = self.read(vm, b, (64 + 4) * MAX_ED25519_BATCH)?;
                let keys = self.read(vm, c, (crypto::EDDSA_PUBKEY_LEN + 4) * MAX_ED25519_BATCH)?;
                let (Some(msgs), Some(sigs), Some(keys)) =
                    (decode_sections(&msgs), decode_sections(&sigs), decode_sections(&keys))
                else {
                    return self.fail("invalid sections");
                };
                vm.charge(GAS_CRYPTO * sigs.len() as u64)?;
                verdict(batch_verify(&msgs, &sigs, &keys))
            }
            Import::bls12_381_aggregate_g1 => {
                let points = self.read(vm, a, MAX_BLS_AGGREGATE)?;
                vm.charge(GAS_CRYPTO + points.len() as u64 * 100)?;
                match crypto::bls12_381_aggregate_g1(&points) {
                    Ok(p) => {
                        self.write(vm, b, &p)?;
                        0
                    }
                    Err(e) => e.code() as u64,
                }
            }
            Import::bls12_381_aggregate_g2 => {
                let points = self.read(vm, a, MAX_BLS_AGGREGATE)?;
                vm.charge(GAS_CRYPTO + points.len() as u64 * 100)?;
                match crypto::bls12_381_aggregate_g2(&points) {
                    Ok(p) => {
                        self.write(vm, b, &p)?;
                        0
                    }
                    Err(e) => e.code() as u64,
                }
            }
            Import::bls12_381_pairing_equality => {
                let ps = self.read(vm, a, MAX_BLS_AGGREGATE)?;
                let qs = self.read(vm, b, MAX_BLS_AGGREGATE)?;
                let r = self.read(vm, c, G1_POINT)?;
                let s = self.read(vm, d, G2_POINT)?;
                vm.charge(GAS_CRYPTO * 10 * (1 + (ps.len() / G1_POINT) as u64))?;
                verdict(crypto::bls12_381_pairing_equality(&ps, &qs, &r, &s))
            }
            Import::bls12_381_hash_to_g1 | Import::bls12_381_hash_to_g2 => {
                let msg = self.read(vm, b, MAX_BLS_MESSAGE)?;
                let dst = self.read(vm, c, MAX_BLS_DST)?;
                vm.charge(GAS_CRYPTO * 10)?;
                let h = match crypto::HashFunction::from_u32(a) {
                    Ok(h) => h,
                    Err(e) => return Ok(e.code() as u64),
                };
                if self.imports[import as usize] == Import::bls12_381_hash_to_g1 {
                    self.write(vm, d, &crypto::bls12_381_hash_to_g1(h, &msg, &dst))?;
                } else {
                    self.write(vm, d, &crypto::bls12_381_hash_to_g2(h, &msg, &dst))?;
                }
                0
            }
        })
    }
}

/// Checks signatures one by one, so no random numbers are needed. The verifier follows ZIP 215,
/// whose purpose is that single and batch verification agree.
fn batch_verify(msgs: &[&[u8]], sigs: &[&[u8]], keys: &[&[u8]]) -> Result<bool, CryptoError> {
    let n = sigs.len();
    let pick = |v: &[&[u8]], i: usize| if v.len() == 1 { v[0].to_vec() } else { v[i].to_vec() };
    let shapes_ok = (msgs.len() == n && keys.len() == n)
        || (msgs.len() == 1 && keys.len() == n)
        || (keys.len() == 1 && msgs.len() == n);
    if !shapes_ok {
        return Err(CryptoError::batch_err("Mismatched / erroneous number of messages / signatures / public keys"));
    }
    let mut all = true;
    for i in 0..n {
        all &= crypto::ed25519_verify(&pick(msgs, i), sigs[i], &pick(keys, i))?;
    }
    Ok(all)
}
