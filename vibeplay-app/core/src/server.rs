//! The VibePlay as the server on the local network (docs/vibeplay.md): what it does with each connection QingOS
//! hands it. It touches no socket and reads no clock: the app passes in the connection events, the time in
//! milliseconds and the randomness, and carries out the [`Out`] it gets back.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::identity::{Computer, Identity};
use crate::noise::{Responder, Session};

/// A VibePlay keeps up to this many paired computers.
pub const MAX_COMPUTERS: usize = 4;
/// Wrong codes before the VibePlay makes a new one.
pub const CODE_TRIES: u8 = 3;
/// How long one pairing code lasts.
pub const CODE_LIFETIME_MS: u64 = 10 * 60 * 1000;
/// A linked computer that has sent nothing this long is gone. It sends a heartbeat every 5 s.
pub const SILENCE_MS: u64 = 15 * 1000;
/// A connection that hasn't finished its handshake or its pairing in this long is closed.
pub const HANDSHAKE_MS: u64 = 10 * 1000;
/// Failed pairings one address gets before it must wait.
pub const FREE_FAILURES: u32 = 2;
/// The first wait; each failure after it doubles the wait, up to [`MAX_WAIT_MS`].
pub const FIRST_WAIT_MS: u64 = 1000;
pub const MAX_WAIT_MS: u64 = 60 * 1000;
/// An address that hasn't failed in this long starts again from nothing.
pub const FAILURES_FORGOTTEN_MS: u64 = 10 * 60 * 1000;
/// Addresses whose failures are kept; the oldest goes first.
const MAX_SOURCES: usize = 64;

/// Fills a buffer from the system's random source.
pub type Random = Box<dyn FnMut(&mut [u8]) + Send>;

/// What the app must do.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// Send this line on this connection.
    Send(u64, String),
    /// Close this connection.
    Close(u64),
    /// The paired computers changed: keep them.
    Computers,
    /// A paired computer linked, by its name.
    Linked(String),
    /// The linked computer went away.
    Unlinked,
    /// A line from the linked computer.
    Event(Value),
}

/// The pairing code on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub digits: String,
    until: u64,
    wrong: u8,
}

enum Conn {
    /// `link.noise` is sent; the first line from the computer comes next.
    Opened,
    /// `vibeplay.pair_start` came; the first XX message comes next.
    PairStarted,
    /// The second XX message is sent; the third comes next.
    Pairing(Box<Responder>),
    /// XX is done; the sealed `vibeplay.pair` comes next.
    PairSession { computer: [u8; 32], session: Session },
    /// IK is done and this is the linked computer.
    Linked { computer: [u8; 32], session: Session },
}

struct Connection {
    conn: Conn,
    /// When it opened, or when the linked computer last sent a line.
    heard: u64,
    /// The address it came from, without the port.
    source: String,
}

/// Failed pairings from one address.
struct Failures {
    count: u32,
    /// The last failure.
    at: u64,
    /// No pairing from this address before this.
    wait_until: u64,
}

pub struct Server {
    identity: Identity,
    build: String,
    computers: Vec<Computer>,
    conns: BTreeMap<u64, Connection>,
    linked: Option<u64>,
    /// Only while the pairing screen is up (dragon, 2026-12-13): pairing is closed the rest of the time.
    code: Option<Code>,
    failures: BTreeMap<String, Failures>,
    random: Random,
}

/// `192.168.1.20:51234` or `[fe80::1]:51234` without the port.
fn host(peer: &str) -> &str {
    let host = peer.rsplit_once(':').map_or(peer, |(host, _)| host);
    host.trim_start_matches('[').trim_end_matches(']')
}

fn line(event: &str, fields: Value) -> String {
    let mut value = json!({"version": 1, "event": event});
    if let (Some(map), Value::Object(fields)) = (value.as_object_mut(), fields) {
        map.extend(fields);
    }
    value.to_string()
}

impl Server {
    /// `random` fills a buffer from the system's random source. Pairing is closed until [`Self::show_code`].
    pub fn new(identity: Identity, computers: Vec<Computer>, build: &str, random: Random) -> Self {
        Self { identity, build: build.to_owned(), computers, conns: BTreeMap::new(), linked: None, code: None, failures: BTreeMap::new(), random }
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn computers(&self) -> &[Computer] {
        &self.computers
    }

    /// The code to show, while the pairing screen is up.
    pub fn code(&self) -> Option<&str> {
        self.code.as_ref().map(|code| code.digits.as_str())
    }

    /// The linked computer's name.
    pub fn linked(&self) -> Option<&str> {
        let Conn::Linked { computer, .. } = &self.conns.get(&self.linked?)?.conn else { return None };
        self.computers.iter().find(|c| c.key == *computer).map(|c| c.name.as_str())
    }

    fn new_code(&mut self, now: u64) {
        let mut bytes = [0u8; 8];
        (self.random)(&mut bytes);
        let digits = format!("{:06}", u64::from_le_bytes(bytes) % 1_000_000);
        self.code = Some(Code { digits, until: now + CODE_LIFETIME_MS, wrong: 0 });
    }

    fn ephemeral(&mut self) -> [u8; 32] {
        let mut key = [0u8; 32];
        (self.random)(&mut key);
        key
    }

    /// The pairing screen comes up: pairing opens, with a new code.
    pub fn show_code(&mut self, now: u64) {
        self.new_code(now);
    }

    /// The pairing screen goes away: pairing closes, and the code with it.
    pub fn hide_code(&mut self) {
        self.code = None;
    }

    /// Forget computers, from the menu: forget them all and close every connection.
    pub fn forget_all(&mut self) -> Vec<Out> {
        let mut out: Vec<Out> = self.conns.keys().map(|&id| Out::Close(id)).collect();
        if self.linked.take().is_some() {
            out.push(Out::Unlinked);
        }
        self.conns.clear();
        self.computers.clear();
        out.push(Out::Computers);
        out
    }

    /// A computer connected from `peer`, `host:port`.
    pub fn open(&mut self, id: u64, peer: &str, now: u64) -> Vec<Out> {
        self.conns.insert(id, Connection { conn: Conn::Opened, heard: now, source: host(peer).to_owned() });
        vec![Out::Send(id, line("link.noise", json!({"vibeplay": self.identity.key()})))]
    }

    /// A connection closed, from either end.
    pub fn closed(&mut self, id: u64) -> Vec<Out> {
        self.conns.remove(&id);
        if self.linked == Some(id) {
            self.linked = None;
            return vec![Out::Unlinked];
        }
        Vec::new()
    }

    fn drop_conn(&mut self, id: u64, mut out: Vec<Out>) -> Vec<Out> {
        out.extend(self.closed(id));
        out.push(Out::Close(id));
        out
    }

    /// A pairing from `source` failed: after [`FREE_FAILURES`], it waits, longer each time.
    fn failed(&mut self, source: &str, now: u64) {
        if !self.failures.contains_key(source) && self.failures.len() >= MAX_SOURCES {
            let oldest = self.failures.iter().min_by_key(|(_, f)| f.at).map(|(source, _)| source.clone());
            oldest.map(|source| self.failures.remove(&source));
        }
        let failures = self.failures.entry(source.to_owned()).or_insert(Failures { count: 0, at: now, wait_until: 0 });
        if now.saturating_sub(failures.at) >= FAILURES_FORGOTTEN_MS {
            failures.count = 0;
        }
        failures.count += 1;
        failures.at = now;
        if let Some(over) = failures.count.checked_sub(FREE_FAILURES + 1) {
            failures.wait_until = now + (FIRST_WAIT_MS << over.min(16)).min(MAX_WAIT_MS);
        }
    }

    /// How long `source` must still wait before it may pair, if at all.
    fn waiting(&self, source: &str, now: u64) -> Option<u64> {
        self.failures.get(source).map(|f| f.wait_until.saturating_sub(now)).filter(|&wait| wait > 0)
    }

    /// A pairing that broke off before its answer counts as a failure.
    fn drop_pairing(&mut self, id: u64, source: &str, now: u64) -> Vec<Out> {
        self.failed(source, now);
        self.drop_conn(id, Vec::new())
    }

    /// A line from a computer.
    pub fn line(&mut self, id: u64, text: &str, now: u64) -> Vec<Out> {
        let Some(connection) = self.conns.remove(&id) else { return Vec::new() };
        match connection.conn {
            Conn::Opened if text.starts_with('{') => {
                let start = serde_json::from_str::<Value>(text).ok().filter(|value| value["event"] == "vibeplay.pair_start");
                if start.is_none() {
                    return self.drop_conn(id, vec![Out::Send(id, line("link.error", json!({"code": "bad_message"})))]);
                }
                // An address that failed too often waits, and the VibePlay does no Noise for it meanwhile.
                if let Some(wait) = self.waiting(&connection.source, now) {
                    let refusal = line("vibeplay.pair_error", json!({"reason": "wait", "wait_ms": wait}));
                    return self.drop_conn(id, vec![Out::Send(id, refusal)]);
                }
                self.conns.insert(id, Connection { conn: Conn::PairStarted, ..connection });
                Vec::new()
            }
            Conn::Opened => self.link(id, text, connection.source, now),
            Conn::PairStarted => {
                let mut responder = Responder::pair(self.identity.noise_secret(), self.ephemeral());
                let Some(reply) = responder.read(text).and_then(|()| responder.write()) else { return self.drop_pairing(id, &connection.source, now) };
                self.conns.insert(id, Connection { conn: Conn::Pairing(Box::new(responder)), ..connection });
                vec![Out::Send(id, reply)]
            }
            Conn::Pairing(mut responder) => {
                let session = responder.read(text).and_then(|()| Some((responder.remote()?, responder.finish()?)));
                let Some((computer, session)) = session else { return self.drop_pairing(id, &connection.source, now) };
                self.conns.insert(id, Connection { conn: Conn::PairSession { computer, session }, ..connection });
                Vec::new()
            }
            Conn::PairSession { computer, mut session } => {
                let request = session.open(text).and_then(|text| serde_json::from_str::<Value>(&text).ok());
                let Some(request) = request.filter(|request| request["event"] == "vibeplay.pair") else {
                    return self.drop_pairing(id, &connection.source, now);
                };
                let mut out = Vec::new();
                let answer = self.pair(computer, &request, &connection.source, now, &mut out);
                out.extend(session.seal(&answer).map(|sealed| Out::Send(id, sealed)));
                self.drop_conn(id, out)
            }
            Conn::Linked { computer, mut session } => {
                let Some(event) = session.open(text).and_then(|text| serde_json::from_str::<Value>(&text).ok()) else {
                    return self.drop_conn(id, Vec::new());
                };
                if event["event"] == "vibeplay.unpair" {
                    self.computers.retain(|c| c.key != computer);
                    return self.drop_conn(id, vec![Out::Computers]);
                }
                self.conns.insert(id, Connection { conn: Conn::Linked { computer, session }, heard: now, ..connection });
                vec![Out::Event(event)]
            }
        }
    }

    /// Checks the code in `vibeplay.pair` and returns the answer to seal. With the pairing screen down, the answer is
    /// `closed` and no code is made or used up.
    fn pair(&mut self, computer: [u8; 32], request: &Value, source: &str, now: u64, out: &mut Vec<Out>) -> String {
        self.expire(now);
        let known = self.computers.iter().any(|c| c.key == computer);
        let Some(code) = self.code.as_mut() else {
            self.failed(source, now);
            return line("vibeplay.pair_error", json!({"reason": "closed"}));
        };
        if request["code"].as_str() != Some(code.digits.as_str()) {
            code.wrong += 1;
            if code.wrong >= CODE_TRIES {
                self.new_code(now);
            }
            self.failed(source, now);
            return line("vibeplay.pair_error", json!({"reason": "code"}));
        }
        if !known && self.computers.len() >= MAX_COMPUTERS {
            return line("vibeplay.pair_error", json!({"reason": "full"}));
        }
        let name = request["name"].as_str().unwrap_or_default().chars().take(64).collect();
        self.computers.retain(|c| c.key != computer);
        self.computers.push(Computer { key: computer, name });
        self.code = None;
        self.failures.remove(source);
        out.push(Out::Computers);
        line("vibeplay.paired", json!({}))
    }

    /// The first IK message: a paired computer links, unless another one has the VibePlay.
    fn link(&mut self, id: u64, text: &str, source: String, now: u64) -> Vec<Out> {
        let mut responder = Responder::link(self.identity.noise_secret(), self.ephemeral());
        let paired = responder.read(text).and_then(|()| responder.remote()).filter(|remote| self.computers.iter().any(|c| c.key == *remote));
        let Some(computer) = paired else {
            return self.drop_conn(id, vec![Out::Send(id, line("link.error", json!({"code": "auth"})))]);
        };
        let Some((reply, mut session)) = responder.write().and_then(|reply| Some((reply, responder.finish()?))) else {
            return self.drop_conn(id, Vec::new());
        };
        let mut out = vec![Out::Send(id, reply)];
        if let Some(owner) = self.linked() {
            let busy = line("link.busy", json!({"reason": "linked", "owner": owner}));
            out.extend(session.seal(&busy).map(|sealed| Out::Send(id, sealed)));
            return self.drop_conn(id, out);
        }
        let hello = line("vibeplay.hello", json!({"build": self.build, "name": self.identity.name(), "screen": [720, 480]}));
        out.extend(session.seal(&hello).map(|sealed| Out::Send(id, sealed)));
        self.conns.insert(id, Connection { conn: Conn::Linked { computer, session }, heard: now, source });
        self.linked = Some(id);
        let name = self.linked().unwrap_or_default().to_owned();
        out.push(Out::Linked(name));
        out
    }

    /// A line for the linked computer: `button` or `focus`. Nothing happens when none is linked.
    pub fn send(&mut self, text: &str) -> Vec<Out> {
        let Some(id) = self.linked else { return Vec::new() };
        let Some(Connection { conn: Conn::Linked { session, .. }, .. }) = self.conns.get_mut(&id) else { return Vec::new() };
        match session.seal(text) {
            Some(sealed) => vec![Out::Send(id, sealed)],
            None => self.drop_conn(id, Vec::new()),
        }
    }

    /// A code that ran out closes pairing: the screen goes back.
    fn expire(&mut self, now: u64) {
        if self.code.as_ref().is_some_and(|code| now >= code.until) {
            self.code = None;
        }
    }

    /// Once a frame or so: a code that ran out closes pairing, and connections that went quiet are closed.
    pub fn tick(&mut self, now: u64) -> Vec<Out> {
        self.expire(now);
        let stale: Vec<u64> = self
            .conns
            .iter()
            .filter(|(_, c)| {
                let limit = if matches!(c.conn, Conn::Linked { .. }) { SILENCE_MS } else { HANDSHAKE_MS };
                now.saturating_sub(c.heard) >= limit
            })
            .map(|(&id, _)| id)
            .collect();
        stale.into_iter().fold(Vec::new(), |out, id| self.drop_conn(id, out))
    }
}

#[cfg(test)]
mod tests;
