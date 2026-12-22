//! The client <-> brain wire protocol.
//!
//! Compatibility target: Freefall's documented protocol v1 (MIT). Text frames
//! are JSON envelopes `{type, id, session, ts, data}`; binary frames are media
//! with a 13-byte big-endian header `>BdI` (kind u8, ts f64, seq u32).
//!
//! Only loopback transports are used by Blue Moon itself; the types here are
//! transport-agnostic.

use crate::types::Mode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The build string a brain reports in `session.created`.
pub const BRAIN_NAME: &str = "bluemoon/0.1";

/// Media frame kinds carried in the binary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// Client -> brain: one JPEG screen frame.
    ScreenFrame = 1,
    /// Client -> brain: PCM16 mono audio (24 kHz).
    AudioIn = 2,
    /// Brain -> client: PCM16 mono TTS audio (24 kHz).
    VoiceOut = 3,
}

impl MediaKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::ScreenFrame),
            2 => Some(Self::AudioIn),
            3 => Some(Self::VoiceOut),
            _ => None,
        }
    }
}

/// Length of the binary media header.
pub const MEDIA_HEADER_LEN: usize = 13;

/// Encode the 13-byte media header: kind u8, timestamp f64, seq u32,
/// all big-endian.
pub fn media_header(kind: MediaKind, ts: f64, seq: u32) -> [u8; MEDIA_HEADER_LEN] {
    let mut out = [0u8; MEDIA_HEADER_LEN];
    out[0] = kind as u8;
    out[1..9].copy_from_slice(&ts.to_be_bytes());
    out[9..13].copy_from_slice(&seq.to_be_bytes());
    out
}

/// Decode a media header; `None` if the buffer is too short.
pub fn parse_media_header(buf: &[u8]) -> Option<(MediaKind, f64, u32)> {
    if buf.len() < MEDIA_HEADER_LEN {
        return None;
    }
    let kind = MediaKind::from_u8(buf[0])?;
    let ts = f64::from_be_bytes(buf[1..9].try_into().ok()?);
    let seq = u32::from_be_bytes(buf[9..13].try_into().ok()?);
    Some((kind, ts, seq))
}

/// The JSON envelope every text message travels in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default)]
    pub ts: f64,
    #[serde(default)]
    pub data: Value,
}

impl Envelope {
    pub fn new(kind: impl Into<String>, data: Value) -> Self {
        Self {
            kind: kind.into(),
            id: None,
            session: None,
            ts: 0.0,
            data,
        }
    }

    pub fn from_typed<T: Serialize>(kind: &str, data: &T) -> Result<Self, serde_json::Error> {
        Ok(Self::new(kind, serde_json::to_value(data)?))
    }

    pub fn parse<T: for<'de> Deserialize<'de>>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(self.data.clone())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }
}

// ---------------------------------------------------------------------------
// Client -> brain payloads
// ---------------------------------------------------------------------------

/// `session.create`: binds a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SessionCreate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Every mode the client can run.
    #[serde(default)]
    pub modes: Vec<Mode>,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_backend: Option<String>,
    #[serde(default)]
    pub target_app: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub drive_consent: bool,
    /// `screen` or `app`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<String>,
    #[serde(default)]
    pub confirmations: bool,
    /// `windows`, `macos` or `linux`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub app_notes: bool,
}

/// `media.frame.meta`: metadata for the binary frame that just went out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FrameMeta {
    pub seq: u32,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub display: Option<u32>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub changed_rect: Option<[i32; 4]>,
    /// The desktop region the frame shows: [x, y, w, h].
    #[serde(default)]
    pub region: Option<[f64; 4]>,
}

/// One accessibility element on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AxElement {
    #[serde(default)]
    pub n: u32,
    pub role: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub ancestor: Option<String>,
    #[serde(default)]
    pub dialog: Option<String>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// `ax.elements`: a numbered element table for a frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AxElements {
    pub table: u64,
    pub frame_seq: u32,
    pub frame: [u32; 2],
    #[serde(default)]
    pub elements: Vec<AxElement>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub unchanged: bool,
}

/// `computer.command.results`: the executor's answer to `computer.commands`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub cmd_id: String,
    pub ok: bool,
    #[serde(default)]
    pub at: f64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub observed: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandResults {
    pub results: Vec<CommandResult>,
}

/// Why the executor let go of input early.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputNack {
    /// `user-input`, `escape` or `permission`.
    pub scope: String,
    #[serde(default)]
    pub cmd_ids: Vec<String>,
    #[serde(default)]
    pub released: Vec<String>,
}

/// `confirm.reply`: the user's answer to `confirm.request`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfirmReply {
    pub confirm_id: String,
    pub approved: bool,
}

/// `client.state`: what the client currently holds and sees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ClientState {
    #[serde(default)]
    pub held: Vec<String>,
    #[serde(default)]
    pub frontmost_app: Option<String>,
    #[serde(default)]
    pub pointer: Option<PointerPos>,
    #[serde(default)]
    pub drive_consent: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointerPos {
    pub x: f64,
    pub y: f64,
}

// ---------------------------------------------------------------------------
// Brain -> client payloads
// ---------------------------------------------------------------------------

/// `session.created`: the brain accepted the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionCreated {
    pub session: String,
    #[serde(default)]
    pub brain: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub decider: Option<String>,
    #[serde(default)]
    pub voice_local: Option<bool>,
}

/// Where a command lands, for clients that want it spelled out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub display: Option<u32>,
}

/// `{table, n}`: a reference into the element table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementRef {
    pub table: u64,
    pub n: u32,
}

/// One command line as sent to the executor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireCommand {
    pub cmd_id: String,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_seq: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<ElementRef>,
    /// Act via accessibility only; refuse instead of falling back to pixels.
    #[serde(default)]
    pub ax_only: bool,
}

/// `computer.commands`: one command (Blue Moon sends them one at a time).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Commands {
    pub cmds: Vec<WireCommand>,
    #[serde(default)]
    pub turn: Option<String>,
    #[serde(default)]
    pub frame_seq: Option<u32>,
}

/// `confirm.request`: the brain needs a human yes/no.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfirmRequest {
    pub confirm_id: String,
    #[serde(default)]
    pub cmd_id: Option<String>,
    pub summary: String,
    pub countdown_s: f64,
}

/// `say`: a short reply for the bubble / TTS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Say {
    pub text: String,
}

/// `computer.safety.started|finished`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafetyEvent {
    pub cmd_id: String,
    #[serde(default)]
    pub risk: Option<f64>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `computer.label.updated`: status word for the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelUpdated {
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
}

/// `task.updated`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskUpdated {
    pub task_id: Value,
    pub state: String,
    pub title: String,
    #[serde(default)]
    pub notes: Option<Value>,
    #[serde(default)]
    pub origin: Option<String>,
}

/// `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorEvent {
    pub code: String,
    pub message: String,
}

/// A brain -> client event, decoded from an [`Envelope`].
#[derive(Debug, Clone, PartialEq)]
pub enum BrainEvent {
    SessionCreated(SessionCreated),
    Commands(Commands),
    SafetyStarted(SafetyEvent),
    SafetyFinished(SafetyEvent),
    ConfirmRequest(ConfirmRequest),
    Say(Say),
    TaskUpdated(TaskUpdated),
    LabelUpdated(LabelUpdated),
    Error(ErrorEvent),
    /// A valid event Blue Moon does not need to type yet.
    Other(String, Value),
}

impl BrainEvent {
    /// Decode an envelope. Unknown types are kept as `Other`, malformed
    /// payloads are an error (a known type with the wrong shape is a bug).
    pub fn parse(env: &Envelope) -> Result<Self, serde_json::Error> {
        Ok(match env.kind.as_str() {
            "session.created" => BrainEvent::SessionCreated(env.parse()?),
            "computer.commands" => BrainEvent::Commands(env.parse()?),
            "computer.safety.started" => BrainEvent::SafetyStarted(env.parse()?),
            "computer.safety.finished" => BrainEvent::SafetyFinished(env.parse()?),
            "confirm.request" => BrainEvent::ConfirmRequest(env.parse()?),
            "say" => BrainEvent::Say(env.parse()?),
            "task.updated" => BrainEvent::TaskUpdated(env.parse()?),
            "computer.label.updated" => BrainEvent::LabelUpdated(env.parse()?),
            "error" => BrainEvent::Error(env.parse()?),
            other => BrainEvent::Other(other.to_string(), env.data.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_header_roundtrip() {
        let h = media_header(MediaKind::ScreenFrame, 12.5, 7);
        assert_eq!(h.len(), 13);
        let (kind, ts, seq) = parse_media_header(&h).unwrap();
        assert_eq!(kind, MediaKind::ScreenFrame);
        assert_eq!(ts, 12.5);
        assert_eq!(seq, 7);
        assert!(parse_media_header(&h[..12]).is_none());
    }

    #[test]
    fn media_header_is_big_endian() {
        let h = media_header(MediaKind::AudioIn, 1.0, 1);
        assert_eq!(h[0], 2);
        assert_eq!(&h[9..13], &[0, 0, 0, 1]);
    }

    #[test]
    fn envelope_roundtrips() {
        let env = Envelope::from_typed("say", &Say { text: "hi".into() }).unwrap();
        let json = env.to_json();
        assert!(json.contains("\"type\":\"say\""));
        let back = Envelope::from_json(&json).unwrap();
        assert_eq!(back.kind, "say");
        let say: Say = back.parse().unwrap();
        assert_eq!(say.text, "hi");
    }

    #[test]
    fn session_create_wire_names() {
        let sc = SessionCreate {
            mode: Mode::Background,
            platform: Some("windows".into()),
            target_app: Some("notepad".into()),
            confirmations: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&sc).unwrap();
        assert_eq!(json["mode"], "background");
        assert_eq!(json["platform"], "windows");
        assert_eq!(json["target_app"], "notepad");
        // Optional None fields are omitted, not null.
        assert!(json.get("client").is_none());
    }

    #[test]
    fn wire_command_shape() {
        let c = WireCommand {
            cmd_id: "c_000000000001".into(),
            line: "click 10 20".into(),
            seq: Some(3),
            frame_seq: Some(3),
            mode: Some(Mode::DryRun),
            target: Some(Target {
                x: 10.0,
                y: 20.0,
                display: None,
            }),
            element: None,
            ax_only: false,
        };
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["cmd_id"], "c_000000000001");
        assert_eq!(json["mode"], "dry-run");
        assert_eq!(json["target"]["x"], 10.0);
        assert!(json.get("element").is_none());
    }

    #[test]
    fn brain_event_parse_known_and_other() {
        let env = Envelope::from_typed("say", &Say { text: "ok".into() }).unwrap();
        assert_eq!(
            BrainEvent::parse(&env).unwrap(),
            BrainEvent::Say(Say { text: "ok".into() })
        );

        let env = Envelope::new("live.state", serde_json::json!({"on": true}));
        match BrainEvent::parse(&env).unwrap() {
            BrainEvent::Other(kind, data) => {
                assert_eq!(kind, "live.state");
                assert_eq!(data["on"], true);
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn brain_event_parse_malformed_errors() {
        // `say` is a known type, but its payload is wrong: that must be an error.
        let env = Envelope::new("say", serde_json::json!({"nope": 1}));
        assert!(BrainEvent::parse(&env).is_err());
    }
}
