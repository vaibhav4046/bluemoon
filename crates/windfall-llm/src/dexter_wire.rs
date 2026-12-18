//! Dexter-server wire format (Protocol 106): strict MessagePack maps over WebSocket.
//!
//! Mirrors Freefall's `point/wire.py` with zero external msgpack dependencies:
//! validates `protocol_version == 106`, finite action numbers, `1..=64` rows of
//! width 5, `first_frame_id > read_frame_id`, and strict string map keys.

use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: i64 = 106;
pub const STATE_WIDTH: usize = 5;
pub const ROW_WIDTH: usize = 5;
pub const MAX_ROWS: usize = 64;
pub const STEP_STATUSES: &[&str] = &["none", "complete", "impossible"];

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct WireError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub control_hz: u32,
    pub request_stride: u32,
    pub images_per_request: u32,
    pub image_stride: u32,
    pub image_on_every_capture: bool,
    pub button_threshold: f64,
    pub cursor_deadzone: f64,
    pub scroll_threshold: f64,
    pub scroll_gain: f64,
    pub combine: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Actions {
    pub session_id: String,
    pub rows: Vec<[f64; ROW_WIDTH]>,
    pub first_frame_id: i64,
    pub read_frame_id: i64,
    pub inference_ms: f64,
    pub step_status: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerMsg {
    ServerConfig(ServerConfig),
    ViewSet(Rect),
    ViewRefused(String),
    WarmupDone,
    Keepalive,
    SessionReady(String),
    SessionEnded(String),
    ObsAck { session_id: String, frame_id: i64 },
    Actions(Actions),
}

// ---------------------------------------------------------------------------
// Minimal strict MessagePack codec
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum MsgVal {
    Nil,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    Str(String),
    Bin(Vec<u8>),
    Array(Vec<MsgVal>),
    Map(BTreeMap<String, MsgVal>),
}

impl MsgVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match &self {
            Self::Int(i) => Some(*i),
            Self::Uint(u) => i64::try_from(*u).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) if f.is_finite() => Some(*f),
            Self::Int(i) => Some(*i as f64),
            Self::Uint(u) => Some(*u as f64),
            _ => None,
        }
    }

    fn as_map(&self) -> Option<&BTreeMap<String, MsgVal>> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[MsgVal]> {
        match self {
            Self::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

pub fn encode_val(v: &MsgVal, out: &mut Vec<u8>) {
    match v {
        MsgVal::Nil => out.push(0xc0),
        MsgVal::Bool(false) => out.push(0xc2),
        MsgVal::Bool(true) => out.push(0xc3),
        MsgVal::Int(i) => {
            if *i >= 0 {
                encode_uint(*i as u64, out);
            } else if *i >= -32 {
                out.push(*i as i8 as u8);
            } else if *i >= i64::from(i8::MIN) {
                out.push(0xd0);
                out.push(*i as i8 as u8);
            } else if *i >= i64::from(i16::MIN) {
                out.push(0xd1);
                out.extend_from_slice(&(*i as i16).to_be_bytes());
            } else if *i >= i64::from(i32::MIN) {
                out.push(0xd2);
                out.extend_from_slice(&(*i as i32).to_be_bytes());
            } else {
                out.push(0xd3);
                out.extend_from_slice(&i.to_be_bytes());
            }
        }
        MsgVal::Uint(u) => encode_uint(*u, out),
        MsgVal::Float(f) => {
            out.push(0xcb);
            out.extend_from_slice(&f.to_be_bytes());
        }
        MsgVal::Str(s) => encode_str(s, out),
        MsgVal::Bin(b) => {
            let len = b.len();
            if len <= u8::MAX as usize {
                out.push(0xc4);
                out.push(len as u8);
            } else if len <= u16::MAX as usize {
                out.push(0xc5);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xc6);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            out.extend_from_slice(b);
        }
        MsgVal::Array(arr) => {
            let len = arr.len();
            if len <= 15 {
                out.push(0x90 | (len as u8));
            } else if len <= u16::MAX as usize {
                out.push(0xdc);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xdd);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            for item in arr {
                encode_val(item, out);
            }
        }
        MsgVal::Map(map) => {
            let len = map.len();
            if len <= 15 {
                out.push(0x80 | (len as u8));
            } else if len <= u16::MAX as usize {
                out.push(0xde);
                out.extend_from_slice(&(len as u16).to_be_bytes());
            } else {
                out.push(0xdf);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            for (k, val) in map {
                encode_str(k, out);
                encode_val(val, out);
            }
        }
    }
}

fn encode_uint(u: u64, out: &mut Vec<u8>) {
    if u <= 127 {
        out.push(u as u8);
    } else if u <= u64::from(u8::MAX) {
        out.push(0xcc);
        out.push(u as u8);
    } else if u <= u64::from(u16::MAX) {
        out.push(0xcd);
        out.extend_from_slice(&(u as u16).to_be_bytes());
    } else if u <= u64::from(u32::MAX) {
        out.push(0xce);
        out.extend_from_slice(&(u as u32).to_be_bytes());
    } else {
        out.push(0xcf);
        out.extend_from_slice(&u.to_be_bytes());
    }
}

fn encode_str(s: &str, out: &mut Vec<u8>) {
    let b = s.as_bytes();
    let len = b.len();
    if len <= 31 {
        out.push(0xa0 | (len as u8));
    } else if len <= u8::MAX as usize {
        out.push(0xd9);
        out.push(len as u8);
    } else if len <= u16::MAX as usize {
        out.push(0xda);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0xdb);
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
    out.extend_from_slice(b);
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], WireError> {
        if self.pos + n > self.buf.len() {
            return Err(WireError("truncated msgpack".into()));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, WireError> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn read_val(&mut self, depth: u8) -> Result<MsgVal, WireError> {
        if depth > 16 {
            return Err(WireError("msgpack nesting too deep".into()));
        }
        let b = self.u8()?;
        match b {
            0x00..=0x7f => Ok(MsgVal::Uint(u64::from(b))),
            0xe0..=0xff => Ok(MsgVal::Int(i64::from(b as i8))),
            0xc0 => Ok(MsgVal::Nil),
            0xc2 => Ok(MsgVal::Bool(false)),
            0xc3 => Ok(MsgVal::Bool(true)),
            0xcc => Ok(MsgVal::Uint(u64::from(self.u8()?))),
            0xcd => Ok(MsgVal::Uint(u64::from(self.u16()?))),
            0xce => Ok(MsgVal::Uint(u64::from(self.u32()?))),
            0xcf => Ok(MsgVal::Uint(self.u64()?)),
            0xd0 => Ok(MsgVal::Int(i64::from(self.u8()? as i8))),
            0xd1 => Ok(MsgVal::Int(i64::from(i16::from_be_bytes(
                self.take(2)?.try_into().unwrap(),
            )))),
            0xd2 => Ok(MsgVal::Int(i64::from(i32::from_be_bytes(
                self.take(4)?.try_into().unwrap(),
            )))),
            0xd3 => Ok(MsgVal::Int(i64::from_be_bytes(
                self.take(8)?.try_into().unwrap(),
            ))),
            0xca => Ok(MsgVal::Float(f64::from(f32::from_be_bytes(
                self.take(4)?.try_into().unwrap(),
            )))),
            0xcb => Ok(MsgVal::Float(f64::from_be_bytes(
                self.take(8)?.try_into().unwrap(),
            ))),
            0xc4 => {
                let n = usize::from(self.u8()?);
                Ok(MsgVal::Bin(self.take(n)?.to_vec()))
            }
            0xc5 => {
                let n = usize::from(self.u16()?);
                Ok(MsgVal::Bin(self.take(n)?.to_vec()))
            }
            0xc6 => {
                let n = self.u32()? as usize;
                Ok(MsgVal::Bin(self.take(n)?.to_vec()))
            }
            0xa0..=0xbf => self.read_str(usize::from(b & 0x1f)),
            0xd9 => {
                let n = usize::from(self.u8()?);
                self.read_str(n)
            }
            0xda => {
                let n = usize::from(self.u16()?);
                self.read_str(n)
            }
            0xdb => {
                let n = self.u32()? as usize;
                self.read_str(n)
            }
            0x90..=0x9f => self.read_array(usize::from(b & 0x0f), depth + 1),
            0xdc => {
                let n = usize::from(self.u16()?);
                self.read_array(n, depth + 1)
            }
            0xdd => {
                let n = self.u32()? as usize;
                self.read_array(n, depth + 1)
            }
            0x80..=0x8f => self.read_map(usize::from(b & 0x0f), depth + 1),
            0xde => {
                let n = usize::from(self.u16()?);
                self.read_map(n, depth + 1)
            }
            0xdf => {
                let n = self.u32()? as usize;
                self.read_map(n, depth + 1)
            }
            _ => Err(WireError(format!("unsupported msgpack tag 0x{b:02x}"))),
        }
    }

    fn read_str(&mut self, n: usize) -> Result<MsgVal, WireError> {
        let bytes = self.take(n)?;
        let s = std::str::from_utf8(bytes)
            .map_err(|_| WireError("invalid utf-8 string in msgpack".into()))?;
        Ok(MsgVal::Str(s.to_string()))
    }

    fn read_array(&mut self, n: usize, depth: u8) -> Result<MsgVal, WireError> {
        let mut out = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            out.push(self.read_val(depth)?);
        }
        Ok(MsgVal::Array(out))
    }

    fn read_map(&mut self, n: usize, depth: u8) -> Result<MsgVal, WireError> {
        let mut out = BTreeMap::new();
        for _ in 0..n {
            let k = match self.read_val(depth)? {
                MsgVal::Str(s) => s,
                _ => return Err(WireError("msgpack map keys must be strings".into())),
            };
            let v = self.read_val(depth)?;
            out.insert(k, v);
        }
        Ok(MsgVal::Map(out))
    }
}

pub fn decode_val(data: &[u8]) -> Result<MsgVal, WireError> {
    let mut cur = Cursor { buf: data, pos: 0 };
    let val = cur.read_val(0)?;
    if cur.pos != data.len() {
        return Err(WireError("trailing bytes in msgpack frame".into()));
    }
    Ok(val)
}

fn map_of(pairs: Vec<(&str, MsgVal)>) -> Vec<u8> {
    let mut m = BTreeMap::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    let mut out = Vec::new();
    encode_val(&MsgVal::Map(m), &mut out);
    out
}

fn rect_val(r: Rect) -> MsgVal {
    let mut m = BTreeMap::new();
    m.insert("x".into(), MsgVal::Int(i64::from(r.x)));
    m.insert("y".into(), MsgVal::Int(i64::from(r.y)));
    m.insert("w".into(), MsgVal::Int(i64::from(r.w)));
    m.insert("h".into(), MsgVal::Int(i64::from(r.h)));
    MsgVal::Map(m)
}

// ---------------------------------------------------------------------------
// Protocol 106 encoders
// ---------------------------------------------------------------------------

pub fn encode_config(package_version: &str) -> Vec<u8> {
    map_of(vec![
        ("type", MsgVal::Str("config".into())),
        ("protocol_version", MsgVal::Int(PROTOCOL_VERSION)),
        ("package_version", MsgVal::Str(package_version.into())),
        ("platform", MsgVal::Str("windows".into())),
        ("features", MsgVal::Array(Vec::new())),
    ])
}

pub fn encode_view(display: Rect, wanted: Rect) -> Vec<u8> {
    map_of(vec![
        ("type", MsgVal::Str("view".into())),
        ("display", rect_val(display)),
        ("wanted", rect_val(wanted)),
    ])
}

pub fn encode_warmup(jpeg: &[u8]) -> Vec<u8> {
    map_of(vec![
        ("type", MsgVal::Str("warmup".into())),
        ("frame", MsgVal::Bin(jpeg.to_vec())),
    ])
}

pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn encode_session(kind: &str, session_id: &str) -> Result<Vec<u8>, WireError> {
    if !matches!(kind, "session_begin" | "session_end") || !valid_session_id(session_id) {
        return Err(WireError("bad session message".into()));
    }
    Ok(map_of(vec![
        ("type", MsgVal::Str(kind.into())),
        ("session_id", MsgVal::Str(session_id.into())),
    ]))
}

pub fn encode_instruction(
    session_id: &str,
    text: &str,
    frame_id: i64,
) -> Result<Vec<u8>, WireError> {
    if !valid_session_id(session_id) || text.trim().is_empty() {
        return Err(WireError("blank instruction or bad session id".into()));
    }
    Ok(map_of(vec![
        ("type", MsgVal::Str("instruction".into())),
        ("session_id", MsgVal::Str(session_id.into())),
        ("text", MsgVal::Str(text.into())),
        ("frame_id", MsgVal::Int(frame_id)),
    ]))
}

pub fn encode_obs(
    session_id: &str,
    jpeg: &[u8],
    state: [f64; STATE_WIDTH],
    frame_id: i64,
    t: f64,
    request: bool,
) -> Result<Vec<u8>, WireError> {
    if !valid_session_id(session_id) {
        return Err(WireError("bad session id".into()));
    }
    Ok(map_of(vec![
        ("type", MsgVal::Str("obs".into())),
        ("session_id", MsgVal::Str(session_id.into())),
        ("frame", MsgVal::Bin(jpeg.to_vec())),
        (
            "state",
            MsgVal::Array(state.into_iter().map(MsgVal::Float).collect()),
        ),
        ("frame_id", MsgVal::Int(frame_id)),
        ("t", MsgVal::Float(t)),
        ("request", MsgVal::Bool(request)),
    ]))
}

pub fn encode_keepalive() -> Vec<u8> {
    map_of(vec![("type", MsgVal::Str("keepalive".into()))])
}

// ---------------------------------------------------------------------------
// Protocol 106 decoder
// ---------------------------------------------------------------------------

fn req<'a>(m: &'a BTreeMap<String, MsgVal>, key: &str) -> Result<&'a MsgVal, WireError> {
    m.get(key)
        .ok_or_else(|| WireError(format!("missing field {key:?}")))
}

fn req_i64(m: &BTreeMap<String, MsgVal>, key: &str, lo: i64, hi: i64) -> Result<i64, WireError> {
    let v = req(m, key)?
        .as_i64()
        .ok_or_else(|| WireError(format!("field {key:?} is not an int")))?;
    if v < lo || v > hi {
        return Err(WireError(format!("field {key:?} out of range")));
    }
    Ok(v)
}

fn req_f64(m: &BTreeMap<String, MsgVal>, key: &str) -> Result<f64, WireError> {
    req(m, key)?
        .as_f64()
        .ok_or_else(|| WireError(format!("field {key:?} must be a finite number")))
}

fn req_str(m: &BTreeMap<String, MsgVal>, key: &str) -> Result<String, WireError> {
    req(m, key)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| WireError(format!("field {key:?} is not a string")))
}

fn req_sid(m: &BTreeMap<String, MsgVal>) -> Result<String, WireError> {
    let sid = req_str(m, "session_id")?;
    if !valid_session_id(&sid) {
        return Err(WireError("bad session_id".into()));
    }
    Ok(sid)
}

fn decode_rect(m: &BTreeMap<String, MsgVal>) -> Result<Rect, WireError> {
    let bound = 1 << 20;
    let r = Rect {
        x: req_i64(m, "x", -bound, bound)? as i32,
        y: req_i64(m, "y", -bound, bound)? as i32,
        w: req_i64(m, "w", 1, bound)? as i32,
        h: req_i64(m, "h", 1, bound)? as i32,
    };
    Ok(r)
}

pub fn decode_server_msg(data: &[u8]) -> Result<ServerMsg, WireError> {
    let root = decode_val(data)?;
    let map = root
        .as_map()
        .ok_or_else(|| WireError("expected msgpack map".into()))?;
    let kind = req_str(map, "type")?;
    match kind.as_str() {
        "server_config" => {
            let pv = req_i64(map, "protocol_version", 0, 100_000)?;
            if pv != PROTOCOL_VERSION {
                return Err(WireError(format!(
                    "server speaks protocol {pv}, this client speaks {PROTOCOL_VERSION}"
                )));
            }
            let sched = req(map, "image_schedule")?
                .as_map()
                .ok_or_else(|| WireError("image_schedule not a map".into()))?;
            let play = req(map, "play")?
                .as_map()
                .ok_or_else(|| WireError("play not a map".into()))?;
            let combine = req(map, "combine")?
                .as_map()
                .ok_or_else(|| WireError("combine not a map".into()))?;
            Ok(ServerMsg::ServerConfig(ServerConfig {
                control_hz: req_i64(map, "control_hz", 1, 240)? as u32,
                request_stride: req_i64(sched, "request_stride", 1, 1000)? as u32,
                images_per_request: req_i64(sched, "images_per_request", 1, 1000)? as u32,
                image_stride: req_i64(sched, "image_stride", 1, 1000)? as u32,
                image_on_every_capture: req(sched, "image_on_every_capture")?
                    .as_bool()
                    .ok_or_else(|| WireError("image_on_every_capture not bool".into()))?,
                button_threshold: req_f64(play, "button_threshold")?,
                cursor_deadzone: req_f64(play, "cursor_deadzone")?,
                scroll_threshold: req_f64(play, "scroll_threshold")?,
                scroll_gain: req_f64(play, "scroll_gain")?,
                combine: req_str(combine, "name")?,
                model: map
                    .get("model")
                    .and_then(MsgVal::as_str)
                    .map(str::to_string),
            }))
        }
        "view_set" => {
            let cap = req(map, "capture")?
                .as_map()
                .ok_or_else(|| WireError("capture not map".into()))?;
            Ok(ServerMsg::ViewSet(decode_rect(cap)?))
        }
        "view_refused" => Ok(ServerMsg::ViewRefused(
            req_str(map, "reason")?.chars().take(300).collect(),
        )),
        "warmup_done" => Ok(ServerMsg::WarmupDone),
        "keepalive" => Ok(ServerMsg::Keepalive),
        "session_ready" => Ok(ServerMsg::SessionReady(req_sid(map)?)),
        "session_ended" => Ok(ServerMsg::SessionEnded(req_sid(map)?)),
        "obs_ack" => Ok(ServerMsg::ObsAck {
            session_id: req_sid(map)?,
            frame_id: req_i64(map, "frame_id", -(1 << 50), 1 << 50)?,
        }),
        "actions" => {
            let rows_val = req(map, "rows")?
                .as_array()
                .ok_or_else(|| WireError("rows not array".into()))?;
            if rows_val.is_empty() || rows_val.len() > MAX_ROWS {
                return Err(WireError("actions need 1 to 64 rows".into()));
            }
            let mut parsed = Vec::with_capacity(rows_val.len());
            for row in rows_val {
                let items = row
                    .as_array()
                    .ok_or_else(|| WireError("action row not array".into()))?;
                if items.len() != ROW_WIDTH {
                    return Err(WireError("action row needs 5 values".into()));
                }
                let mut r = [0.0f64; ROW_WIDTH];
                for (i, v) in items.iter().enumerate() {
                    r[i] = v
                        .as_f64()
                        .ok_or_else(|| WireError("non-finite action number".into()))?;
                }
                parsed.push(r);
            }
            let step_status = match map.get("step_status") {
                None | Some(MsgVal::Nil) => None,
                Some(MsgVal::Str(s)) => {
                    if !STEP_STATUSES.contains(&s.as_str()) {
                        return Err(WireError(format!("unknown step_status {s:?}")));
                    }
                    Some(s.clone())
                }
                Some(_) => return Err(WireError("step_status must be string or nil".into())),
            };
            let first_frame_id = req_i64(map, "first_frame_id", 0, 1 << 50)?;
            let read_frame_id = req_i64(map, "read_frame_id", -1, 1 << 50)?;
            if first_frame_id <= read_frame_id {
                return Err(WireError(
                    "first_frame_id must be after read_frame_id".into(),
                ));
            }
            Ok(ServerMsg::Actions(Actions {
                session_id: req_sid(map)?,
                rows: parsed,
                first_frame_id,
                read_frame_id,
                inference_ms: req_f64(map, "inference_ms")?,
                step_status,
            }))
        }
        other => Err(WireError(format!("unexpected dexter message {other:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_strict_protocol_decode() {
        let raw = encode_config("0.1.0");
        let val = decode_val(&raw).unwrap();
        let m = val.as_map().unwrap();
        assert_eq!(m["protocol_version"].as_i64(), Some(106));
        assert_eq!(m["platform"].as_str(), Some("windows"));

        let server_cfg = map_of(vec![
            ("type", MsgVal::Str("server_config".into())),
            ("protocol_version", MsgVal::Int(106)),
            ("control_hz", MsgVal::Int(30)),
            ("model", MsgVal::Str("dexter-v1".into())),
            (
                "image_schedule",
                MsgVal::Map(BTreeMap::from([
                    ("request_stride".into(), MsgVal::Int(3)),
                    ("images_per_request".into(), MsgVal::Int(2)),
                    ("image_stride".into(), MsgVal::Int(1)),
                    ("image_on_every_capture".into(), MsgVal::Bool(true)),
                ])),
            ),
            (
                "play",
                MsgVal::Map(BTreeMap::from([
                    ("button_threshold".into(), MsgVal::Float(0.5)),
                    ("cursor_deadzone".into(), MsgVal::Float(0.01)),
                    ("scroll_threshold".into(), MsgVal::Float(0.5)),
                    ("scroll_gain".into(), MsgVal::Float(1.0)),
                ])),
            ),
            (
                "combine",
                MsgVal::Map(BTreeMap::from([(
                    "name".into(),
                    MsgVal::Str("play_steps".into()),
                )])),
            ),
        ]);
        match decode_server_msg(&server_cfg).unwrap() {
            ServerMsg::ServerConfig(cfg) => {
                assert_eq!(cfg.control_hz, 30);
                assert_eq!(cfg.combine, "play_steps");
                assert_eq!(cfg.model.as_deref(), Some("dexter-v1"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn malformed_actions_rejected() {
        let bad = map_of(vec![
            ("type", MsgVal::Str("actions".into())),
            ("session_id", MsgVal::Str("s1".into())),
            (
                "rows",
                MsgVal::Array(vec![MsgVal::Array(vec![
                    MsgVal::Float(0.5),
                    MsgVal::Float(0.5),
                    MsgVal::Float(0.0),
                    MsgVal::Float(0.0),
                    MsgVal::Float(0.0),
                ])]),
            ),
            ("first_frame_id", MsgVal::Int(2)),
            ("read_frame_id", MsgVal::Int(5)),
            ("inference_ms", MsgVal::Float(12.0)),
        ]);
        assert!(decode_server_msg(&bad).is_err());
    }
}
