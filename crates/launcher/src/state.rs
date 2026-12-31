//! The contract's storage during a run: what the chain has, as far as it was asked, and what the run wrote.
//!
//! The same code decides what a scouting run answers and whether a run of the proved host had everything that it read. So
//! the second needs exactly what the first noted.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::{Changes, Entries, Fault, Hash, Order, Prices};

pub(crate) type Bytes = Arc<[u8]>;
type Pair = (Bytes, Bytes);

/// How much the entries of all iterators of a run may take, counted as the host does it.
const ITERATOR_ROOM: usize = 1 << 26;
/// The most entries of a range that the chain is asked for at once.
const MOST_AT_ONCE: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Range {
    pub start: Bytes,
    pub end: Option<Bytes>,
    pub order: Order,
}

/// The chain's entries of a range that are known: its first ones, in its order.
#[derive(Default)]
struct Known {
    entries: Vec<Pair>,
    whole: bool,
}

/// How much of a range a run needs: so many entries, and whether also that there are no more.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Part {
    pub entries: usize,
    pub whole: bool,
}

/// What a run read of the chain's storage, or what a job has of it.
#[derive(Clone, Default, Debug)]
pub(crate) struct Load {
    pub keys: BTreeSet<Bytes>,
    pub ranges: BTreeMap<Range, Part>,
}

/// What the chain said so far. It stays for all runs of one message.
#[derive(Default)]
pub(crate) struct Seen {
    keys: HashMap<Bytes, Option<Bytes>>,
    ranges: HashMap<Range, Known>,
}

/// Asks the chain, with the clock standing still.
pub(crate) trait Ask {
    fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault>;
    fn range(
        &mut self,
        range: &Range,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Entries, Fault>;
}

impl Seen {
    pub fn fetch(&mut self, ask: &mut dyn Ask, load: &Load) -> Result<(), Fault> {
        let missing: Vec<Bytes> = load
            .keys
            .iter()
            .filter(|k| !self.keys.contains_key(*k))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let values = ask.get(&missing.iter().map(|k| k.to_vec()).collect::<Vec<_>>())?;
            if values.len() != missing.len() {
                return Err(Fault::Client("not one value for each key".into()));
            }
            self.keys.extend(
                missing
                    .into_iter()
                    .zip(values.into_iter().map(|v| v.map(Bytes::from))),
            );
        }
        for (range, part) in &load.ranges {
            if !self.has(range, *part) {
                let have = self.ranges.get(range).map_or(0, |k| k.entries.len());
                self.more(
                    ask,
                    range,
                    part.entries.saturating_sub(have) + usize::from(part.whole),
                )?;
            }
        }
        Ok(())
    }

    /// What of this load is known. The chain may have changed since a hint was made, so that a range that was read to its end has more now.
    pub fn trim(&self, mut load: Load) -> Load {
        for (range, part) in &mut load.ranges {
            let known = self.ranges.get(range);
            part.entries = part.entries.min(known.map_or(0, |k| k.entries.len()));
            part.whole = known.is_some_and(|k| k.whole && k.entries.len() == part.entries);
        }
        load
    }

    fn has(&self, range: &Range, part: Part) -> bool {
        self.ranges
            .get(range)
            .is_some_and(|k| k.whole || !part.whole && k.entries.len() >= part.entries)
    }

    /// Asks for the next entries of a range.
    fn more(&mut self, ask: &mut dyn Ask, range: &Range, want: usize) -> Result<(), Fault> {
        let known = self.ranges.entry(range.clone()).or_default();
        if range.end.as_ref().is_some_and(|e| *e <= range.start) {
            known.whole = true;
            return Ok(());
        }
        let limit = want.clamp(1, MOST_AT_ONCE);
        let got = ask.range(range, known.entries.last().map(|(k, _)| &**k), limit)?;
        known.whole = got.len() < limit;
        if got.len() > limit {
            return Err(Fault::Client("more entries than asked for".into()));
        }
        for (k, v) in got {
            let inside = *k >= *range.start && range.end.as_ref().is_none_or(|e| *k < **e);
            let next = known.entries.last().is_none_or(|(l, _)| {
                if range.order == Order::Up {
                    *k > **l
                } else {
                    *k < **l
                }
            });
            if !inside || !next {
                return Err(Fault::Client(
                    "the entries of a range are out of order".into(),
                ));
            }
            known.entries.push((k.into(), v.into()));
        }
        Ok(())
    }

    /// The entries that a job with this load has.
    pub fn entries(&self, load: &Load) -> BTreeMap<Bytes, Bytes> {
        let mut all = BTreeMap::new();
        for k in &load.keys {
            if let Some(Some(v)) = self.keys.get(k) {
                all.insert(k.clone(), v.clone());
            }
        }
        for (range, part) in &load.ranges {
            if let Some(known) = self.ranges.get(range) {
                all.extend(known.entries.iter().take(part.entries).cloned());
            }
        }
        all
    }
}

/// An iterator: the chain's entries as they come, and what the run had written in the range when it was made.
struct Iter {
    range: Range,
    base: usize,
    over: Vec<(Bytes, Option<Bytes>)>,
    at: usize,
}

/// Where missing entries come from.
pub(crate) enum Source<'a> {
    /// A scouting run asks the chain.
    Chain(&'a mut dyn Ask),
    /// The host's job had just this. Anything else is a miss.
    Job(&'a Load),
}

pub(crate) enum Lack {
    Miss,
    Fault(Fault),
}
impl From<Fault> for Lack {
    fn from(f: Fault) -> Self {
        Lack::Fault(f)
    }
}

/// The storage in one run.
pub(crate) struct State<'a> {
    pub seen: &'a mut Seen,
    /// What this run read
    pub used: Load,
    pub touched: BTreeMap<Bytes, Option<Bytes>>,
    /// Generational counter bumped on every write (avoids hashing unchanged snapshots on repeated queries).
    changes_gen: u64,
    changes_digest: Hash,
    changes_dirty: bool,
    iters: Vec<Iter>,
    /// What the entries that the run wrote take in the iterators. The host counts these too, and others.
    room: usize,
}

impl<'a> State<'a> {
    pub fn new(seen: &'a mut Seen) -> Self {
        Self {
            seen,
            used: Load::default(),
            touched: BTreeMap::new(),
            changes_gen: 0,
            changes_digest: Sha256::digest(b"cw-changes-empty\0").into(),
            changes_dirty: true,
            iters: Vec::new(),
            room: 0,
        }
    }

    pub fn changes(&self) -> Changes {
        self.touched
            .iter()
            .map(|(k, v)| (k.to_vec(), v.as_ref().map(|v| v.to_vec())))
            .collect()
    }

    /// Returns a compact `(generation, sha256_digest)` representing the current sorted writes snapshot.
    ///
    /// Lazily recomputed only when a write occurred since the last call, so repeated queries after a
    /// large write use O(1) memory and O(1) CPU.
    pub fn changes_digest(&mut self) -> (u64, Hash) {
        if self.changes_dirty {
            let mut h = Sha256::new();
            h.update(b"cw-changes-1\0");
            h.update((self.touched.len() as u64).to_le_bytes());
            for (k, v) in &self.touched {
                h.update((k.len() as u32).to_le_bytes());
                h.update(k);
                match v {
                    Some(v) => {
                        h.update([1u8]);
                        h.update((v.len() as u32).to_le_bytes());
                        h.update(v);
                    }
                    None => h.update([0u8]),
                }
            }
            self.changes_digest = h.finalize().into();
            self.changes_dirty = false;
        }
        (self.changes_gen, self.changes_digest)
    }
    pub fn iterators(&self) -> usize {
        self.iters.len()
    }
    /// Whether the run's own writes alone are more than the host lets iterators hold.
    pub fn crowded(&self) -> bool {
        self.room > ITERATOR_ROOM
    }

    pub fn read(&mut self, key: &[u8], source: &mut Source<'_>) -> Result<Option<Bytes>, Lack> {
        if let Some(v) = self.touched.get(key) {
            return Ok(v.clone());
        }
        let key = match source {
            Source::Job(load) => load.keys.get(key).cloned().ok_or(Lack::Miss)?,
            Source::Chain(ask) => {
                let key = Bytes::from(key);
                self.seen.fetch(
                    *ask,
                    &Load {
                        keys: BTreeSet::from([key.clone()]),
                        ranges: BTreeMap::new(),
                    },
                )?;
                key
            }
        };
        let value = self.seen.keys.get(&key).cloned().ok_or(Lack::Miss)?;
        self.used.keys.insert(key);
        Ok(value)
    }

    pub fn write(&mut self, key: &[u8], value: Option<&[u8]>) {
        self.touched.insert(key.into(), value.map(Bytes::from));
        self.changes_gen = self.changes_gen.wrapping_add(1);
        self.changes_dirty = true;
    }

    /// Makes an iterator. Its first entry is always looked at, as it may have a price.
    pub fn scan(
        &mut self,
        start: &[u8],
        end: Option<&[u8]>,
        order: Order,
        source: &mut Source<'_>,
    ) -> Result<Option<Pair>, Lack> {
        let mut over: Vec<_> = if end.is_some_and(|e| e <= start) {
            Vec::new()
        } else {
            let bounds = (
                Bound::Included(start),
                end.map_or(Bound::Unbounded, Bound::Excluded),
            );
            self.touched
                .range::<[u8], _>(bounds)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        for (k, v) in &over {
            self.room += v.as_ref().map_or(0, |v| 64 + k.len() + v.len());
        }
        if order == Order::Down {
            over.reverse();
        }
        self.iters.push(Iter {
            range: Range {
                start: start.into(),
                end: end.map(Bytes::from),
                order,
            },
            base: 0,
            over,
            at: 0,
        });
        self.step(self.iters.len() - 1, false, source)
    }

    /// The next entry of iterator `i`, counted from 0.
    pub fn next(&mut self, i: usize, source: &mut Source<'_>) -> Result<Option<Pair>, Lack> {
        self.step(i, true, source)
    }

    fn step(
        &mut self,
        i: usize,
        take: bool,
        source: &mut Source<'_>,
    ) -> Result<Option<Pair>, Lack> {
        let Some(it) = self.iters.get_mut(i) else {
            return Err(Lack::Miss);
        };
        loop {
            let base = base(self.seen, &mut self.used, &it.range, it.base, source)?;
            let over = it.over.get(it.at);
            let mine = match (&base, over) {
                (None, None) => return Ok(None),
                (Some(_), None) => false,
                (None, Some(_)) => true,
                (Some((k, _)), Some((o, _))) if k == o => {
                    it.base += 1;
                    continue;
                }
                (Some((k, _)), Some((o, _))) => (o < k) == (it.range.order == Order::Up),
            };
            if !mine {
                it.base += usize::from(take);
                return Ok(base);
            }
            match over {
                Some((k, Some(v))) => {
                    let pair = (k.clone(), v.clone());
                    it.at += usize::from(take);
                    return Ok(Some(pair));
                }
                _ => it.at += 1,
            }
        }
    }
}

/// The chain's entry number `i` of a range.
fn base(
    seen: &mut Seen,
    used: &mut Load,
    range: &Range,
    i: usize,
    source: &mut Source<'_>,
) -> Result<Option<Pair>, Lack> {
    match source {
        Source::Job(load) => {
            let part = load.ranges.get(range).copied().unwrap_or_default();
            if i >= part.entries && !part.whole {
                return Err(Lack::Miss);
            }
        }
        Source::Chain(ask) => {
            while !seen.has(
                range,
                Part {
                    entries: i + 1,
                    whole: false,
                },
            ) {
                // Twice as many each time, so that a long walk asks seldom and a short one gets little that it doesn't need.
                seen.more(*ask, range, i)?;
            }
        }
    }
    let found = seen
        .ranges
        .get(range)
        .ok_or(Lack::Miss)?
        .entries
        .get(i)
        .cloned();
    if !used.ranges.contains_key(range) {
        used.ranges.insert(range.clone(), Part::default());
    }
    if let Some(part) = used.ranges.get_mut(range) {
        if found.is_some() {
            part.entries = part.entries.max(i + 1);
        } else {
            part.whole = true;
        }
    }
    Ok(found)
}

/// What one storage call costs the chain. `None` is more than a u64 has.
pub(crate) fn sum(parts: &[(u64, usize)]) -> Option<u64> {
    parts.iter().try_fold(0u64, |all, (each, n)| {
        all.checked_add(each.checked_mul(*n as u64)?)
    })
}

pub(crate) fn next_price(p: &Prices, found: Option<&(Bytes, Bytes)>) -> Option<u64> {
    match found {
        None => Some(p.end),
        Some((k, v)) => sum(&[
            (p.next_flat, 1),
            (p.next_key, k.len()),
            (p.next_value, v.len()),
        ]),
    }
}

pub(crate) fn first_price(p: &Prices, found: Option<&(Bytes, Bytes)>) -> Option<u64> {
    match found {
        None => Some(0),
        Some((k, v)) => sum(&[
            (p.scan_first_flat, 1),
            (p.scan_first_key, k.len()),
            (p.scan_first_value, v.len()),
        ]),
    }
}
