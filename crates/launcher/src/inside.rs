//! Persistent pool of `cw-jail`-sandboxed proved `wasm-engine` workers (`BackendMode::Inside`).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use crate::engine::Turns;
use crate::job::{self, Ended};
use crate::process::{Bounds, Clock, Process, Starter, lock};
use crate::relay::MISFIT;
use crate::{Answer, Chain, Changes, Fault, GasReport, Job, Order, Outcome, Prices, RunError};

/// Page size when snapshotting a contract's storage for a `wasm-engine` `WJOB`.
const SNAPSHOT_PAGE: u32 = 256;

/// Pool of warm persistent `wasm-engine` worker processes.
pub(crate) struct InsidePool {
    engine_dir: PathBuf,
    bounds: Bounds,
    max_idle: usize,
    workers: Mutex<Vec<Process>>,
}

impl InsidePool {
    pub fn new(engine_dir: PathBuf, bounds: Bounds, max_idle: usize) -> Self {
        Self {
            engine_dir,
            bounds,
            max_idle,
            workers: Mutex::default(),
        }
    }

    fn take(&self, starter: &Starter) -> Result<Process, Fault> {
        loop {
            let Some(mut p) = lock(&self.workers).pop() else {
                break;
            };
            if p.alive() {
                return Ok(p);
            }
        }
        starter.start_engine(&self.engine_dir, self.bounds)
    }

    fn put(&self, mut p: Process) {
        if self.max_idle == 0 || !p.alive() {
            return;
        }
        let mut pool = lock(&self.workers);
        if pool.len() < self.max_idle {
            pool.push(p);
        }
    }

    /// Verifies a module decodes in `wasm-engine` (empty `WJOB`).
    pub fn check_module(
        &self,
        wasm: &[u8],
        starter: &Starter,
        clock: &Clock,
    ) -> Result<(), String> {
        let worker = self.take(starter).map_err(|e| e.to_string())?;
        let payload = job::empty(wasm);
        match worker.exchange_frame(&payload, clock) {
            Ok((255, out)) => {
                self.put(worker);
                if out == b"module: ok\n" {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&out).trim_end().to_string())
                }
            }
            Ok((status, out)) => Err(format!(
                "wasm-engine returned unexpected status {status}: {}",
                String::from_utf8_lossy(&out).trim_end()
            )),
            Err(e) => Err(e.fault("wasm-engine").to_string()),
        }
    }

    /// Executes `job` using a persistent `wasm-engine` worker.
    ///
    /// Uses direct trap gas from `GAS_AT` (no binary search!) and native `ABORT = 30`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        wasm: &[u8],
        job: &Job,
        takes: usize,
        prices: &Prices,
        prefix: &str,
        starter: &Starter,
        clock: &mut Clock,
        turns: &Turns,
        chain: &mut dyn Chain,
    ) -> Result<Outcome, Fault> {
        let before = snapshot_storage(chain, clock, turns)?;
        let mut answers: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
        let mut costs: BTreeMap<Vec<u8>, u64> = BTreeMap::new();
        let mut external: u64 = 0;
        let args = job.args.get(..takes).unwrap_or_default();
        let limit = job.gas_limit;

        let worker = self.take(starter)?;
        let mut healthy = false;
        let result = (|| -> Result<Outcome, Fault> {
            loop {
                let payload = job::full_job(
                    wasm,
                    job.entry,
                    args,
                    limit,
                    prices,
                    prefix,
                    &before,
                    &answers,
                    &costs,
                );
                let (status, raw) = worker
                    .exchange_frame(&payload, clock)
                    .map_err(|e| e.fault("wasm-engine"))?;
                let said = job::read(&raw)?;
                let left = said.gas.unwrap_or(0);
                match said.end {
                    Ended::Query(req) => {
                        clock.pause();
                        turns.leave();
                        let answer = chain.query(&req, left, &Vec::new());
                        let reenter = turns.enter(None);
                        clock.resume();
                        reenter?;
                        match answer? {
                            Answer::Ok(data, gas) => {
                                external = external.saturating_add(gas.external);
                                costs.insert(req.clone(), gas.internal.saturating_add(gas.external));
                                answers.insert(req, data);
                            }
                            Answer::Fatal(why, gas) => {
                                external = external.saturating_add(gas.external);
                                let total = gas.internal.saturating_add(gas.external);
                                healthy = true;
                                return Ok(Outcome::Failed {
                                    error: RunError::Chain(why),
                                    last: None,
                                    gas: GasReport::new(limit, left.saturating_sub(total), external),
                                    logs: Vec::new(),
                                });
                            }
                        }
                    }
                    Ended::Crypto(_) => {
                        healthy = true;
                        return Err(Fault::Broken(
                            "BLS crypto callback is not yet supported in BackendMode::Inside".into(),
                        ));
                    }
                    Ended::Reply(reply) => {
                        healthy = true;
                        let changes = diff_storage(&before, &said.storage);
                        if prices.no_empty_key && changes.iter().any(|(k, _)| k.is_empty()) {
                            return Ok(Outcome::Failed {
                                error: RunError::Chain("a write to the empty key".into()),
                                last: None,
                                gas: GasReport::new(limit, left, external),
                                logs: Vec::new(),
                            });
                        }
                        return Ok(Outcome::Ok {
                            reply,
                            changes,
                            gas: GasReport::new(limit, left, external),
                            logs: Vec::new(),
                        });
                    }
                    Ended::Abort(msg) => {
                        healthy = true;
                        return Ok(Outcome::Failed {
                            error: RunError::Aborted(msg),
                            last: None,
                            gas: GasReport::new(limit, left, external),
                            logs: Vec::new(),
                        });
                    }
                    Ended::NoSuchFunction => {
                        healthy = true;
                        return Ok(Outcome::Failed {
                            error: RunError::NoSuchEntry,
                            last: None,
                            gas: GasReport::new(limit, limit, external),
                            logs: Vec::new(),
                        });
                    }
                    Ended::Trap(why) => {
                        healthy = true;
                        let (error, remaining) = match why.as_str() {
                            "out of gas" => (RunError::OutOfGas, 0),
                            "indirect call type mismatch" => (RunError::Refused(MISFIT.into()), left),
                            "call stack exhausted" => (RunError::StackFull, left),
                            _ => (RunError::Refused(why), left),
                        };
                        return Ok(Outcome::Failed {
                            error,
                            last: None,
                            gas: GasReport::new(limit, remaining, external),
                            logs: Vec::new(),
                        });
                    }
                    Ended::Program => {
                        healthy = true;
                        // Direct trap gas reported by `wasm-engine`'s `finish_ended` from `GAS_AT` (no binary search!).
                        let (error, remaining) = match status {
                            3 => (RunError::OutOfGas, 0),
                            4 => (RunError::StackFull, left),
                            2 => (RunError::Trap, left),
                            _ => {
                                return Err(Fault::Broken(format!(
                                    "wasm-engine ended with unexpected status {status}"
                                )));
                            }
                        };
                        return Ok(Outcome::Failed {
                            error,
                            last: None,
                            gas: GasReport::new(limit, remaining, external),
                            logs: Vec::new(),
                        });
                    }
                }
            }
        })();
        if healthy {
            self.put(worker);
        }
        result
    }
}

fn snapshot_storage(
    chain: &mut dyn Chain,
    clock: &mut Clock,
    turns: &Turns,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, Fault> {
    let mut out = BTreeMap::new();
    let mut start: Option<Vec<u8>> = None;
    loop {
        clock.pause();
        turns.leave();
        let page = chain.range(start.as_deref(), None, Order::Up, SNAPSHOT_PAGE);
        let reenter = turns.enter(None);
        clock.resume();
        reenter?;
        let page = page?;
        let done = page.len() < SNAPSHOT_PAGE as usize;
        let mut last = None;
        for (k, v) in page {
            last = Some(k.clone());
            out.insert(k, v);
        }
        if done {
            break;
        }
        let Some(mut next) = last else {
            break;
        };
        next.push(0);
        start = Some(next);
    }
    Ok(out)
}

fn diff_storage(before: &BTreeMap<Vec<u8>, Vec<u8>>, after: &BTreeMap<Vec<u8>, Vec<u8>>) -> Changes {
    let mut changes = Vec::new();
    for (k, old) in before {
        match after.get(k) {
            None => changes.push((k.clone(), None)),
            Some(new) if new != old => changes.push((k.clone(), Some(new.clone()))),
            Some(_) => {}
        }
    }
    for (k, new) in after {
        if !before.contains_key(k) {
            changes.push((k.clone(), Some(new.clone())));
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_storage_tracks_insert_update_delete() {
        let before = BTreeMap::from([
            (b"a".to_vec(), b"1".to_vec()),
            (b"b".to_vec(), b"2".to_vec()),
            (b"c".to_vec(), b"3".to_vec()),
        ]);
        let after = BTreeMap::from([
            (b"a".to_vec(), b"1".to_vec()),
            (b"b".to_vec(), b"20".to_vec()),
            (b"d".to_vec(), b"4".to_vec()),
        ]);
        let changes = diff_storage(&before, &after);
        assert_eq!(
            changes,
            vec![
                (b"b".to_vec(), Some(b"20".to_vec())),
                (b"c".to_vec(), None),
                (b"d".to_vec(), Some(b"4".to_vec())),
            ]
        );
    }
}
