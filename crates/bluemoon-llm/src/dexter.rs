//! DexterPointer: fast sub-frame pointer lane backed by a `dexter-server`.
//!
//! Mirrors Freefall's `point/dexter.py` cleanly in native Rust: connects via
//! Protocol 106 WebSocket (`/ws` only, no embedded URL credentials, cleartext
//! refused off loopback unless configured), draws a virtual cursor arrow onto
//! frame crops in Background mode, paces step requests, and translates rows
//! via [`crate::dexter_gestures::Lane`] into Blue Moon DSL command lines.

use crate::dexter_gestures::{classify, Lane};
use crate::dexter_wire::{
    decode_server_msg, encode_config, encode_instruction, encode_obs, encode_session, encode_view,
    encode_warmup, Actions, Rect, ServerMsg, STATE_WIDTH,
};
use bluemoon_core::config::is_loopback_host;
use futures_util::{SinkExt, StreamExt};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{ClientRequestBuilder, Message};

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const CURSOR_POLY: &[(i32, i32)] = &[
    (0, 0),
    (0, 17),
    (4, 13),
    (7, 20),
    (10, 19),
    (7, 12),
    (12, 12),
];

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct PointerError(pub String);

#[derive(Debug, Clone, PartialEq)]
pub struct PointResult {
    pub status: String, // done | pressed | impossible | timeout | stopped | error
    pub detail: String,
    pub steps: usize,
    pub lines: Vec<String>,
    pub setup_ms: f64,
}

/// Validate a dexter-server URL (`/ws` path only, no embedded credentials).
pub fn check_url(url: &str) -> Result<String, PointerError> {
    let trimmed = url.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(PointerError(
            "dexter URL must start with ws:// or wss://".into(),
        ));
    };
    let scheme_lc = scheme.to_ascii_lowercase();
    if !matches!(scheme_lc.as_str(), "ws" | "wss") {
        return Err(PointerError(format!(
            "dexter URL must use ws:// or wss:// (got {scheme:?})"
        )));
    }
    let (authority, path_rest) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.is_empty() {
        return Err(PointerError("dexter URL missing host".into()));
    }
    if authority.contains('@') {
        return Err(PointerError(
            "dexter URL must not carry credentials; set BLUEMOON_DEXTER_KEY instead".into(),
        ));
    }
    let path_with_slash = format!("/{path_rest}");
    if path_with_slash != "/ws" {
        return Err(PointerError(
            "dexter-server speaks on the /ws path only".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// True when `url` is cleartext `ws://` targeting a non-loopback host.
pub fn cleartext_remote(url: &str) -> bool {
    let Some((scheme, rest)) = url.trim().split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("ws") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(after) = authority.strip_prefix('[') {
        after.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    !is_loopback_host(host)
}

/// Resolve configured Dexter URL and security check from config + env.
pub fn configured_url(
    pointer_spec: &str,
    dexter_url: &str,
    allow_cleartext: bool,
) -> Result<Option<String>, PointerError> {
    let env_ptr = std::env::var("BLUEMOON_POINTER")
        .or_else(|_| std::env::var("FREEFALL_POINTER"))
        .unwrap_or_default();
    let ptr = if pointer_spec.trim().is_empty() {
        env_ptr.trim()
    } else {
        pointer_spec.trim()
    };
    if ptr.is_empty() {
        return Ok(None);
    }
    let candidate = if let Some(u) = ptr.strip_prefix("dexter:") {
        u.trim().to_string()
    } else if ptr.eq_ignore_ascii_case("dexter") {
        let env_url = std::env::var("BLUEMOON_DEXTER_URL")
            .or_else(|_| std::env::var("FREEFALL_DEXTER_URL"))
            .unwrap_or_default();
        if !dexter_url.trim().is_empty() {
            dexter_url.trim().to_string()
        } else if !env_url.trim().is_empty() {
            env_url.trim().to_string()
        } else {
            "ws://127.0.0.1:8766/ws".to_string()
        }
    } else {
        return Err(PointerError(format!("unknown pointer lane {ptr:?}")));
    };
    let checked = check_url(&candidate)?;
    if cleartext_remote(&checked) && !allow_cleartext {
        return Err(PointerError(
            "refusing cleartext ws:// dexter-server off loopback (use wss:// or set dexter_allow_cleartext = true)"
                .into(),
        ));
    }
    Ok(Some(checked))
}

async fn open_ws(
    url: &str,
    key: Option<&str>,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    PointerError,
> {
    let uri: tokio_tungstenite::tungstenite::http::Uri = url
        .parse()
        .map_err(|e| PointerError(format!("invalid dexter URL: {e}")))?;
    let mut builder = ClientRequestBuilder::new(uri);
    if let Some(k) = key.filter(|s| !s.trim().is_empty()) {
        builder = builder.with_header("Authorization", format!("Bearer {k}"));
    }
    let (ws, _) = tokio::time::timeout(OPEN_TIMEOUT, tokio_tungstenite::connect_async(builder))
        .await
        .map_err(|_| PointerError("dexter-server handshake timed out".into()))?
        .map_err(|e| PointerError(format!("cannot reach dexter-server: {e}")))?;
    Ok(ws)
}

async fn recv_msg(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    timeout: Duration,
) -> Result<ServerMsg, PointerError> {
    let frame = tokio::time::timeout(timeout, ws.next())
        .await
        .map_err(|_| PointerError("dexter-server timed out waiting for reply".into()))?;
    match frame {
        Some(Ok(Message::Binary(b))) => {
            decode_server_msg(&b).map_err(|e| PointerError(e.to_string()))
        }
        Some(Ok(Message::Close(_))) | None => {
            Err(PointerError("dexter-server closed connection".into()))
        }
        Some(Ok(_)) => Err(PointerError(
            "expected binary msgpack frame from dexter-server".into(),
        )),
        Some(Err(e)) => Err(PointerError(format!("dexter-server read error: {e}"))),
    }
}

/// Probe a running dexter-server with one Protocol 106 handshake.
pub async fn probe(
    url: &str,
    key: Option<&str>,
    timeout: Duration,
) -> Result<String, PointerError> {
    let url = check_url(url)?;
    let t0 = Instant::now();
    let mut ws = open_ws(&url, key).await?;
    ws.send(Message::Binary(
        encode_config(env!("CARGO_PKG_VERSION")).into(),
    ))
    .await
    .map_err(|e| PointerError(e.to_string()))?;
    let msg = recv_msg(&mut ws, timeout).await?;
    let _ = ws.close(None).await;
    match msg {
        ServerMsg::ServerConfig(cfg) => Ok(format!(
            "model {}, {} Hz, handshake {:.0} ms",
            cfg.model.as_deref().unwrap_or("unnamed"),
            cfg.control_hz,
            t0.elapsed().as_secs_f64() * 1000.0
        )),
        other => Err(PointerError(format!("unexpected probe reply {other:?}"))),
    }
}

#[derive(Debug, Clone)]
pub struct DexterFrame {
    pub jpeg: Vec<u8>,
    pub width: i32,
    pub height: i32,
}

/// Overlay a small crisp pointer cursor onto RGB pixels when sending crops in Background mode.
fn draw_virtual_cursor(rgb: &mut [u8], w: u32, h: u32, cx: i32, cy: i32) {
    let (cw, ch) = (w as i32, h as i32);
    for &(dx, dy) in CURSOR_POLY {
        let px = cx + dx;
        let py = cy + dy;
        for oy in -1..=1 {
            for ox in -1..=1 {
                let x = px + ox;
                let y = py + oy;
                if x >= 0 && x < cw && y >= 0 && y < ch {
                    let idx = ((y as usize) * (w as usize) + (x as usize)) * 3;
                    if idx + 2 < rgb.len() {
                        if ox == 0 && oy == 0 {
                            rgb[idx] = 255;
                            rgb[idx + 1] = 255;
                            rgb[idx + 2] = 255;
                        } else {
                            rgb[idx] = 16;
                            rgb[idx + 1] = 16;
                            rgb[idx + 2] = 16;
                        }
                    }
                }
            }
        }
    }
}

fn prepare_jpeg(jpeg: &[u8], w: u32, h: u32, cursor: Option<(i32, i32)>) -> Vec<u8> {
    let Some((cx, cy)) = cursor else {
        return jpeg.to_vec();
    };
    let mut dec = jpeg_decoder::Decoder::new(std::io::Cursor::new(jpeg));
    if let Ok(mut pixels) = dec.decode() {
        if let Some(info) = dec.info() {
            if info.pixel_format == jpeg_decoder::PixelFormat::RGB24 {
                draw_virtual_cursor(
                    &mut pixels,
                    u32::from(info.width),
                    u32::from(info.height),
                    cx,
                    cy,
                );
                let mut out = Vec::new();
                if jpeg_encoder::Encoder::new(&mut out, 55)
                    .encode(
                        &pixels,
                        info.width,
                        info.height,
                        jpeg_encoder::ColorType::Rgb,
                    )
                    .is_ok()
                {
                    return out;
                }
            }
        }
    }
    let _ = (w, h);
    jpeg.to_vec()
}

pub struct DexterPointer {
    pub url: String,
    pub key: Option<String>,
    pub max_seconds: f64,
    pub max_presses: usize,
    pub draw_cursor: bool,
}

impl DexterPointer {
    pub fn new(url: &str, key: Option<String>) -> Result<Self, PointerError> {
        Ok(Self {
            url: check_url(url)?,
            key,
            max_seconds: 20.0,
            max_presses: 2,
            draw_cursor: true,
        })
    }

    /// Execute one pointer instruction against live `get_frame` frames and a DSL `dispatch` callback.
    pub async fn point<F, D, Fut>(
        &self,
        instruction: &str,
        mut get_frame: F,
        mut dispatch: D,
        stop_after_press: bool,
    ) -> PointResult
    where
        F: FnMut() -> Option<DexterFrame>,
        D: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        if instruction.trim().is_empty() {
            return PointResult {
                status: "error".into(),
                detail: "empty instruction".into(),
                steps: 0,
                lines: Vec::new(),
                setup_ms: 0.0,
            };
        }
        let Some(first) = get_frame() else {
            return PointResult {
                status: "error".into(),
                detail: "no frame".into(),
                steps: 0,
                lines: Vec::new(),
                setup_ms: 0.0,
            };
        };
        let t0 = Instant::now();
        let mut ws = match open_ws(&self.url, self.key.as_deref()).await {
            Ok(w) => w,
            Err(e) => {
                return PointResult {
                    status: "error".into(),
                    detail: e.to_string(),
                    steps: 0,
                    lines: Vec::new(),
                    setup_ms: 0.0,
                };
            }
        };

        let run_res = self
            .run_session(
                &mut ws,
                instruction,
                &first,
                &mut get_frame,
                &mut dispatch,
                stop_after_press,
                t0,
            )
            .await;
        let _ = ws.close(None).await;
        match run_res {
            Ok(res) => res,
            Err(e) => PointResult {
                status: "error".into(),
                detail: e.to_string(),
                steps: 0,
                lines: Vec::new(),
                setup_ms: t0.elapsed().as_secs_f64() * 1000.0,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_session<F, D, Fut>(
        &self,
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        instruction: &str,
        first: &DexterFrame,
        get_frame: &mut F,
        dispatch: &mut D,
        stop_after_press: bool,
        t0: Instant,
    ) -> Result<PointResult, PointerError>
    where
        F: FnMut() -> Option<DexterFrame>,
        D: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        ws.send(Message::Binary(
            encode_config(env!("CARGO_PKG_VERSION")).into(),
        ))
        .await
        .map_err(|e| PointerError(e.to_string()))?;
        let ServerMsg::ServerConfig(cfg) = recv_msg(ws, OPEN_TIMEOUT).await? else {
            return Err(PointerError("expected server_config".into()));
        };
        let display = Rect {
            x: 0,
            y: 0,
            w: first.width.max(1),
            h: first.height.max(1),
        };
        ws.send(Message::Binary(encode_view(display, display).into()))
            .await
            .map_err(|e| PointerError(e.to_string()))?;
        let capture = match recv_msg(ws, OPEN_TIMEOUT).await? {
            ServerMsg::ViewSet(r) => r,
            ServerMsg::ViewRefused(reason) => return Err(PointerError(reason)),
            other => return Err(PointerError(format!("unexpected view reply {other:?}"))),
        };
        ws.send(Message::Binary(encode_warmup(&first.jpeg).into()))
            .await
            .map_err(|e| PointerError(e.to_string()))?;
        if !matches!(
            recv_msg(ws, Duration::from_secs(60)).await?,
            ServerMsg::WarmupDone
        ) {
            return Err(PointerError("expected warmup_done".into()));
        }

        let sid = format!("wf_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        ws.send(Message::Binary(
            encode_session("session_begin", &sid)
                .map_err(|e| PointerError(e.to_string()))?
                .into(),
        ))
        .await
        .map_err(|e| PointerError(e.to_string()))?;
        if !matches!(
            recv_msg(ws, OPEN_TIMEOUT).await?,
            ServerMsg::SessionReady(_)
        ) {
            return Err(PointerError("expected session_ready".into()));
        }

        let mut lane = Lane::new(capture);
        let setup_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let deadline = Instant::now() + Duration::from_secs_f64(self.max_seconds.max(1.0));
        ws.send(Message::Binary(
            encode_instruction(&sid, instruction, 0)
                .map_err(|e| PointerError(e.to_string()))?
                .into(),
        ))
        .await
        .map_err(|e| PointerError(e.to_string()))?;

        let mut frame_id = 0i64;
        let mut steps = 0usize;
        let mut presses = 0usize;
        let mut rows_q: VecDeque<[f64; STATE_WIDTH]> = VecDeque::new();
        let interval = Duration::from_secs_f64(1.0 / f64::from(cfg.control_hz.max(1)));

        let mut status = "timeout".to_string();
        let mut detail = String::new();
        while Instant::now() < deadline {
            let cur = get_frame().unwrap_or_else(|| first.clone());
            let jpeg = prepare_jpeg(
                &cur.jpeg,
                cur.width as u32,
                cur.height as u32,
                self.draw_cursor.then_some(lane.cursor).flatten(),
            );
            let st = rows_q.pop_front().unwrap_or([0.5, 0.5, 0.0, 0.0, 0.0]);
            let want_actions = rows_q.is_empty();
            ws.send(Message::Binary(
                encode_obs(
                    &sid,
                    &jpeg,
                    st,
                    frame_id,
                    t0.elapsed().as_secs_f64(),
                    want_actions,
                )
                .map_err(|e| PointerError(e.to_string()))?
                .into(),
            ))
            .await
            .map_err(|e| PointerError(e.to_string()))?;
            frame_id += 1;

            if want_actions {
                loop {
                    match recv_msg(ws, Duration::from_secs(10)).await? {
                        ServerMsg::Actions(Actions {
                            rows, step_status, ..
                        }) => {
                            steps += 1;
                            let gesture = classify(
                                &rows,
                                lane.held(),
                                cfg.button_threshold,
                                cfg.scroll_threshold,
                                cfg.scroll_gain,
                            );
                            for r in rows {
                                rows_q.push_back(r);
                            }
                            let lines = lane.lines(gesture);
                            let mut pressed_now = false;
                            for line in lines {
                                if line.starts_with("click")
                                    || line.starts_with("double")
                                    || line.starts_with("drag")
                                {
                                    presses += 1;
                                    pressed_now = true;
                                }
                                let dispatched_ok = dispatch(line).await;
                                if !dispatched_ok {
                                    status = "stopped".into();
                                    detail = "line rejected or denied".into();
                                    let _ = ws
                                        .send(Message::Binary(
                                            encode_session("session_end", &sid)
                                                .map_err(|e| PointerError(e.to_string()))?
                                                .into(),
                                        ))
                                        .await;
                                    return Ok(PointResult {
                                        status,
                                        detail,
                                        steps,
                                        lines: lane.sent,
                                        setup_ms,
                                    });
                                }
                            }
                            if stop_after_press && pressed_now {
                                status = "pressed".into();
                                break;
                            }
                            if presses >= self.max_presses {
                                status = "done".into();
                                detail = "max presses reached".into();
                                break;
                            }
                            if matches!(step_status.as_deref(), Some("complete")) {
                                status = "done".into();
                                break;
                            }
                            if matches!(step_status.as_deref(), Some("impossible")) {
                                status = "impossible".into();
                                break;
                            }
                            break;
                        }
                        ServerMsg::ObsAck { .. } | ServerMsg::Keepalive => continue,
                        other => {
                            return Err(PointerError(format!("unexpected server msg {other:?}")))
                        }
                    }
                }
                if status != "timeout" {
                    break;
                }
            }
            tokio::time::sleep(interval).await;
        }

        let _ = ws
            .send(Message::Binary(
                encode_session("session_end", &sid)
                    .map_err(|e| PointerError(e.to_string()))?
                    .into(),
            ))
            .await;
        Ok(PointResult {
            status,
            detail,
            steps,
            lines: lane.sent,
            setup_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dexter_wire::{decode_val, encode_val, MsgVal};
    use std::collections::BTreeMap;

    #[test]
    fn url_validation_matches_freefall_rules() {
        assert!(check_url("ws://127.0.0.1:8766/ws").is_ok());
        assert!(check_url("wss://dexter.example.com/ws").is_ok());
        assert!(check_url("ws://user:pass@127.0.0.1:8766/ws").is_err());
        assert!(check_url("ws://127.0.0.1:8766/other").is_err());
        assert!(cleartext_remote("ws://192.168.1.50:8766/ws"));
        assert!(!cleartext_remote("ws://127.0.0.1:8766/ws"));
    }

    #[tokio::test]
    async fn dexter_pointer_runs_protocol_106_session_on_loopback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _cfg_msg = decode_val(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            let mut out = Vec::new();
            encode_val(
                &MsgVal::Map(BTreeMap::from([
                    ("type".into(), MsgVal::Str("server_config".into())),
                    ("protocol_version".into(), MsgVal::Int(106)),
                    ("control_hz".into(), MsgVal::Int(60)),
                    ("model".into(), MsgVal::Str("dexter-test".into())),
                    (
                        "image_schedule".into(),
                        MsgVal::Map(BTreeMap::from([
                            ("request_stride".into(), MsgVal::Int(1)),
                            ("images_per_request".into(), MsgVal::Int(1)),
                            ("image_stride".into(), MsgVal::Int(1)),
                            ("image_on_every_capture".into(), MsgVal::Bool(true)),
                        ])),
                    ),
                    (
                        "play".into(),
                        MsgVal::Map(BTreeMap::from([
                            ("button_threshold".into(), MsgVal::Float(0.5)),
                            ("cursor_deadzone".into(), MsgVal::Float(0.01)),
                            ("scroll_threshold".into(), MsgVal::Float(0.5)),
                            ("scroll_gain".into(), MsgVal::Float(1.0)),
                        ])),
                    ),
                    (
                        "combine".into(),
                        MsgVal::Map(BTreeMap::from([(
                            "name".into(),
                            MsgVal::Str("play_steps".into()),
                        )])),
                    ),
                ])),
                &mut out,
            );
            ws.send(Message::Binary(out.into())).await.unwrap();
            let _view = ws.next().await.unwrap().unwrap();
            let mut vs = Vec::new();
            encode_val(
                &MsgVal::Map(BTreeMap::from([
                    ("type".into(), MsgVal::Str("view_set".into())),
                    (
                        "capture".into(),
                        MsgVal::Map(BTreeMap::from([
                            ("x".into(), MsgVal::Int(0)),
                            ("y".into(), MsgVal::Int(0)),
                            ("w".into(), MsgVal::Int(1000)),
                            ("h".into(), MsgVal::Int(800)),
                        ])),
                    ),
                ])),
                &mut vs,
            );
            ws.send(Message::Binary(vs.into())).await.unwrap();

            let _warmup = ws.next().await.unwrap().unwrap();
            let mut wd = Vec::new();
            encode_val(
                &MsgVal::Map(BTreeMap::from([(
                    "type".into(),
                    MsgVal::Str("warmup_done".into()),
                )])),
                &mut wd,
            );
            ws.send(Message::Binary(wd.into())).await.unwrap();

            let sb = decode_val(&ws.next().await.unwrap().unwrap().into_data()).unwrap();
            let sid = match sb {
                MsgVal::Map(m) => match &m["session_id"] {
                    MsgVal::Str(s) => s.clone(),
                    _ => unreachable!(),
                },
                _ => unreachable!(),
            };
            let mut sr = Vec::new();
            encode_val(
                &MsgVal::Map(BTreeMap::from([
                    ("type".into(), MsgVal::Str("session_ready".into())),
                    ("session_id".into(), MsgVal::Str(sid.clone())),
                ])),
                &mut sr,
            );
            ws.send(Message::Binary(sr.into())).await.unwrap();

            let _inst = ws.next().await.unwrap().unwrap();
            let _obs = ws.next().await.unwrap().unwrap();
            let mut act = Vec::new();
            encode_val(
                &MsgVal::Map(BTreeMap::from([
                    ("type".into(), MsgVal::Str("actions".into())),
                    ("session_id".into(), MsgVal::Str(sid)),
                    (
                        "rows".into(),
                        MsgVal::Array(vec![
                            MsgVal::Array(vec![
                                MsgVal::Float(0.25),
                                MsgVal::Float(0.5),
                                MsgVal::Float(0.9),
                                MsgVal::Float(0.0),
                                MsgVal::Float(0.0),
                            ]),
                            MsgVal::Array(vec![
                                MsgVal::Float(0.25),
                                MsgVal::Float(0.5),
                                MsgVal::Float(0.0),
                                MsgVal::Float(0.0),
                                MsgVal::Float(0.0),
                            ]),
                        ]),
                    ),
                    ("first_frame_id".into(), MsgVal::Int(1)),
                    ("read_frame_id".into(), MsgVal::Int(0)),
                    ("inference_ms".into(), MsgVal::Float(5.0)),
                    ("step_status".into(), MsgVal::Str("complete".into())),
                ])),
                &mut act,
            );
            ws.send(Message::Binary(act.into())).await.unwrap();
            let _end = ws.next().await.unwrap().unwrap();
            let _ = ws.close(None).await;
        });

        let ptr = DexterPointer::new(&format!("ws://{addr}/ws"), None).unwrap();
        let mut dispatched = Vec::new();
        let res = ptr
            .point(
                "click the button",
                || {
                    Some(DexterFrame {
                        jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
                        width: 1000,
                        height: 800,
                    })
                },
                |line| {
                    dispatched.push(line);
                    async { true }
                },
                false,
            )
            .await;
        assert!(res.status == "done", "point err detail: {}", res.detail);
        assert_eq!(res.lines, vec!["click 250 400"]);
        assert_eq!(dispatched, vec!["click 250 400"]);
    }
}
