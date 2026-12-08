//! A minimal nREPL client over the IDE's local-socket API.

use openidea_plugin::{Error, host};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Int(i64),
    Str(String),
    List(Vec<Value>),
    Dict(Vec<(String, Value)>),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    fn statuses(&self) -> Vec<&str> {
        match self.get("status") {
            Some(Value::List(items)) => items.iter().filter_map(|v| if let Value::Str(s) = v { Some(s.as_str()) } else { None }).collect(),
            _ => vec![],
        }
    }
}

pub fn encode(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Int(i) => out.extend(format!("i{i}e").bytes()),
        Value::Str(s) => {
            out.extend(format!("{}:", s.len()).bytes());
            out.extend(s.bytes());
        }
        Value::List(items) => {
            out.push(b'l');
            items.iter().for_each(|i| encode(i, out));
            out.push(b'e');
        }
        Value::Dict(entries) => {
            out.push(b'd');
            for (k, v) in entries {
                encode(&Value::Str(k.clone()), out);
                encode(v, out);
            }
            out.push(b'e');
        }
    }
}

/// One value from the front of `buf` and the bytes it took; `None` while incomplete.
pub fn decode(buf: &[u8]) -> Option<(Value, usize)> {
    match *buf.first()? {
        b'i' => {
            let end = buf.iter().position(|&b| b == b'e')?;
            Some((Value::Int(std::str::from_utf8(&buf[1..end]).ok()?.parse().ok()?), end + 1))
        }
        b'l' | b'd' => {
            let mut at = 1;
            let mut items = Vec::new();
            while *buf.get(at)? != b'e' {
                let (v, n) = decode(&buf[at..])?;
                items.push(v);
                at += n;
            }
            let value = if buf[0] == b'l' {
                Value::List(items)
            } else {
                let mut entries = Vec::new();
                let mut it = items.into_iter();
                while let (Some(Value::Str(k)), Some(v)) = (it.next(), it.next()) {
                    entries.push((k, v));
                }
                Value::Dict(entries)
            };
            Some((value, at + 1))
        }
        _ => {
            let colon = buf.iter().position(|&b| b == b':')?;
            let len: usize = std::str::from_utf8(&buf[..colon]).ok()?.parse().ok()?;
            let bytes = buf.get(colon + 1..colon + 1 + len)?;
            Some((Value::Str(String::from_utf8_lossy(bytes).into_owned()), colon + 1 + len))
        }
    }
}

pub fn msg(entries: &[(&str, &str)]) -> Value {
    Value::Dict(entries.iter().map(|(k, v)| (k.to_string(), Value::Str(v.to_string()))).collect())
}

/// What an evaluation printed and returned.
#[derive(Default, Debug)]
pub struct Reply {
    pub out: String,
    pub values: Vec<String>,
    pub ns: Option<String>,
    pub failed: bool,
}

pub struct Client {
    conn: host::Connection,
    buf: Vec<u8>,
    next_id: u32,
}

impl Client {
    pub fn connect(socket: &str) -> Result<Self, Error> {
        Ok(Self { conn: host::ipc_connect(socket)?, buf: Vec::new(), next_id: 0 })
    }

    fn send(&mut self, mut m: Value) -> Result<String, Error> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        if let Value::Dict(entries) = &mut m {
            entries.push(("id".into(), Value::Str(id.clone())));
        }
        let mut bytes = Vec::new();
        encode(&m, &mut bytes);
        self.conn.write(&bytes)?;
        Ok(id)
    }

    fn recv(&mut self) -> Result<Option<Value>, Error> {
        loop {
            if let Some((v, n)) = decode(&self.buf) {
                self.buf.drain(..n);
                return Ok(Some(v));
            }
            let started = Instant::now();
            let chunk = self.conn.read(1 << 20, 1000)?;
            if chunk.is_empty() {
                // An empty read well before the timeout is the end of the stream.
                return if started.elapsed() < Duration::from_millis(500) { Err("the nREPL server closed the connection".into()) } else { Ok(None) };
            }
            self.buf.extend(chunk);
        }
    }

    /// Sends `m` and gathers the responses to it until `done`. `keep_going` is
    /// asked between reads; returning false interrupts the request.
    pub fn request(&mut self, m: Value, mut keep_going: impl FnMut() -> bool) -> Result<Reply, Error> {
        let session = m.str("session").map(str::to_owned);
        let id = self.send(m)?;
        let mut reply = Reply::default();
        loop {
            let Some(r) = self.recv()? else {
                if !keep_going() {
                    let mut stop = vec![("op", "interrupt"), ("interrupt-id", id.as_str())];
                    if let Some(s) = &session {
                        stop.push(("session", s));
                    }
                    self.send(msg(&stop))?;
                    return Err(Error::Cancelled);
                }
                continue;
            };
            if r.str("id") != Some(&id) {
                continue;
            }
            for key in ["out", "err"] {
                reply.out.extend(r.str(key));
            }
            reply.values.extend(r.str("value").map(str::to_owned));
            if let Some(ns) = r.str("ns") {
                reply.ns = Some(ns.to_owned());
            }
            if let Some(session) = r.str("new-session") {
                reply.values.push(session.to_owned());
            }
            let status = r.statuses();
            if status.iter().any(|s| matches!(*s, "eval-error" | "error" | "unknown-session")) {
                reply.failed = true;
            }
            if status.contains(&"unknown-session") {
                return Err(Error::NotFound("nREPL session".into()));
            }
            if status.contains(&"done") {
                return Ok(reply);
            }
        }
    }

    pub fn clone_session(&mut self) -> Result<String, Error> {
        self.request(msg(&[("op", "clone")]), || true)?.values.pop().ok_or_else(|| "nREPL did not return a session".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bencode_round_trip() {
        let v = Value::Dict(vec![
            ("op".into(), Value::Str("eval".into())),
            ("n".into(), Value::Int(-3)),
            ("status".into(), Value::List(vec![Value::Str("done".into())])),
            ("code".into(), Value::Str("(str \"é\")".into())),
        ]);
        let mut bytes = Vec::new();
        encode(&v, &mut bytes);
        assert_eq!(decode(&bytes), Some((v.clone(), bytes.len())));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(v.statuses(), ["done"]);
        let real = b"d2:id1:12:ns4:user5:value1:3e";
        let (r, n) = decode(real).unwrap();
        assert_eq!((r.str("value"), r.str("ns"), n), (Some("3"), Some("user"), real.len()));
    }
}
