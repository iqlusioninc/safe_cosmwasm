//! The frames on the socket: a u32 length, a tag, and the fields in order. Numbers are little-endian.

use std::io::{ErrorKind, Read, Write};

use crate::parts::Refusal;
use crate::{
    AddressAnswer, AddressOp, Answer, Changes, Entry, Fault, Gas, GasReport, Hash, Job, Lane,
    LastAccess, Order, Outcome, RunError,
};

pub(crate) const VERSION: u32 = 2;
const MOST: usize = 128 << 20;

/// What the launcher says of code that it took
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    /// The hash that names it
    pub code: Hash,
    /// The names of its entry points
    pub entries: Vec<String>,
    /// What it needs of the chain
    pub capabilities: Vec<String>,
    /// Whether it has the six IBC entry points
    pub has_ibc: bool,
    /// Its `cw_migrate_version`
    pub migrate_version: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Frame {
    Hello(u32),
    Store(bool, Vec<u8>),
    Run(Work),
    Welcome(u32, Hash),
    Stored(Taken),
    Refused(Refusal),
    Outcome(Outcome),
    Fault(Fault),
    Get(Vec<Vec<u8>>),
    Range(Option<Vec<u8>>, Option<Vec<u8>>, Order, u32),
    Query(Vec<u8>, u64, Changes),
    Address(AddressOp, Vec<u8>),
    Values(Vec<Option<Vec<u8>>>),
    Entries(Vec<(Vec<u8>, Vec<u8>)>),
    Answer(Answer),
    AddressAnswer(AddressAnswer),
}

/// A [`Job`], with an equality for the tests
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Work {
    pub code: Hash,
    pub entry: Entry,
    pub args: Vec<Vec<u8>>,
    pub gas_limit: u64,
    pub prefix_len: u32,
    pub lane: Lane,
}
impl From<Work> for Job {
    fn from(w: Work) -> Job {
        Job {
            code: w.code,
            entry: w.entry,
            args: w.args,
            gas_limit: w.gas_limit,
            prefix_len: w.prefix_len,
            lane: w.lane,
        }
    }
}
impl From<&Job> for Work {
    fn from(j: &Job) -> Work {
        Work {
            code: j.code,
            entry: j.entry,
            args: j.args.clone(),
            gas_limit: j.gas_limit,
            prefix_len: j.prefix_len,
            lane: j.lane,
        }
    }
}

struct Out(Vec<u8>);
impl Out {
    fn u8(&mut self, x: u8) {
        self.0.push(x);
    }
    fn u32(&mut self, x: u32) {
        self.0.extend_from_slice(&x.to_le_bytes());
    }
    fn u64(&mut self, x: u64) {
        self.0.extend_from_slice(&x.to_le_bytes());
    }
    // A frame that would be longer than a u32 can say is refused by its whole length.
    fn count(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }
    fn bytes(&mut self, b: &[u8]) {
        self.count(b.len());
        self.0.extend_from_slice(b);
    }
    fn list<T>(&mut self, all: &[T], one: impl Fn(&mut Self, &T)) {
        self.count(all.len());
        for x in all {
            one(self, x);
        }
    }
    fn opt<T>(&mut self, x: Option<&T>, one: impl Fn(&mut Self, &T)) {
        self.u8(u8::from(x.is_some()));
        if let Some(x) = x {
            one(self, x);
        }
    }
    fn changes(&mut self, c: &Changes) {
        self.list(c, |o, (k, v)| {
            o.bytes(k);
            o.opt(v.as_ref(), |o, v| o.bytes(v));
        });
    }
    fn report(&mut self, g: &GasReport) {
        for x in [g.limit, g.remaining, g.used_externally, g.used_internally] {
            self.u64(x);
        }
    }
    fn answer(&mut self, kind: u8, b: &[u8], gas: Gas) {
        self.u8(kind);
        self.bytes(b);
        self.u64(gas.internal);
        self.u64(gas.external);
    }
}

pub(crate) fn encode(frame: &Frame) -> Vec<u8> {
    let mut o = Out(vec![0; 5]);
    let tag = match frame {
        Frame::Hello(v) => {
            o.u32(*v);
            1
        }
        Frame::Store(checked, wasm) => {
            o.u8(u8::from(*checked));
            o.bytes(wasm);
            2
        }
        Frame::Run(w) => {
            o.0.extend_from_slice(&w.code);
            o.u8(w.entry as u8);
            o.list(&w.args, |o, a| o.bytes(a));
            o.u64(w.gas_limit);
            o.u32(w.prefix_len);
            o.u8(w.lane as u8);
            3
        }
        Frame::Welcome(v, engine) => {
            o.u32(*v);
            o.0.extend_from_slice(engine);
            65
        }
        Frame::Stored(t) => {
            o.0.extend_from_slice(&t.code);
            for names in [&t.entries, &t.capabilities] {
                o.list(names, |o, n| o.bytes(n.as_bytes()));
            }
            o.u8(u8::from(t.has_ibc));
            o.opt(t.migrate_version.as_ref(), |o, n| o.u64(*n));
            66
        }
        Frame::Refused(r) => {
            o.0.extend_from_slice(&r.reason.to_le_bytes());
            o.bytes(r.text.as_bytes());
            67
        }
        Frame::Outcome(Outcome::Ok {
            reply,
            changes,
            gas,
            logs,
        }) => {
            o.bytes(reply);
            o.changes(changes);
            o.report(gas);
            o.list(logs, |o, l| o.bytes(l));
            68
        }
        Frame::Outcome(Outcome::Failed {
            error,
            last,
            gas,
            logs,
        }) => {
            // The text of an end for want of gas: the numbers of the last access, if there was one
            let numbers = last.as_ref().map_or(Vec::new(), |l| {
                [l.external, l.left]
                    .iter()
                    .chain(&l.pieces)
                    .flat_map(|x| x.to_le_bytes())
                    .collect()
            });
            let (kind, text): (u8, &[u8]) = match error {
                RunError::OutOfGas => (0, &numbers),
                RunError::Aborted(m) => (1, m),
                RunError::Trap => (2, b""),
                RunError::Refused(why) => (3, why.as_bytes()),
                RunError::StackFull => (4, b""),
                RunError::NoSuchEntry => (5, b""),
                RunError::Chain(why) => (6, why.as_bytes()),
            };
            o.u8(kind);
            o.bytes(text);
            o.report(gas);
            o.list(logs, |o, l| o.bytes(l));
            69
        }
        Frame::Fault(f) => {
            let (kind, text) = match f {
                Fault::UnknownCode => (0, ""),
                Fault::Timeout => (1, ""),
                Fault::Broken(why) => (2, why.as_str()),
                Fault::Unstable => (3, ""),
                Fault::Overloaded => (4, ""),
                Fault::Client(why) => (5, why.as_str()),
                Fault::Io(why) => (6, why.as_str()),
            };
            o.u8(kind);
            o.bytes(text.as_bytes());
            70
        }
        Frame::Get(keys) => {
            o.list(keys, |o, k| o.bytes(k));
            80
        }
        Frame::Range(start, end, order, limit) => {
            for b in [start, end] {
                o.opt(b.as_ref(), |o, b| o.bytes(b));
            }
            o.u8(*order as u8);
            o.u32(*limit);
            81
        }
        Frame::Query(request, gas, changes) => {
            o.bytes(request);
            o.u64(*gas);
            o.changes(changes);
            82
        }
        Frame::Address(op, input) => {
            o.u8(*op as u8);
            o.bytes(input);
            83
        }
        Frame::Values(values) => {
            o.list(values, |o, v| o.opt(v.as_ref(), |o, v| o.bytes(v)));
            96
        }
        Frame::Entries(entries) => {
            o.list(entries, |o, (k, v)| {
                o.bytes(k);
                o.bytes(v);
            });
            97
        }
        Frame::Answer(a) => {
            match a {
                Answer::Ok(b, gas) => o.answer(0, b, *gas),
                Answer::Fatal(why, gas) => o.answer(1, why.as_bytes(), *gas),
            }
            98
        }
        Frame::AddressAnswer(a) => {
            match a {
                AddressAnswer::Ok(b, gas) => o.answer(0, b, *gas),
                AddressAnswer::Text(b, gas) => o.answer(1, b, *gas),
                AddressAnswer::Fatal(why, gas) => o.answer(2, why.as_bytes(), *gas),
            }
            99
        }
    };
    let n = u32::try_from(o.0.len() - 4)
        .unwrap_or(u32::MAX)
        .to_le_bytes();
    for (at, b) in n.into_iter().chain([tag]).enumerate() {
        if let Some(x) = o.0.get_mut(at) {
            *x = b;
        }
    }
    o.0
}

struct In<'a>(&'a [u8]);
impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        self.array().map(|[b]| b)
    }
    fn flag(&mut self) -> Option<bool> {
        match self.u8()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    fn bytes(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        self.take(n).map(<[u8]>::to_vec)
    }
    fn text(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?).ok()
    }
    /// Nothing is set aside for a count that the frame can't have.
    fn list<T>(&mut self, one: impl Fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let n = self.u32()?;
        (0..n).map(|_| one(self)).collect()
    }
    fn opt<T>(&mut self, one: impl Fn(&mut Self) -> Option<T>) -> Option<Option<T>> {
        if self.flag()? {
            one(self).map(Some)
        } else {
            Some(None)
        }
    }
    fn changes(&mut self) -> Option<Changes> {
        self.list(|i| Some((i.bytes()?, i.opt(In::bytes)?)))
    }
    fn gas(&mut self) -> Option<Gas> {
        Some(Gas {
            internal: self.u64()?,
            external: self.u64()?,
        })
    }
    fn report(&mut self) -> Option<GasReport> {
        Some(GasReport {
            limit: self.u64()?,
            remaining: self.u64()?,
            used_externally: self.u64()?,
            used_internally: self.u64()?,
        })
    }
}

/// Reads a frame without its length. Nothing may be left over.
pub(crate) fn decode(frame: &[u8]) -> Option<Frame> {
    let mut i = In(frame);
    let it = match i.u8()? {
        1 => Frame::Hello(i.u32()?),
        2 => Frame::Store(i.flag()?, i.bytes()?),
        3 => Frame::Run(Work {
            code: i.array()?,
            entry: Entry::from_code(i.u8()?)?,
            args: i.list(In::bytes)?,
            gas_limit: i.u64()?,
            prefix_len: i.u32()?,
            lane: Lane::from_code(i.u8()?)?,
        }),
        65 => Frame::Welcome(i.u32()?, i.array()?),
        66 => Frame::Stored(Taken {
            code: i.array()?,
            entries: i.list(In::text)?,
            capabilities: i.list(In::text)?,
            has_ibc: i.flag()?,
            migrate_version: i.opt(In::u64)?,
        }),
        67 => Frame::Refused(Refusal {
            reason: u16::from_le_bytes(i.array()?),
            text: i.text()?,
        }),
        68 => Frame::Outcome(Outcome::Ok {
            reply: i.bytes()?,
            changes: i.changes()?,
            gas: i.report()?,
            logs: i.list(In::bytes)?,
        }),
        69 => {
            let (kind, text) = (i.u8()?, i.bytes()?);
            let words = |b: Vec<u8>| String::from_utf8(b).ok();
            let mut last = None;
            let error = match kind {
                0 => {
                    let (numbers, rest) = text.as_chunks::<8>();
                    let mut numbers = numbers.iter().map(|b| u64::from_le_bytes(*b));
                    if !rest.is_empty() {
                        return None;
                    }
                    if let Some(external) = numbers.next() {
                        last = Some(LastAccess {
                            external,
                            left: numbers.next()?,
                            pieces: numbers.collect(),
                        });
                    }
                    RunError::OutOfGas
                }
                1 => RunError::Aborted(text),
                2 => RunError::Trap,
                3 => RunError::Refused(words(text)?),
                4 => RunError::StackFull,
                5 => RunError::NoSuchEntry,
                6 => RunError::Chain(words(text)?),
                _ => return None,
            };
            Frame::Outcome(Outcome::Failed {
                error,
                last,
                gas: i.report()?,
                logs: i.list(In::bytes)?,
            })
        }
        70 => {
            let (kind, text) = (i.u8()?, i.text()?);
            Frame::Fault(match kind {
                0 => Fault::UnknownCode,
                1 => Fault::Timeout,
                2 => Fault::Broken(text),
                3 => Fault::Unstable,
                4 => Fault::Overloaded,
                5 => Fault::Client(text),
                6 => Fault::Io(text),
                _ => return None,
            })
        }
        80 => Frame::Get(i.list(In::bytes)?),
        81 => {
            let (start, end) = (i.opt(In::bytes)?, i.opt(In::bytes)?);
            let order = match i.u8()? {
                1 => Order::Up,
                2 => Order::Down,
                _ => return None,
            };
            Frame::Range(start, end, order, i.u32()?)
        }
        82 => Frame::Query(i.bytes()?, i.u64()?, i.changes()?),
        83 => {
            let op = match i.u8()? {
                0 => AddressOp::Validate,
                1 => AddressOp::Canonicalize,
                2 => AddressOp::Humanize,
                _ => return None,
            };
            Frame::Address(op, i.bytes()?)
        }
        96 => Frame::Values(i.list(|i| i.opt(In::bytes))?),
        97 => Frame::Entries(i.list(|i| Some((i.bytes()?, i.bytes()?)))?),
        98 => {
            let (kind, b) = (i.u8()?, i.bytes()?);
            Frame::Answer(match kind {
                0 => Answer::Ok(b, i.gas()?),
                1 => Answer::Fatal(String::from_utf8(b).ok()?, i.gas()?),
                _ => return None,
            })
        }
        99 => {
            let (kind, b) = (i.u8()?, i.bytes()?);
            Frame::AddressAnswer(match kind {
                0 => AddressAnswer::Ok(b, i.gas()?),
                1 => AddressAnswer::Text(b, i.gas()?),
                2 => AddressAnswer::Fatal(String::from_utf8(b).ok()?, i.gas()?),
                _ => return None,
            })
        }
        _ => return None,
    };
    i.0.is_empty().then_some(it)
}

pub(crate) fn send(mut to: impl Write, frame: &Frame) -> Result<(), Fault> {
    let bytes = encode(frame);
    if bytes.len() - 4 > MOST {
        return Err(Fault::Client("a frame would be longer than 128 MiB".into()));
    }
    to.write_all(&bytes)
        .map_err(|e| Fault::Client(e.to_string()))
}

/// The next frame, or nothing if the other side has closed the connection between two frames.
pub(crate) fn receive(mut from: impl Read) -> Result<Option<Frame>, Fault> {
    let gone = |e: std::io::Error| Fault::Client(e.to_string());
    let mut n = [0; 4];
    match from.read_exact(&mut n[..1]) {
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
            ) =>
        {
            return Ok(None);
        }
        r => r.map_err(gone)?,
    }
    from.read_exact(&mut n[1..]).map_err(gone)?;
    let n = u32::from_le_bytes(n) as usize;
    if n > MOST {
        return Err(Fault::Client("a frame is longer than 128 MiB".into()));
    }
    // The buffer grows with what comes, and not with what the other side says.
    let mut frame = Vec::with_capacity(n.min(1 << 16));
    from.take(n as u64).read_to_end(&mut frame).map_err(gone)?;
    if frame.len() != n {
        return Err(Fault::Client("a frame ends too early".into()));
    }
    decode(&frame)
        .map(Some)
        .ok_or_else(|| Fault::Client("a frame makes no sense".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Frame> {
        let b = |s: &str| s.as_bytes().to_vec();
        let gas = GasReport {
            limit: 9,
            remaining: 4,
            used_externally: 2,
            used_internally: 3,
        };
        let g = Gas {
            internal: 5,
            external: 6,
        };
        let changes = vec![(b("k"), Some(b("v"))), (b("l"), None)];
        let failed = |error| {
            Frame::Outcome(Outcome::Failed {
                last: (error == RunError::OutOfGas).then(|| LastAccess {
                    external: 1,
                    left: 2,
                    pieces: vec![3, 4, 5],
                }),
                error,
                gas,
                logs: vec![b("log")],
            })
        };
        vec![
            Frame::Hello(VERSION),
            Frame::Store(true, b("wasm")),
            Frame::Welcome(VERSION, [7; 32]),
            Frame::Run(Work {
                code: [1; 32],
                entry: Entry::IbcDestinationCallback,
                args: vec![b("{}"), b("")],
                gas_limit: u64::MAX,
                prefix_len: 33,
                lane: Lane::Query,
            }),
            Frame::Stored(Taken {
                code: [2; 32],
                entries: vec!["sudo".into()],
                capabilities: vec![],
                has_ibc: true,
                migrate_version: Some(3),
            }),
            Frame::Refused(Refusal {
                reason: 300,
                text: "no".into(),
            }),
            Frame::Outcome(Outcome::Ok {
                reply: b("ok"),
                changes: changes.clone(),
                gas,
                logs: vec![],
            }),
            failed(RunError::OutOfGas),
            failed(RunError::Aborted(vec![255])),
            failed(RunError::Trap),
            failed(RunError::Refused("r".into())),
            failed(RunError::StackFull),
            failed(RunError::NoSuchEntry),
            failed(RunError::Chain("c".into())),
            Frame::Fault(Fault::UnknownCode),
            Frame::Fault(Fault::Timeout),
            Frame::Fault(Fault::Broken("b".into())),
            Frame::Fault(Fault::Unstable),
            Frame::Fault(Fault::Overloaded),
            Frame::Fault(Fault::Client("c".into())),
            Frame::Fault(Fault::Io("i".into())),
            Frame::Get(vec![b("k"), b("")]),
            Frame::Range(None, Some(b("e")), Order::Down, 5),
            Frame::Query(b("q"), 8, changes),
            Frame::Address(AddressOp::Humanize, b("a")),
            Frame::Values(vec![None, Some(b(""))]),
            Frame::Entries(vec![(b("k"), b("v"))]),
            Frame::Answer(Answer::Ok(b("a"), g)),
            Frame::Answer(Answer::Fatal("f".into(), g)),
            Frame::AddressAnswer(AddressAnswer::Ok(b("a"), g)),
            Frame::AddressAnswer(AddressAnswer::Text(vec![254], g)),
            Frame::AddressAnswer(AddressAnswer::Fatal("f".into(), g)),
        ]
    }

    #[test]
    fn frames() {
        for f in all() {
            let bytes = encode(&f);
            assert_eq!(receive(&bytes[..]), Ok(Some(f.clone())));
            // No frame that is cut or has a byte more is read.
            for n in 1..bytes.len() {
                assert!(receive(&bytes[..n]).is_err(), "{f:?} cut to {n}");
                assert!(decode(&bytes[4..n.max(4)]).is_none(), "{f:?} cut to {n}");
            }
            assert!(decode(&[&bytes[4..], &[0]].concat()).is_none(), "{f:?}");
        }
        assert_eq!(receive(&[][..]), Ok(None));
        assert!(receive(&[1, 0, 0, 0, 200][..]).is_err());
        assert!(receive(&u32::MAX.to_le_bytes()[..]).is_err());
        // A list that says it has 4 billion items
        assert!(decode(&[80, 255, 255, 255, 255]).is_none());
    }

    #[test]
    fn numbers_as_agreed() {
        assert_eq!(encode(&Frame::Hello(VERSION)), [5, 0, 0, 0, 1, 2, 0, 0, 0]);
        let tags: Vec<u8> = all().iter().map(|f| encode(f)[4]).collect();
        assert_eq!(
            tags,
            [
                1, 2, 65, 3, 66, 67, 68, 69, 69, 69, 69, 69, 69, 69, 70, 70, 70, 70, 70, 70, 70,
                80, 81, 82, 83, 96, 97, 98, 98, 99, 99, 99
            ]
        );
    }
}
