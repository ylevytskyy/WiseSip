//! The reference runner of the conformance suite: it plays every scenario of
//! `conformance/scenarios/` through the exported C functions only. The format is in
//! `conformance/README.md`.

mod common;

use common::*;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs,
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use wisesip::types::*;
use wisesip::*;
use wisesip_audio::tone::{TONE_ABSENT, TONE_PRESENT, Tone, tone_power};
use wisesip_testproxy::TestProxy;

// ---- A small JSON reader (the Rust test code takes no dependency for it) --------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn blank(&mut self) {
        while self.at < self.text.len() && self.text[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }

    fn fail<T>(&self, what: &str) -> Result<T, String> {
        Err(format!("bad JSON at byte {}: {what}", self.at))
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.text[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            self.fail("unknown word")
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.blank();
        match self.text.get(self.at) {
            None => self.fail("the text ends"),
            Some(b'{') => {
                self.at += 1;
                let mut fields = Vec::new();
                loop {
                    self.blank();
                    match self.text.get(self.at) {
                        Some(b'}') if fields.is_empty() => {
                            self.at += 1;
                            break;
                        }
                        Some(b'"') => {}
                        _ => return self.fail("a key was expected"),
                    }
                    let key = self.string()?;
                    self.blank();
                    if self.text.get(self.at) != Some(&b':') {
                        return self.fail("':' was expected");
                    }
                    self.at += 1;
                    fields.push((key, self.value()?));
                    self.blank();
                    match self.text.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b'}') => {
                            self.at += 1;
                            break;
                        }
                        _ => return self.fail("',' or '}' was expected"),
                    }
                }
                Ok(Json::Obj(fields))
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.blank();
                    if items.is_empty() && self.text.get(self.at) == Some(&b']') {
                        self.at += 1;
                        break;
                    }
                    items.push(self.value()?);
                    self.blank();
                    match self.text.get(self.at) {
                        Some(b',') => self.at += 1,
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        _ => return self.fail("',' or ']' was expected"),
                    }
                }
                Ok(Json::Arr(items))
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(_) => {
                let start = self.at;
                while self.at < self.text.len()
                    && matches!(
                        self.text[self.at],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.at += 1;
                }
                std::str::from_utf8(&self.text[start..self.at])
                    .ok()
                    .and_then(|n| n.parse::<f64>().ok())
                    .map(Json::Num)
                    .map_or_else(|| self.fail("a value was expected"), Ok)
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1; // the opening quote
        let mut out = Vec::new();
        loop {
            let Some(&byte) = self.text.get(self.at) else {
                return self.fail("a string is not closed");
            };
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(&escape) = self.text.get(self.at) else {
                        return self.fail("a string is not closed");
                    };
                    self.at += 1;
                    match escape {
                        b'"' | b'\\' | b'/' => out.push(escape),
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = self.text.get(self.at..self.at + 4);
                            let code = hex
                                .and_then(|h| std::str::from_utf8(h).ok())
                                .and_then(|h| u32::from_str_radix(h, 16).ok())
                                .and_then(char::from_u32);
                            let Some(c) = code else {
                                return self.fail("a \\u escape is not a character");
                            };
                            self.at += 4;
                            out.extend_from_slice(c.to_string().as_bytes());
                        }
                        _ => return self.fail("an unknown escape"),
                    }
                }
                _ => out.push(byte),
            }
        }
        String::from_utf8(out).or_else(|_| self.fail("a string is not UTF-8"))
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    let mut reader = Reader {
        text: text.as_bytes(),
        at: 0,
    };
    let value = reader.value()?;
    reader.blank();
    if reader.at != text.len() {
        return reader.fail("text after the value");
    }
    Ok(value)
}

// ---- The scenario model ----------------------------------------------------------------------

const REGISTRATION_STATES: &[(&str, i32)] = &[
    ("registering", WS_REG_REGISTERING),
    ("registered", WS_REG_REGISTERED),
    ("failed", WS_REG_FAILED),
    ("lost", WS_REG_LOST),
    ("stopped", WS_REG_STOPPED),
];
const CALL_STATES: &[(&str, i32)] = &[
    ("calling", WS_CALL_CALLING),
    ("ringing", WS_CALL_RINGING),
    ("incoming", WS_CALL_INCOMING),
    ("active", WS_CALL_ACTIVE),
    ("ended", WS_CALL_ENDED),
];
const ENDS: &[(&str, i32)] = &[
    ("local_hangup", WS_END_LOCAL_HANGUP),
    ("remote_hangup", WS_END_REMOTE_HANGUP),
    ("declined", WS_END_DECLINED),
    ("busy", WS_END_BUSY),
    ("not_found", WS_END_NOT_FOUND),
    ("rejected", WS_END_REJECTED),
    ("no_answer", WS_END_NO_ANSWER),
    ("cancelled", WS_END_CANCELLED),
    ("missed", WS_END_MISSED),
    ("local_declined", WS_END_LOCAL_DECLINED),
    ("network", WS_END_NETWORK),
    ("media", WS_END_MEDIA),
    ("invalid_target", WS_END_INVALID_TARGET),
    ("media_timeout", WS_END_MEDIA_TIMEOUT),
    ("session_expired", WS_END_SESSION_EXPIRED),
    ("no_ack", WS_END_NO_ACK),
    ("registration_lost", WS_END_REGISTRATION_LOST),
    ("phone_stopped", WS_END_PHONE_STOPPED),
];
const ERRORS: &[(&str, i32)] = &[
    ("invalid_argument", WS_ERR_INVALID_ARGUMENT),
    ("stopped", WS_ERR_STOPPED),
    ("not_registered", WS_ERR_NOT_REGISTERED),
    ("busy", WS_ERR_BUSY),
    ("no_such_call", WS_ERR_NO_SUCH_CALL),
    ("wrong_state", WS_ERR_WRONG_STATE),
    ("unsupported", WS_ERR_UNSUPPORTED),
    ("in_callback", WS_ERR_IN_CALLBACK),
    ("merged", WS_ERR_MERGED),
    ("not_merged", WS_ERR_NOT_MERGED),
];
const LEG_MODES: &[(&str, i32)] = &[
    ("idle", WS_LEG_IDLE),
    ("held", WS_LEG_HELD),
    ("private", WS_LEG_PRIVATE),
    ("merged", WS_LEG_MERGED),
];

/// The tones a scenario may ask for (Hz): below the Nyquist frequency of 8 kHz audio.
const TONE_RANGE: std::ops::RangeInclusive<u64> = 1..=3999;
/// The shortest window a tone is judged over (ms), as the plan of the feature fixes it.
const MIN_WINDOW_MS: u64 = 400;
/// The longest window (ms): the runner keeps 10 s of audio, and a longer window is a mistake.
const MAX_WINDOW_MS: u64 = 5000;
const DEFAULT_WINDOW_MS: u64 = 500;

fn number_of(table: &[(&str, i32)], what: &str, name: &str) -> Result<i32, String> {
    table
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| *v)
        .ok_or_else(|| format!("unknown {what} \"{name}\""))
}

fn name_of(table: &[(&str, i32)], number: i32) -> String {
    table
        .iter()
        .find(|(_, v)| *v == number)
        .map_or_else(|| format!("#{number}"), |(n, _)| n.to_string())
}

/// The fields of one object; whatever is not taken is an unknown field.
struct Fields(Vec<(String, Json)>);

impl Fields {
    fn of(value: &Json) -> Result<Fields, String> {
        match value {
            Json::Obj(fields) => Ok(Fields(fields.clone())),
            _ => Err("not an object".to_string()),
        }
    }

    fn take(&mut self, name: &str) -> Option<Json> {
        let at = self.0.iter().position(|(n, _)| n == name)?;
        Some(self.0.remove(at).1)
    }

    fn string(&mut self, name: &str) -> Result<Option<String>, String> {
        match self.take(name) {
            None => Ok(None),
            Some(Json::Str(s)) => Ok(Some(s)),
            Some(_) => Err(format!("field \"{name}\" is not a string")),
        }
    }

    fn boolean(&mut self, name: &str) -> Result<Option<bool>, String> {
        match self.take(name) {
            None => Ok(None),
            Some(Json::Bool(b)) => Ok(Some(b)),
            Some(_) => Err(format!("field \"{name}\" is not true or false")),
        }
    }

    fn count(&mut self, name: &str) -> Result<Option<u64>, String> {
        match self.take(name) {
            None => Ok(None),
            Some(Json::Num(n)) if n >= 0.0 && n.fract() == 0.0 => Ok(Some(n as u64)),
            Some(_) => Err(format!("field \"{name}\" is not a whole number")),
        }
    }

    /// A tone in Hz, within `TONE_RANGE`.
    fn tone(&mut self, name: &str) -> Result<Option<u32>, String> {
        match self.count(name)? {
            Some(hz) if !TONE_RANGE.contains(&hz) => Err(format!(
                "field \"{name}\" is not between {} and {} Hz",
                TONE_RANGE.start(),
                TONE_RANGE.end()
            )),
            hz => Ok(hz.map(|hz| hz as u32)),
        }
    }

    /// A list of phones, at least one, none twice.
    fn phones(&mut self, name: &str) -> Result<Vec<usize>, String> {
        let Some(Json::Arr(items)) = self.take(name) else {
            return Err(format!("field \"{name}\" is missing or is not a list"));
        };
        let mut phones = Vec::new();
        for item in &items {
            let Json::Str(phone) = item else {
                return Err(format!("a phone of \"{name}\" is not a string"));
            };
            let phone = phone_index(phone)?;
            if phones.contains(&phone) {
                return Err(format!("\"{name}\" names phone {} twice", PHONES[phone]));
            }
            phones.push(phone);
        }
        if phones.is_empty() {
            return Err(format!("\"{name}\" is empty"));
        }
        Ok(phones)
    }

    fn required<T>(&self, name: &str, value: Option<T>) -> Result<T, String> {
        value.ok_or_else(|| format!("field \"{name}\" is missing"))
    }

    fn finish(self) -> Result<(), String> {
        match self.0.first() {
            None => Ok(()),
            Some((name, _)) => Err(format!("unknown field \"{name}\"")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Target {
    Phone(usize),
    Literal(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Start {
        refused: bool,
        tone_hz: u32,
        /// A fresh end-to-end key, no saved state.
        e2e: bool,
    },
    /// Send `text` to phone `to`: plain, or end-to-end encrypted.
    SendText {
        to: usize,
        text: String,
        encrypted: bool,
    },
    /// Start the Bridge of the scenario; the phones named are started on it.
    Bridge {
        phones: Vec<usize>,
        tone_hz: u32,
    },
    Merge {
        phones: Vec<usize>,
    },
    Split,
    Focus,
    BridgeHold,
    Dial {
        target: Target,
        video: bool,
    },
    Answer {
        video: bool,
    },
    Decline,
    HangUp,
    Hold,
    Resume,
    Dtmf(String),
    Mute(bool),
    Camera(bool),
    Stop,
    Wait(u64),
}

/// What an `expect call` accepts as the end: one list for every server, or one per server kind.
#[derive(Debug, Clone, PartialEq)]
enum EndSpec {
    Any(Vec<i32>),
    PerKind(Vec<(String, Vec<i32>)>),
}

impl EndSpec {
    /// The list the server of `kind` takes; `None` when a per-kind object has none for it.
    fn for_kind(&self, kind: &str) -> Option<&[i32]> {
        match self {
            EndSpec::Any(list) => Some(list),
            EndSpec::PerKind(lists) => lists
                .iter()
                .find(|(name, _)| name == kind)
                .map(|(_, list)| list.as_slice()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Expect {
    Registration(i32),
    Call {
        state: i32,
        video: Option<bool>,
        held: Option<bool>,
        remote_held: Option<bool>,
        ends: Option<EndSpec>,
    },
    Media {
        audio_frames_min: u64,
        pictures_min: u64,
    },
    /// The tone at `hz` is (or is not) in the newest `window_ms` of the audio of the phone, or
    /// of the Bridge's speaker.
    Tone {
        bridge: bool,
        hz: u32,
        present: bool,
        window_ms: u64,
    },
    /// The newest mode of the phone's leg.
    Leg {
        mode: i32,
    },
    /// A text from phone `from` arrived, plain or encrypted.
    Text {
        from: usize,
        text: String,
        encrypted: bool,
    },
    /// The far end decrypted the newest encrypted text the phone sent.
    Delivered,
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Do {
        phone: usize,
        action: Action,
        error: Option<i32>,
    },
    Expect {
        phone: usize,
        what: Expect,
        within: Duration,
    },
}

struct Scenario {
    name: String,
    servers: Vec<String>,
    steps: Vec<Step>,
}

/// The names of the phones of a scenario, in the order of the users of `WISESIP_TEST_USERS`.
const PHONES: [&str; 4] = ["a", "b", "c", "d"];

/// The index of the phone `name`.
fn phone_index(name: &str) -> Result<usize, String> {
    PHONES
        .iter()
        .position(|phone| *phone == name)
        .ok_or_else(|| format!("unknown phone \"{name}\""))
}

fn phone_of(fields: &mut Fields) -> Result<usize, String> {
    let name = fields.string("phone")?;
    phone_index(&fields.required("phone", name)?)
}

fn parse_step(value: &Json) -> Result<Step, String> {
    let mut fields = Fields::of(value)?;
    let (action, expect) = (fields.string("do")?, fields.string("expect")?);
    match (action, expect) {
        (Some(action), None) => {
            // A wait cannot be refused, so it has no "error": there the field is an unknown one.
            let error = match action != "wait" {
                true => fields.string("error")?,
                false => None,
            };
            let error = match error {
                Some(name) => Some(number_of(ERRORS, "command error", &name)?),
                None => None,
            };
            let mut phone = 0;
            let parsed = match action.as_str() {
                "bridge" => {
                    let phones = fields.phones("phones")?;
                    phone = phones[0];
                    Action::Bridge {
                        phones,
                        tone_hz: fields.tone("tone_hz")?.unwrap_or(0),
                    }
                }
                "merge" => {
                    let phones = fields.phones("phones")?;
                    phone = phones[0];
                    Action::Merge { phones }
                }
                "split" | "focus" | "bridge_hold" => {
                    phone = phone_of(&mut fields)?;
                    match action.as_str() {
                        "split" => Action::Split,
                        "focus" => Action::Focus,
                        _ => Action::BridgeHold,
                    }
                }
                "start" => {
                    phone = phone_of(&mut fields)?;
                    let refused = match fields.string("account")?.as_deref() {
                        None => false,
                        Some("refused") => true,
                        Some(other) => return Err(format!("unknown account \"{other}\"")),
                    };
                    Action::Start {
                        refused,
                        tone_hz: fields.tone("tone_hz")?.unwrap_or(0),
                        e2e: fields.boolean("e2e")?.unwrap_or(false),
                    }
                }
                "send_text" => {
                    phone = phone_of(&mut fields)?;
                    let to = fields.string("to")?;
                    let text = fields.string("text")?;
                    Action::SendText {
                        to: phone_index(&fields.required("to", to)?)?,
                        text: fields.required("text", text)?,
                        encrypted: fields.boolean("encrypted")?.unwrap_or(false),
                    }
                }
                "dial" => {
                    phone = phone_of(&mut fields)?;
                    let (to, target) = (fields.string("to")?, fields.string("target")?);
                    let target = match (to, target) {
                        (Some(to), None) => Target::Phone(phone_index(&to)?),
                        (None, Some(target)) => Target::Literal(target),
                        _ => return Err("dial takes one of \"to\" and \"target\"".to_string()),
                    };
                    let video = fields.boolean("video")?.unwrap_or(false);
                    Action::Dial { target, video }
                }
                "answer" => {
                    phone = phone_of(&mut fields)?;
                    Action::Answer {
                        video: fields.boolean("video")?.unwrap_or(false),
                    }
                }
                "decline" | "hang_up" | "hold" | "resume" | "stop" => {
                    phone = phone_of(&mut fields)?;
                    match action.as_str() {
                        "decline" => Action::Decline,
                        "hang_up" => Action::HangUp,
                        "hold" => Action::Hold,
                        "resume" => Action::Resume,
                        _ => Action::Stop,
                    }
                }
                "dtmf" => {
                    phone = phone_of(&mut fields)?;
                    let digits = fields.string("digits")?;
                    Action::Dtmf(fields.required("digits", digits)?)
                }
                "mute" | "camera" => {
                    phone = phone_of(&mut fields)?;
                    let on = fields.boolean("on")?;
                    let on = fields.required("on", on)?;
                    if action == "mute" {
                        Action::Mute(on)
                    } else {
                        Action::Camera(on)
                    }
                }
                "wait" => {
                    let ms = fields.count("ms")?;
                    Action::Wait(fields.required("ms", ms)?)
                }
                other => return Err(format!("unknown do \"{other}\"")),
            };
            fields.finish()?;
            Ok(Step::Do {
                phone,
                action: parsed,
                error,
            })
        }
        (None, Some(expect)) => {
            let name = fields.string("phone")?;
            let name = fields.required("phone", name)?;
            // Only a tone may be asked of the Bridge's speaker.
            let from_bridge = expect == "tone" && name == "bridge";
            let phone = if from_bridge { 0 } else { phone_index(&name)? };
            let within = Duration::from_millis(fields.count("within_ms")?.unwrap_or(10_000));
            let what = match expect.as_str() {
                "registration" => {
                    let state = fields.string("state")?;
                    let state = fields.required("state", state)?;
                    Expect::Registration(number_of(
                        REGISTRATION_STATES,
                        "registration state",
                        &state,
                    )?)
                }
                "call" => {
                    let state = fields.string("state")?;
                    let state = fields.required("state", state)?;
                    let state = number_of(CALL_STATES, "call state", &state)?;
                    let ends = match fields.take("end") {
                        None => None,
                        Some(Json::Arr(items)) => Some(EndSpec::Any(end_list(&items)?)),
                        Some(Json::Obj(kinds)) => {
                            let mut lists: Vec<(String, Vec<i32>)> = Vec::new();
                            for (kind, value) in &kinds {
                                if !matches!(kind.as_str(), "testproxy" | "pbx") {
                                    return Err(format!(
                                        "end names \"{kind}\", which is not a server kind"
                                    ));
                                }
                                if lists.iter().any(|(name, _)| name == kind) {
                                    return Err(format!("end names server {kind} twice"));
                                }
                                let Json::Arr(items) = value else {
                                    return Err(format!("end of server {kind} is not a list"));
                                };
                                let list = end_list(items)
                                    .map_err(|why| format!("end of server {kind}: {why}"))?;
                                lists.push((kind.clone(), list));
                            }
                            Some(EndSpec::PerKind(lists))
                        }
                        Some(_) => {
                            return Err(
                                "field \"end\" is not a list of ends or an object".to_string()
                            );
                        }
                    };
                    Expect::Call {
                        state,
                        video: fields.boolean("video")?,
                        held: fields.boolean("held")?,
                        remote_held: fields.boolean("remote_held")?,
                        ends,
                    }
                }
                "media" => Expect::Media {
                    audio_frames_min: fields.count("audio_frames_min")?.unwrap_or(0),
                    pictures_min: fields.count("pictures_min")?.unwrap_or(0),
                },
                "tone" => {
                    let hz = fields.tone("hz")?;
                    let hz = fields.required("hz", hz)?;
                    let present = fields.boolean("present")?;
                    let window_ms = fields.count("window_ms")?.unwrap_or(DEFAULT_WINDOW_MS);
                    if window_ms < MIN_WINDOW_MS {
                        return Err(format!(
                            "field \"window_ms\" is {window_ms}, below {MIN_WINDOW_MS}"
                        ));
                    }
                    if window_ms > MAX_WINDOW_MS {
                        return Err(format!(
                            "field \"window_ms\" is {window_ms}, above {MAX_WINDOW_MS}"
                        ));
                    }
                    Expect::Tone {
                        bridge: from_bridge,
                        hz,
                        present: fields.required("present", present)?,
                        window_ms,
                    }
                }
                "text" => {
                    let from = fields.string("from")?;
                    let text = fields.string("text")?;
                    Expect::Text {
                        from: phone_index(&fields.required("from", from)?)?,
                        text: fields.required("text", text)?,
                        encrypted: fields.boolean("encrypted")?.unwrap_or(false),
                    }
                }
                "delivered" => Expect::Delivered,
                "leg" => {
                    let mode = fields.string("mode")?;
                    let mode = fields.required("mode", mode)?;
                    Expect::Leg {
                        mode: number_of(LEG_MODES, "leg mode", &mode)?,
                    }
                }
                other => return Err(format!("unknown expect \"{other}\"")),
            };
            fields.finish()?;
            Ok(Step::Expect {
                phone,
                what,
                within,
            })
        }
        _ => Err("a step has exactly one of \"do\" and \"expect\"".to_string()),
    }
}

/// A list of ends by their names.
fn end_list(items: &[Json]) -> Result<Vec<i32>, String> {
    items
        .iter()
        .map(|item| match item {
            Json::Str(name) => number_of(ENDS, "end", name),
            _ => Err("an end is not a string".to_string()),
        })
        .collect()
}

/// A scenario, or why it cannot be played: with the number of the step that is wrong.
fn parse_scenario(text: &str) -> Result<Scenario, String> {
    let json = parse_json(text)?;
    let mut fields = Fields::of(&json)?;
    let name = fields.string("name")?;
    let name = fields.required("name", name)?;
    let servers = match fields.take("servers") {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|item| match item {
                Json::Str(s) => Ok(s.clone()),
                _ => Err("a server is not a string".to_string()),
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("field \"servers\" is not a list".to_string()),
    };
    let Some(Json::Arr(steps)) = fields.take("steps") else {
        return Err("field \"steps\" is not a list".to_string());
    };
    fields.finish()?;
    let steps = steps
        .iter()
        .enumerate()
        .map(|(i, step)| parse_step(step).map_err(|e| format!("step {}: {e}", i + 1)))
        .collect::<Result<Vec<_>, _>>()?;
    // One Bridge, started before the phones that use it.
    let mut started = [false; PHONES.len()];
    let mut bridges = 0;
    for (i, step) in steps.iter().enumerate() {
        match step {
            Step::Do {
                phone,
                action: Action::Start { .. },
                ..
            } => started[*phone] = true,
            Step::Do {
                action: Action::Bridge { phones, .. },
                ..
            } => {
                bridges += 1;
                if bridges > 1 {
                    return Err(format!("step {}: a scenario has one bridge", i + 1));
                }
                if let Some(phone) = phones.iter().find(|phone| started[**phone]) {
                    return Err(format!(
                        "step {}: bridge names phone {} after its start",
                        i + 1,
                        PHONES[*phone]
                    ));
                }
            }
            _ => {}
        }
    }
    // An end per server kind holds a list for every kind the scenario plays on.
    for (i, step) in steps.iter().enumerate() {
        if let Step::Expect {
            what:
                Expect::Call {
                    ends: Some(EndSpec::PerKind(lists)),
                    ..
                },
            ..
        } = step
            && let Some(kind) = servers
                .iter()
                .find(|kind| !lists.iter().any(|(name, _)| name == *kind))
        {
            return Err(format!("step {}: end has no list for server {kind}", i + 1));
        }
    }
    Ok(Scenario {
        name,
        servers,
        steps,
    })
}

// ---- Playing ---------------------------------------------------------------------------------

/// The phones a step names.
fn phones_of_step(step: &Step) -> Vec<usize> {
    match step {
        Step::Do {
            action: Action::Bridge { phones, .. } | Action::Merge { phones },
            ..
        } => phones.clone(),
        Step::Do {
            phone,
            action:
                Action::Dial {
                    target: Target::Phone(other),
                    ..
                },
            ..
        } => vec![*phone, *other],
        Step::Do {
            phone,
            action: Action::SendText { to, .. },
            ..
        }
        | Step::Expect {
            phone,
            what: Expect::Text { from: to, .. },
            ..
        } => vec![*phone, *to],
        Step::Do { phone, .. } | Step::Expect { phone, .. } => vec![*phone],
    }
}

/// Why a scenario cannot be played with `users` users: it names a phone that has none.
fn setup_error(scenario: &Scenario, users: usize) -> Option<String> {
    scenario.steps.iter().enumerate().find_map(|(i, step)| {
        phones_of_step(step)
            .into_iter()
            .find(|phone| *phone >= users)
            .map(|phone| {
                format!(
                    "step {}: phone {} has no user (WISESIP_TEST_USERS holds {users})",
                    i + 1,
                    PHONES[phone]
                )
            })
    })
}

/// The newest audio a phone or the Bridge's speaker was given (8 kHz, 10 s at most).
#[derive(Default)]
struct Heard(Mutex<HeardInner>);

#[derive(Default)]
struct HeardInner {
    kept: Vec<i16>,
    /// Every sample ever pushed, the ones dropped from `kept` too.
    total: u64,
}

const KEPT_SAMPLES: usize = 80_000;

impl Heard {
    fn push(&self, samples: &[i16]) {
        let mut inner = self.0.lock().unwrap();
        inner.total += samples.len() as u64;
        inner.kept.extend_from_slice(samples);
        if inner.kept.len() > KEPT_SAMPLES {
            let extra = inner.kept.len() - KEPT_SAMPLES;
            inner.kept.drain(..extra);
        }
    }

    /// How many samples have been pushed so far: the mark a step starts from.
    fn mark(&self) -> u64 {
        self.0.lock().unwrap().total
    }

    /// The newest `ms` of audio, all of it pushed after `mark`; `None` while less than `ms` has
    /// arrived since then.
    fn newest_since(&self, mark: u64, ms: u64) -> Option<Vec<i16>> {
        let inner = self.0.lock().unwrap();
        let wanted = ms as usize * 8;
        ((inner.total - mark) as usize >= wanted && inner.kept.len() >= wanted)
            .then(|| inner.kept[inner.kept.len() - wanted..].to_vec())
    }

    /// The milliseconds of audio pushed after `mark`.
    fn ms_since(&self, mark: u64) -> u64 {
        (self.0.lock().unwrap().total - mark) / 8
    }
}

/// What a phone's callbacks share with the runner: the events and counters of `Seen`, and the
/// audio it received.
struct Hear {
    seen: Arc<Seen>,
    heard: Heard,
    /// The message events, in the order they came (copied: the pointers are valid for the callback).
    messages: Mutex<Vec<Got>>,
}

/// A message event of a phone.
#[derive(Debug, Clone)]
enum Got {
    /// A text from `from` (the sender's address): plain (MESSAGE_RECEIVED) or decrypted (E2E_TEXT).
    Text {
        from: String,
        body: Vec<u8>,
        encrypted: bool,
    },
    /// What became of the text with id `id`: the 2xx the PBX answered, or a failure.
    Outcome {
        id: u64,
        encrypted: bool,
        status: i32,
        failure: Option<String>,
    },
    /// The far end decrypted the text with id `id`.
    Delivered { id: u64 },
}

/// The text of a C string of an event; "" for NULL.
unsafe fn event_text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    }
}

/// The user part of a sender's address ("sip:1001@host", "<sip:1001@host>" or "1001@host").
fn user_of(address: &str) -> &str {
    let address = address.trim_start_matches('<');
    let address = address.strip_prefix("sip:").unwrap_or(address);
    address.split(['@', '>', ';']).next().unwrap_or(address)
}

unsafe extern "C" fn hear_event(context: *mut c_void, event: *const WsEvent) {
    let hear = unsafe { &*(context as *const Hear) };
    let event_ref = unsafe { &*event };
    let got = match event_ref.kind {
        WS_EVENT_MESSAGE_RECEIVED | WS_EVENT_E2E_TEXT => Got::Text {
            from: unsafe { event_text(event_ref.from) },
            body: unsafe { std::slice::from_raw_parts(event_ref.body, event_ref.body_len) }
                .to_vec(),
            encrypted: event_ref.kind == WS_EVENT_E2E_TEXT,
        },
        WS_EVENT_MESSAGE_SENT | WS_EVENT_E2E_SENT => Got::Outcome {
            id: event_ref.message_id,
            encrypted: event_ref.kind == WS_EVENT_E2E_SENT,
            status: event_ref.message_status,
            failure: None,
        },
        WS_EVENT_MESSAGE_FAILED | WS_EVENT_E2E_FAILED => Got::Outcome {
            id: event_ref.message_id,
            encrypted: event_ref.kind == WS_EVENT_E2E_FAILED,
            status: event_ref.message_status,
            failure: Some(unsafe { event_text(event_ref.message_reason) }),
        },
        WS_EVENT_E2E_DELIVERED => Got::Delivered {
            id: event_ref.message_id,
        },
        // The other message kinds (the state to save, identities) are no step's business.
        WS_EVENT_E2E_STATE_CHANGED
        | WS_EVENT_E2E_TRUSTED
        | WS_EVENT_E2E_KEY_CHANGED
        | WS_EVENT_E2E_UNDECRYPTABLE => return,
        _ => {
            unsafe { on_event(Arc::as_ptr(&hear.seen) as *mut c_void, event) };
            return;
        }
    };
    hear.messages.lock().unwrap().push(got);
}

unsafe extern "C" fn hear_audio(
    context: *mut c_void,
    _call: WsCallId,
    samples: *const i16,
    count: usize,
    _sample_rate: u32,
) {
    let hear = unsafe { &*(context as *const Hear) };
    let samples = unsafe { std::slice::from_raw_parts(samples, count) };
    hear.heard.push(samples);
    // The Core plays silence while nothing arrives: only a frame with sound is one received.
    if samples.iter().any(|&sample| sample != 0) {
        hear.seen.audio_frames.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe extern "C" fn hear_video(context: *mut c_void, _call: WsCallId, _frame: *const WsFrame) {
    let hear = unsafe { &*(context as *const Hear) };
    hear.seen.pictures.fetch_add(1, Ordering::SeqCst);
}

/// A fresh key of 32 bytes, from the system's random source.
fn fresh_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("the system's random source gives a key");
    key
}

/// Start a phone (on `bridge`, or NULL for its own audio) whose audio input 1 is `tone_hz`; with
/// an `e2e_key` it sends and receives end-to-end text.
fn start_phone(
    config: &Config,
    password: &str,
    bridge: *mut WsBridge,
    tone_hz: u32,
    e2e_key: Option<&[u8; 32]>,
) -> (Side, Arc<Hear>) {
    let seen: Arc<Seen> = Arc::default();
    let hear = Arc::new(Hear {
        seen: seen.clone(),
        heard: Heard::default(),
        messages: Mutex::default(),
    });
    let (user, password, domain) = (
        CString::new(config.user).unwrap(),
        CString::new(password).unwrap(),
        CString::new(config.domain).unwrap(),
    );
    let phone_config = WsPhoneConfig {
        struct_size: size_of::<WsPhoneConfig>() as u32,
        transport: config.transport,
        user: user.as_ptr(),
        password: password.as_ptr(),
        domain: domain.as_ptr(),
        port: config.port,
        reserved: 0,
        playback_rate: 0,
        outbound_proxy: ptr::null(),
        ca_file: ptr::null(),
        bridge,
        tone_hz,
        message_types: ptr::null(),
        e2e_key: e2e_key.map_or(ptr::null(), |key| key.as_ptr()),
        e2e_state: ptr::null(),
        e2e_state_len: 0,
        media_encryption: 0,
        key_exchange: 0,
        ice: 0,
        ice_reserved: 0,
        ice_servers: ptr::null(),
        ice_server_count: 0,
        network_changes: 0,
        network_reserved: 0,
    };
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: Arc::as_ptr(&hear) as *mut c_void,
        on_event: Some(hear_event),
        on_audio: Some(hear_audio),
        on_video: Some(hear_video),
    };
    let mut phone: *mut WsPhone = ptr::null_mut();
    let status = unsafe { ws_phone_start(&phone_config, &callbacks, &mut phone) };
    assert_eq!(status, WS_OK, "ws_phone_start refused a good config");
    assert!(!phone.is_null());
    seen.phone.store(phone, Ordering::SeqCst);
    (Side { phone, seen }, hear)
}

/// What the Bridge's callbacks share with the runner.
#[derive(Default)]
struct BridgeSeen {
    /// The Bridge's speaker.
    heard: Heard,
    /// (phone, mode) of every `on_mode`.
    modes: Mutex<Vec<(usize, i32)>>,
}

unsafe extern "C" fn bridge_audio(
    context: *mut c_void,
    samples: *const i16,
    count: usize,
    _sample_rate: u32,
) {
    let seen = unsafe { &*(context as *const BridgeSeen) };
    seen.heard
        .push(unsafe { std::slice::from_raw_parts(samples, count) });
}

unsafe extern "C" fn bridge_mode(context: *mut c_void, phone: *mut WsPhone, mode: i32) {
    let seen = unsafe { &*(context as *const BridgeSeen) };
    seen.modes.lock().unwrap().push((phone as usize, mode));
}

/// The Bridge of a scenario and the phones that were named for it.
struct BridgeSlot {
    ptr: *mut WsBridge,
    seen: Arc<BridgeSeen>,
    phones: Vec<usize>,
}

impl BridgeSlot {
    fn stop(&mut self) -> WsStatus {
        let bridge = std::mem::replace(&mut self.ptr, ptr::null_mut());
        if bridge.is_null() {
            WS_OK
        } else {
            unsafe { ws_bridge_stop(bridge) }
        }
    }
}

impl Drop for BridgeSlot {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The server a run plays on.
struct Server {
    host: String,
    port: u16,
    kind: String,
    /// The user and password of the phones `a`, `b`, ... in order: two to four.
    users: Vec<(String, String)>,
}

/// One of the (up to four) phones of a scenario.
struct Slot {
    name: &'static str,
    side: Option<Side>,
    /// What the phone received; kept after `side`, which stops the phone first when it drops.
    hear: Option<Arc<Hear>>,
    /// The id the last dial of this phone returned.
    dialled: u64,
    /// The id of the text this phone sent last, and whether it was encrypted.
    last_text: Option<(u64, bool)>,
}

impl Slot {
    fn side(&self) -> Result<&Side, String> {
        match &self.side {
            Some(side) if !side.phone.is_null() => Ok(side),
            Some(_) => Err(format!("phone {} has been stopped", self.name)),
            None => Err(format!("phone {} has not been started", self.name)),
        }
    }

    fn log(&self) -> Vec<Logged> {
        self.side.as_ref().map_or_else(Vec::new, Side::log)
    }

    /// The id of the phone's newest call; 0 when it has none.
    fn newest_id(&self) -> u64 {
        let created = self
            .log()
            .iter()
            .filter(|e| e.change == WS_CHANGE_CREATED)
            .filter_map(|e| e.call.as_ref().map(|c| c.id))
            .max()
            .unwrap_or(0);
        created.max(self.dialled)
    }

    /// The newest call as the newest event about it says it is.
    fn newest_call(&self) -> Option<Call> {
        let id = self.newest_id();
        self.log()
            .into_iter()
            .rev()
            .filter_map(|e| e.call)
            .find(|c| c.id == id)
    }
}

fn answer_name(status: WsStatus) -> String {
    if status == WS_OK {
        "ok".to_string()
    } else {
        name_of(ERRORS, status)
    }
}

fn describe(call: &Option<Call>) -> String {
    match call {
        None => "no call".to_string(),
        Some(c) => format!(
            "state={} video={} held={} remote_held={} end={} sip_status={}",
            name_of(CALL_STATES, c.state),
            c.video,
            c.held,
            c.remote_held,
            if c.end == 0 {
                "none".to_string()
            } else {
                name_of(ENDS, c.end)
            },
            c.sip_status
        ),
    }
}

/// Does the phone's newest call fit what an `expect call` asks for? `Err` says what does not.
fn call_fits(
    call: &Option<Call>,
    state: i32,
    video: Option<bool>,
    held: Option<bool>,
    remote_held: Option<bool>,
    ends: &Option<Vec<i32>>,
) -> Result<(), String> {
    let Some(c) = call else {
        return Err("no call yet".to_string());
    };
    let flag = |b: bool| i32::from(b);
    if c.state != state {
        return Err(format!("state is {}", name_of(CALL_STATES, c.state)));
    }
    if let Some(v) = video
        && c.video != flag(v)
    {
        return Err(format!("video is {}", c.video));
    }
    if let Some(v) = held
        && c.held != flag(v)
    {
        return Err(format!("held is {}", c.held));
    }
    if let Some(v) = remote_held
        && c.remote_held != flag(v)
    {
        return Err(format!("remote_held is {}", c.remote_held));
    }
    if let Some(ends) = ends
        && !ends.contains(&c.end)
    {
        return Err(format!("end is {}", name_of(ENDS, c.end)));
    }
    Ok(())
}

/// The counters of the phone's newest call, in words.
fn counters(slot: &Slot) -> String {
    let Ok(side) = slot.side() else {
        return "phone not running".to_string();
    };
    let mut stats: WsStats = unsafe { std::mem::zeroed() };
    stats.struct_size = size_of::<WsStats>() as u32;
    let status = unsafe { ws_call_stats(side.phone, slot.newest_id(), &mut stats) };
    format!(
        "{}: video rtp sent {} received {}, frames encoded {} decoded {}, audio rtp sent {} received {}",
        answer_name(status),
        stats.video_rtp_sent,
        stats.video_rtp_received,
        stats.video_frames_encoded,
        stats.video_frames_decoded,
        stats.audio_rtp_sent,
        stats.audio_rtp_received
    )
}

fn run_step(
    number: usize,
    step: &Step,
    slots: &mut [Slot],
    bridge: &mut Option<BridgeSlot>,
    server: &Server,
) -> Result<(), String> {
    let at = |why: String| format!("step {number}: {why}");
    match step {
        Step::Do {
            phone,
            action,
            error,
        } => {
            let want = error.unwrap_or(WS_OK);
            let phone_name = slots[*phone].name;
            let check = |got: WsStatus, what: &str| {
                if got == want {
                    Ok(())
                } else {
                    Err(at(format!(
                        "{what} on phone {}: answered {}, wanted {}",
                        phone_name,
                        answer_name(got),
                        answer_name(want)
                    )))
                }
            };
            match action {
                Action::Start {
                    refused,
                    tone_hz,
                    e2e,
                } => {
                    if slots[*phone].side.is_some() {
                        return Err(at(format!("phone {} is started twice", slots[*phone].name)));
                    }
                    let (user, password) = if *refused {
                        ("9999", "wrong")
                    } else {
                        let (u, p) = &server.users[*phone];
                        (u.as_str(), p.as_str())
                    };
                    let config = Config {
                        user,
                        domain: &server.host,
                        port: server.port,
                        transport: WS_TRANSPORT_UDP,
                        outbound_proxy: None,
                        ca_file: None,
                        media_encryption: WS_MEDIA_ENCRYPTION_OFF,
                        key_exchange: WS_KEY_EXCHANGE_SDES,
                    };
                    // A phone of the Bridge has no inputs of its own: the Bridge's microphone is its.
                    let bridged = bridge
                        .as_ref()
                        .filter(|b| b.phones.contains(phone))
                        .map(|b| b.ptr);
                    let key = e2e.then(fresh_key);
                    let (side, hear) = start_phone(
                        &config,
                        password,
                        bridged.unwrap_or(ptr::null_mut()),
                        *tone_hz,
                        key.as_ref(),
                    );
                    // The tone and the synthetic camera.
                    let status = match bridged {
                        None => unsafe { ws_phone_set_inputs(side.phone, 1, 1) },
                        Some(_) => WS_OK,
                    };
                    slots[*phone].side = Some(side);
                    slots[*phone].hear = Some(hear);
                    check(status, "start")
                }
                Action::Dial { target, video } => {
                    let target = match target {
                        Target::Phone(other) => server.users[*other].0.clone(),
                        Target::Literal(t) => t.clone(),
                    };
                    let (status, id) = slots[*phone].side().map_err(&at)?.dial(&target, *video);
                    if status == WS_OK {
                        slots[*phone].dialled = id;
                    }
                    check(status, "dial")
                }
                Action::SendText {
                    to,
                    text,
                    encrypted,
                } => {
                    let target = server.users[*to].0.clone();
                    let slot = &slots[*phone];
                    let side = slot.side().map_err(&at)?;
                    let (target_c, text_c) = (
                        CString::new(target).map_err(|e| at(e.to_string()))?,
                        CString::new(text.as_str()).map_err(|e| at(e.to_string()))?,
                    );
                    let mut id = 0u64;
                    let status = unsafe {
                        if *encrypted {
                            ws_e2e_send_text(
                                side.phone,
                                target_c.as_ptr(),
                                text_c.as_ptr(),
                                &mut id,
                            )
                        } else {
                            ws_phone_send_message(
                                side.phone,
                                target_c.as_ptr(),
                                c"text/plain; charset=UTF-8".as_ptr(),
                                text.as_ptr(),
                                text.len(),
                                &mut id,
                            )
                        }
                    };
                    check(status, "send_text")?;
                    if status != WS_OK {
                        return Ok(());
                    }
                    // The text is taken when the PBX answers it with a 2xx: wait for that.
                    let hear = slot.hear.as_ref().unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    loop {
                        let outcome =
                            hear.messages
                                .lock()
                                .unwrap()
                                .iter()
                                .find_map(|got| match got {
                                    Got::Outcome {
                                        id: got_id,
                                        encrypted: got_encrypted,
                                        status,
                                        failure,
                                    } if got_id == &id && got_encrypted == encrypted => {
                                        Some((*status, failure.clone()))
                                    }
                                    _ => None,
                                });
                        match outcome {
                            Some((status, None)) if (200..300).contains(&status) => break,
                            Some((status, failure)) => {
                                return Err(at(format!(
                                    "the text of phone {} was not taken: status {status}, {}",
                                    slot.name,
                                    failure.unwrap_or_else(|| "answered outside 2xx".to_string())
                                )));
                            }
                            None if Instant::now() >= deadline => {
                                return Err(at(format!(
                                    "the text of phone {} got no answer within 10000 ms",
                                    slot.name
                                )));
                            }
                            None => thread::sleep(Duration::from_millis(10)),
                        }
                    }
                    slots[*phone].last_text = Some((id, *encrypted));
                    Ok(())
                }
                Action::Stop => {
                    let slot = &mut slots[*phone];
                    slot.side().map_err(&at)?;
                    let status = slot.side.as_mut().unwrap().stop();
                    check(status, "stop")
                }
                Action::Wait(ms) => {
                    thread::sleep(Duration::from_millis(*ms));
                    Ok(())
                }
                Action::Bridge { phones, tone_hz } => {
                    if bridge.is_some() {
                        return Err(at("the bridge is started twice".to_string()));
                    }
                    if let Some(started) = phones.iter().find(|p| slots[**p].side.is_some()) {
                        return Err(at(format!(
                            "bridge names phone {} after its start",
                            slots[*started].name
                        )));
                    }
                    let config = WsBridgeConfig {
                        struct_size: size_of::<WsBridgeConfig>() as u32,
                        playback_rate: 0,
                        tone_hz: *tone_hz,
                    };
                    let seen: Arc<BridgeSeen> = Arc::default();
                    let callbacks = WsBridgeCallbacks {
                        struct_size: size_of::<WsBridgeCallbacks>() as u32,
                        reserved: 0,
                        context: Arc::as_ptr(&seen) as *mut c_void,
                        on_audio: Some(bridge_audio),
                        on_mode: Some(bridge_mode),
                    };
                    let mut ptr = ptr::null_mut();
                    let status = unsafe { ws_bridge_start(&config, &callbacks, &mut ptr) };
                    if status == WS_OK {
                        *bridge = Some(BridgeSlot {
                            ptr,
                            seen,
                            phones: phones.clone(),
                        });
                    }
                    check(status, "bridge")
                }
                Action::Merge { .. } | Action::Split | Action::Focus | Action::BridgeHold => {
                    let bridge = bridge
                        .as_ref()
                        .ok_or_else(|| at("no bridge was started".to_string()))?;
                    let phone_ptr =
                        |phone: usize| slots[phone].side().map(|side| side.phone).map_err(&at);
                    let status = unsafe {
                        match action {
                            Action::Merge { phones } => {
                                let ptrs = phones
                                    .iter()
                                    .map(|p| phone_ptr(*p))
                                    .collect::<Result<Vec<_>, _>>()?;
                                ws_bridge_merge(bridge.ptr, ptrs.as_ptr(), ptrs.len())
                            }
                            Action::Split => ws_bridge_split(bridge.ptr, phone_ptr(*phone)?),
                            Action::Focus => ws_bridge_focus(bridge.ptr, phone_ptr(*phone)?),
                            _ => ws_bridge_hold(bridge.ptr, phone_ptr(*phone)?),
                        }
                    };
                    check(status, &format!("{action:?}"))
                }
                _ => {
                    let slot = &slots[*phone];
                    let side = slot.side().map_err(&at)?;
                    let id = slot.newest_id();
                    let status = unsafe {
                        match action {
                            Action::Answer { video } => ws_call_answer(side.phone, id, *video),
                            Action::Decline => ws_call_decline(side.phone, id),
                            Action::HangUp => ws_call_hang_up(side.phone, id),
                            Action::Hold => ws_call_hold(side.phone, id),
                            Action::Resume => ws_call_resume(side.phone, id),
                            Action::Dtmf(digits) => side.dtmf(id, digits),
                            Action::Mute(on) => ws_phone_set_muted(side.phone, *on),
                            Action::Camera(on) => ws_phone_set_camera_enabled(side.phone, *on),
                            _ => unreachable!(),
                        }
                    };
                    check(status, &format!("{action:?}"))
                }
            }
        }
        Step::Expect {
            phone,
            what,
            within,
        } => {
            let slot = &slots[*phone];
            let deadline = Instant::now() + *within;
            let baseline = slot.side.as_ref().map(|s| {
                (
                    s.seen.audio_frames.load(Ordering::SeqCst),
                    s.seen.pictures.load(Ordering::SeqCst),
                )
            });
            // Where the audio of a tone step starts: only audio received after the step began counts.
            let mut mark: Option<u64> = None;
            loop {
                let outcome = match what {
                    Expect::Registration(state) => {
                        if slot.log().iter().any(|e| e.registration.state == *state) {
                            Ok(())
                        } else {
                            let seen: Vec<String> = slot
                                .log()
                                .iter()
                                .map(|e| name_of(REGISTRATION_STATES, e.registration.state))
                                .collect();
                            Err(format!("registrations so far: {seen:?}"))
                        }
                    }
                    Expect::Call {
                        state,
                        video,
                        held,
                        remote_held,
                        ends,
                    } => {
                        let call = slot.newest_call();
                        let ends = ends.as_ref().map(|e| e.for_kind(&server.kind));
                        let ends = match ends {
                            Some(None) => {
                                return Err(at(format!("no end for server {}", server.kind)));
                            }
                            Some(Some(list)) => Some(list.to_vec()),
                            None => None,
                        };
                        call_fits(&call, *state, *video, *held, *remote_held, &ends)
                            .map_err(|why| format!("{why} ({})", describe(&call)))
                    }
                    Expect::Tone {
                        bridge: from_bridge,
                        hz,
                        present,
                        window_ms,
                    } => {
                        let heard = if *from_bridge {
                            &bridge
                                .as_ref()
                                .ok_or_else(|| at("no bridge was started".to_string()))?
                                .seen
                                .heard
                        } else {
                            &slot
                                .hear
                                .as_ref()
                                .ok_or_else(|| {
                                    at(format!("phone {} has not been started", slot.name))
                                })?
                                .heard
                        };
                        let mark = *mark.get_or_insert_with(|| heard.mark());
                        match heard.newest_since(mark, *window_ms) {
                            None => Err(format!(
                                "only {} ms of audio has arrived since the step began, {window_ms} ms are needed",
                                heard.ms_since(mark)
                            )),
                            Some(samples) => {
                                let power = tone_power(&samples, *hz, 8000);
                                if (*present && power > TONE_PRESENT)
                                    || (!*present && power < TONE_ABSENT)
                                {
                                    Ok(())
                                } else {
                                    Err(format!(
                                        "power at {hz} Hz is {power:.0}, wanted {} {}",
                                        if *present { "above" } else { "below" },
                                        if *present { TONE_PRESENT } else { TONE_ABSENT }
                                    ))
                                }
                            }
                        }
                    }
                    Expect::Text {
                        from,
                        text,
                        encrypted,
                    } => {
                        let hear = slot.hear.as_ref().ok_or_else(|| {
                            at(format!("phone {} has not been started", slot.name))
                        })?;
                        let sender = &server.users[*from].0;
                        let messages = hear.messages.lock().unwrap();
                        let arrived = messages.iter().any(|got| {
                            matches!(got, Got::Text { from, body, encrypted: got_encrypted }
                                if user_of(from) == sender
                                    && body == text.as_bytes()
                                    && got_encrypted == encrypted)
                        });
                        if arrived {
                            Ok(())
                        } else {
                            Err(format!("texts so far: {}", messages.len()))
                        }
                    }
                    Expect::Delivered => {
                        let hear = slot.hear.as_ref().ok_or_else(|| {
                            at(format!("phone {} has not been started", slot.name))
                        })?;
                        let Some((id, true)) = slot.last_text else {
                            return Err(at(format!(
                                "phone {} has sent no encrypted text to be delivered",
                                slot.name
                            )));
                        };
                        let delivered = hear.messages.lock().unwrap().iter().any(
                            |got| matches!(got, Got::Delivered { id: got_id } if *got_id == id),
                        );
                        if delivered {
                            Ok(())
                        } else {
                            Err(format!("text {id} is not delivered yet"))
                        }
                    }
                    Expect::Leg { mode } => {
                        let phone = slot.side().map_err(&at)?.phone as usize;
                        let newest = bridge
                            .as_ref()
                            .ok_or_else(|| at("no bridge was started".to_string()))?
                            .seen
                            .modes
                            .lock()
                            .unwrap()
                            .iter()
                            .rev()
                            .find(|(p, _)| *p == phone)
                            .map(|(_, mode)| *mode);
                        match newest {
                            Some(got) if got == *mode => Ok(()),
                            Some(got) => Err(format!("the leg is {}", name_of(LEG_MODES, got))),
                            None => Err("the leg has had no mode yet".to_string()),
                        }
                    }
                    Expect::Media {
                        audio_frames_min,
                        pictures_min,
                    } => {
                        let side = slot.side.as_ref().ok_or_else(|| {
                            at(format!("phone {} has not been started", slot.name))
                        })?;
                        let (audio0, pictures0) = baseline.unwrap();
                        let audio = side.seen.audio_frames.load(Ordering::SeqCst) - audio0;
                        let pictures = side.seen.pictures.load(Ordering::SeqCst) - pictures0;
                        if audio >= *audio_frames_min && pictures >= *pictures_min {
                            Ok(())
                        } else {
                            Err(format!(
                                "audio frames {audio} of {audio_frames_min}, pictures {pictures} of {pictures_min}; counters of a: {}; of b: {}",
                                counters(&slots[0]),
                                counters(&slots[1])
                            ))
                        }
                    }
                };
                match outcome {
                    Ok(()) => return Ok(()),
                    Err(why) if Instant::now() >= deadline => {
                        return Err(at(format!(
                            "expect {what:?} on {} not met within {} ms: {why}",
                            match what {
                                Expect::Tone { bridge: true, .. } => "the bridge".to_string(),
                                _ => format!("phone {}", slot.name),
                            },
                            within.as_millis()
                        )));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(10)),
                }
            }
        }
    }
}

/// The call invariant over what one phone's callback was given.
fn check_invariant(slot: &Slot) -> Result<(), String> {
    let Some(side) = &slot.side else {
        return Ok(());
    };
    let log = side.log();
    let stopped: Vec<usize> = log
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == WS_EVENT_STOPPED)
        .map(|(i, _)| i)
        .collect();
    if stopped.len() != 1 {
        return Err(format!(
            "phone {}: {} STOPPED events, wanted 1",
            slot.name,
            stopped.len()
        ));
    }
    if stopped[0] + 1 != log.len() {
        return Err(format!(
            "phone {}: {} events after STOPPED",
            slot.name,
            log.len() - stopped[0] - 1
        ));
    }
    let mut ids: Vec<u64> = log
        .iter()
        .filter_map(|e| e.call.as_ref().map(|c| c.id))
        .collect();
    if slot.dialled != 0 {
        ids.push(slot.dialled);
    }
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let events: Vec<&Logged> = log
            .iter()
            .filter(|e| e.call.as_ref().is_some_and(|c| c.id == id))
            .collect();
        let ended = events
            .iter()
            .filter(|e| e.call.as_ref().unwrap().state == WS_CALL_ENDED)
            .count();
        let last_is_ended = events
            .last()
            .is_some_and(|e| e.call.as_ref().unwrap().state == WS_CALL_ENDED);
        if ended != 1 || !last_is_ended {
            return Err(format!(
                "phone {}: call {id} has {ended} ENDED events and {}",
                slot.name,
                if last_is_ended {
                    "ENDED last"
                } else {
                    "ENDED not last"
                }
            ));
        }
    }
    Ok(())
}

/// Print what each phone saw end, so a run on a new server shows which ends it gives.
fn print_observed(scenario: &Scenario, slots: &[Slot]) {
    for slot in slots {
        for e in slot.log() {
            if e.kind == WS_EVENT_REGISTRATION && e.registration.state == WS_REG_FAILED {
                println!(
                    "CONFORMANCE {} OBSERVED phone {} registration failed sip_status={}",
                    scenario.name, slot.name, e.registration.sip_status
                );
            }
            if let Some(c) = e.call
                && c.state == WS_CALL_ENDED
            {
                println!(
                    "CONFORMANCE {} OBSERVED phone {} call {} end={} sip_status={}",
                    scenario.name,
                    slot.name,
                    c.id,
                    name_of(ENDS, c.end),
                    c.sip_status
                );
            }
        }
    }
}

fn play(scenario: &Scenario, server: &Server) -> Result<(), String> {
    if let Some(why) = setup_error(scenario, server.users.len()) {
        return Err(format!("setup: {why}"));
    }
    let mut slots: Vec<Slot> = PHONES
        .iter()
        .map(|name| Slot {
            name,
            side: None,
            hear: None,
            dialled: 0,
            last_text: None,
        })
        .collect();
    let mut bridge: Option<BridgeSlot> = None;
    let mut result = Ok(());
    for (i, step) in scenario.steps.iter().enumerate() {
        result = run_step(i + 1, step, &mut slots, &mut bridge, server);
        if result.is_err() {
            break;
        }
    }
    // The end of every scenario: stop every phone still running, then the call invariant.
    for slot in &mut slots {
        if let Some(side) = &mut slot.side
            && !side.phone.is_null()
        {
            side.stop();
        }
    }
    // The Bridge goes after the phones that name it.
    let bridge_answer = bridge.as_mut().map(BridgeSlot::stop);
    print_observed(scenario, &slots);
    result?;
    if let Some(unstarted) = bridge
        .as_ref()
        .and_then(|b| b.phones.iter().find(|p| slots[**p].side.is_none()))
    {
        return Err(format!(
            "end of scenario: the bridge names phone {}, which was never started",
            slots[*unstarted].name
        ));
    }
    if let Some(answer) = bridge_answer
        && answer != WS_OK
    {
        return Err(format!(
            "end of scenario: ws_bridge_stop answered {}",
            answer_name(answer)
        ));
    }
    for slot in &slots {
        check_invariant(slot).map_err(|why| format!("end of scenario: {why}"))?;
    }
    Ok(())
}

enum Outcome {
    Pass,
    Skip(String),
    Fail(String),
}

/// Every `*.json` of `dir`, in name order, played or skipped.
fn run_dir(dir: &Path, server: &Server) -> Vec<(String, Outcome)> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    let mut results = Vec::new();
    for file in files {
        let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
        let outcome = match fs::read_to_string(&file)
            .map_err(|e| e.to_string())
            .and_then(|text| parse_scenario(&text))
        {
            Err(why) => Outcome::Fail(why),
            Ok(scenario) if !scenario.servers.contains(&server.kind) => Outcome::Skip(format!(
                "servers {:?} lack \"{}\"",
                scenario.servers, server.kind
            )),
            Ok(scenario) => match play(&scenario, server) {
                Ok(()) => Outcome::Pass,
                Err(why) => Outcome::Fail(why),
            },
        };
        results.push((stem, outcome));
    }
    results
}

fn report(results: &[(String, Outcome)]) -> (usize, usize, usize) {
    let (mut pass, mut skip, mut fail) = (0, 0, 0);
    for (name, outcome) in results {
        match outcome {
            Outcome::Pass => {
                pass += 1;
                println!("CONFORMANCE {name} PASS");
            }
            Outcome::Skip(why) => {
                skip += 1;
                println!("CONFORMANCE {name} SKIP {why}");
            }
            Outcome::Fail(why) => {
                fail += 1;
                println!("CONFORMANCE {name} FAIL {why}");
            }
        }
    }
    println!("CONFORMANCE TOTAL pass={pass} skip={skip} fail={fail}");
    (pass, skip, fail)
}

fn scenarios_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/scenarios")
}

fn messages_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/messages")
}

fn bridge_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/bridge")
}

/// The kind of server `WISESIP_TEST_SERVER_KIND` names: the scenarios list the kinds they play
/// on, so a kind they do not know would skip them all.
fn server_kind(given: Option<&str>) -> Result<String, String> {
    match given {
        Some(kind @ ("testproxy" | "pbx")) => Ok(kind.to_string()),
        Some(other) => Err(format!(
            "WISESIP_TEST_SERVER_KIND is \"{other}\", not testproxy or pbx"
        )),
        None => Err("WISESIP_TEST_SERVER_KIND is not set (testproxy or pbx)".to_string()),
    }
}

/// A run is good when no scenario failed and at least one passed: a run that skipped them all
/// proved nothing.
fn run_is_good<'a>(outcomes: impl IntoIterator<Item = &'a Outcome>) -> bool {
    let (mut pass, mut fail) = (0, 0);
    for outcome in outcomes {
        match outcome {
            Outcome::Pass => pass += 1,
            Outcome::Fail(_) => fail += 1,
            Outcome::Skip(_) => {}
        }
    }
    pass > 0 && fail == 0
}

/// The users of `WISESIP_TEST_USERS`: two to four `user:password` pairs. Anything else is a run
/// error, before anything is played.
fn users_of(text: &str) -> Result<Vec<(String, String)>, String> {
    let users = text
        .split(',')
        .map(|pair| {
            pair.split_once(':')
                .map(|(user, password)| (user.to_string(), password.to_string()))
                .ok_or_else(|| format!("WISESIP_TEST_USERS: \"{pair}\" is not user:password"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !(2..=4).contains(&users.len()) {
        return Err(format!(
            "WISESIP_TEST_USERS holds {} users, two to four are needed",
            users.len()
        ));
    }
    Ok(users)
}

/// The server of the environment, or a `TestProxy` of our own (kept alive by the second item).
fn server_of_environment() -> (Server, Option<TestProxy>) {
    match std::env::var("WISESIP_TEST_SERVER") {
        Err(_) => {
            let proxy = TestProxy::start(0).expect("the test proxy starts");
            (proxy_server(&proxy), Some(proxy))
        }
        Ok(address) => {
            let kind = server_kind(std::env::var("WISESIP_TEST_SERVER_KIND").ok().as_deref())
                .unwrap_or_else(|why| panic!("{why}"));
            let users = std::env::var("WISESIP_TEST_USERS")
                .expect("WISESIP_TEST_USERS is not set (user:password,user:password)");
            let (host, port) = address
                .rsplit_once(':')
                .expect("WISESIP_TEST_SERVER is host:port");
            let users = users_of(&users).unwrap_or_else(|why| panic!("{why}"));
            let server = Server {
                host: host.to_string(),
                port: port.parse().expect("the port is a number"),
                kind,
                users,
            };
            (server, None)
        }
    }
}

fn proxy_server(proxy: &TestProxy) -> Server {
    Server {
        host: "127.0.0.1".to_string(),
        port: proxy.addr().port(),
        kind: "testproxy".to_string(),
        users: ["2001", "2002", "2003", "2004"]
            .iter()
            .map(|user| (user.to_string(), "x".to_string()))
            .collect(),
    }
}

#[test]
fn every_scenario_passes_on_the_server_of_the_environment() {
    let (server, _proxy) = server_of_environment();
    // 01 to 13 of `scenarios/`, then 14 and 15 of `bridge/`, then 16 and 17 of `messages/`.
    let mut results = run_dir(&scenarios_dir(), &server);
    results.extend(run_dir(&bridge_dir(), &server));
    results.extend(run_dir(&messages_dir(), &server));
    assert_eq!(
        results.len(),
        17,
        "thirteen scenarios, the two of the Bridge and the two of the messages"
    );
    report(&results);
    assert!(
        run_is_good(results.iter().map(|(_, outcome)| outcome)),
        "a scenario failed, or none passed"
    );
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("wisesip-conformance-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_scenario_whose_last_expectation_cannot_happen_fails_with_its_step_number() {
    let original = fs::read_to_string(scenarios_dir().join("03-video-call-caller-ends.json"))
        .expect("scenario 03 exists");
    // The last expectation is the far end's end: make it one that cannot happen.
    let at = original
        .rfind("\"remote_hangup\"")
        .expect("03 ends with remote_hangup");
    let mutated = format!(
        "{}\"busy\"{}",
        &original[..at],
        &original[at + "\"remote_hangup\"".len()..]
    );
    let steps = parse_scenario(&mutated).unwrap().steps.len();
    let dir = temp_dir("impossible");
    fs::write(dir.join("03-video-call-caller-ends.json"), mutated).unwrap();
    let proxy = TestProxy::start(0).unwrap();
    let results = run_dir(&dir, &proxy_server(&proxy));
    let _ = fs::remove_dir_all(&dir);
    let Outcome::Fail(why) = &results[0].1 else {
        panic!("the scenario was not reported FAIL");
    };
    assert!(
        why.contains(&format!("step {steps}")),
        "no step number: {why}"
    );
}

#[test]
fn a_scenario_with_an_unknown_do_fails_naming_it() {
    let dir = temp_dir("unknown-do");
    fs::write(
        dir.join("99-unknown.json"),
        r#"{"name": "unknown", "servers": ["testproxy"], "steps": [{"do": "frobnicate", "phone": "a"}]}"#,
    )
    .unwrap();
    let proxy = TestProxy::start(0).unwrap();
    let results = run_dir(&dir, &proxy_server(&proxy));
    let _ = fs::remove_dir_all(&dir);
    let Outcome::Fail(why) = &results[0].1 else {
        panic!("the scenario was not reported FAIL");
    };
    assert!(why.contains("frobnicate"), "{why}");
    assert!(why.contains("step 1"), "{why}");
}

/// A scenario of one step, `step` being the JSON of that step.
fn one_step(step: &str) -> String {
    format!(r#"{{"name": "t", "servers": ["testproxy"], "steps": [{step}]}}"#)
}

#[test]
fn a_scenario_the_format_does_not_allow_is_refused_naming_what_is_wrong() {
    let trailing = format!("{} x", one_step(r#"{"do": "wait", "ms": 1}"#));
    // (scenario, text its error holds; "" for a scenario that is good)
    let rows: Vec<(String, &str)> = vec![
        (one_step(r#"{"do": "wait", "ms": 1}"#), ""),
        (
            one_step(r#"{"expect": "call", "phone": "a", "state": "ended", "end": ["busy"]}"#),
            "",
        ),
        (
            one_step(r#"{"expect": "call", "phone": "a", "state": "ended", "end": "busy"}"#),
            "end",
        ),
        (
            one_step(r#"{"do": "wait", "ms": 1, "error": "busy"}"#),
            "unknown field \"error\"",
        ),
        (
            one_step(r#"{"expect": "frobnicate", "phone": "a"}"#),
            "unknown expect \"frobnicate\"",
        ),
        (
            one_step(r#"{"do": "hold", "phone": "a", "colour": "red"}"#),
            "unknown field \"colour\"",
        ),
        (trailing, "text after the value"),
    ];
    for (text, wants) in rows {
        match (parse_scenario(&text), wants) {
            (Ok(_), "") => {}
            (Err(why), wants) if !wants.is_empty() && why.contains(wants) => {}
            (got, wants) => panic!(
                "{text}\nwanted: {}\ngot: {:?}",
                if wants.is_empty() {
                    "a good scenario"
                } else {
                    wants
                },
                got.err()
            ),
        }
    }
}

#[test]
fn a_server_kind_other_than_testproxy_or_pbx_is_an_error_and_a_run_that_passes_nothing_fails() {
    assert_eq!(server_kind(Some("testproxy")), Ok("testproxy".to_string()));
    assert_eq!(server_kind(Some("pbx")), Ok("pbx".to_string()));
    assert!(server_kind(Some("bogus")).unwrap_err().contains("bogus"));
    assert!(server_kind(Some("")).is_err());
    assert!(server_kind(None).is_err());
    assert!(run_is_good(&[Outcome::Pass, Outcome::Skip(String::new())]));
    assert!(!run_is_good(&[Outcome::Skip(String::new())]));
    assert!(!run_is_good(&[Outcome::Pass, Outcome::Fail(String::new())]));
    assert!(!run_is_good(&[]));
}

/// A scenario of the two servers whose caller's end is `end` (JSON), for the tests of `end`.
fn scenario_with_end(servers: &str, end: &str) -> String {
    format!(
        r#"{{"name": "t", "servers": {servers}, "steps": [{{"expect": "call", "phone": "a", "state": "ended", "end": {end}}}]}}"#
    )
}

/// The end spec of the only step of a scenario.
fn end_spec_of(text: &str) -> Result<EndSpec, String> {
    match parse_scenario(text)?.steps.remove(0) {
        Step::Expect {
            what: Expect::Call {
                ends: Some(ends), ..
            },
            ..
        } => Ok(ends),
        other => Err(format!("not an expect call with an end: {other:?}")),
    }
}

#[test]
fn an_end_per_server_kind_gives_each_kind_its_own_list_and_a_plain_list_serves_every_kind() {
    let per_kind = end_spec_of(&scenario_with_end(
        r#"["testproxy", "pbx"]"#,
        r#"{"testproxy": ["declined"], "pbx": ["rejected"]}"#,
    ))
    .unwrap();
    let declined = number_of(ENDS, "end", "declined").unwrap();
    let rejected = number_of(ENDS, "end", "rejected").unwrap();
    assert_eq!(per_kind.for_kind("testproxy"), Some(&[declined][..]));
    assert_eq!(per_kind.for_kind("pbx"), Some(&[rejected][..]));
    assert_eq!(per_kind.for_kind("other"), None);
    let plain = end_spec_of(&scenario_with_end(
        r#"["testproxy", "pbx"]"#,
        r#"["declined", "rejected"]"#,
    ))
    .unwrap();
    for kind in ["testproxy", "pbx"] {
        assert_eq!(plain.for_kind(kind), Some(&[declined, rejected][..]));
    }
}

#[test]
fn an_end_object_that_misses_a_kind_names_an_unknown_one_or_holds_no_list_of_ends_is_refused() {
    let both = r#"["testproxy", "pbx"]"#;
    // (servers, end, text the error holds)
    let rows = [
        (both, r#"{"testproxy": ["declined"]}"#, "pbx"),
        (r#"["pbx"]"#, r#"{"testproxy": ["declined"]}"#, "pbx"),
        (
            both,
            r#"{"testproxy": ["declined"], "pbx": ["rejected"], "asterisk": ["busy"]}"#,
            "asterisk",
        ),
        (
            both,
            r#"{"testproxy": "declined", "pbx": ["rejected"]}"#,
            "testproxy",
        ),
        (
            both,
            r#"{"testproxy": [1], "pbx": ["rejected"]}"#,
            "testproxy",
        ),
        (
            both,
            r#"{"testproxy": ["nonsense"], "pbx": ["rejected"]}"#,
            "nonsense",
        ),
        (
            both,
            r#"{"testproxy": ["declined"], "pbx": ["rejected"], "pbx": ["busy"]}"#,
            "pbx",
        ),
        (both, r#"{}"#, "testproxy"),
    ];
    for (servers, end, wants) in rows {
        let text = scenario_with_end(servers, end);
        match parse_scenario(&text).err() {
            Some(why) if why.contains(wants) => {}
            other => panic!("{text}\nwanted an error with \"{wants}\", got {other:?}"),
        }
    }
}

/// A scenario of `steps` (JSON of several steps), for the tests of the Bridge steps.
fn steps_of(steps: &str) -> String {
    format!(r#"{{"name": "t", "servers": ["testproxy"], "steps": [{steps}]}}"#)
}

#[test]
fn bridge_steps_with_a_bad_shape_are_refused_naming_the_step() {
    let start_a = r#"{"do": "start", "phone": "a"}"#;
    // (steps, users configured, text the refusal holds; "" for a good scenario)
    let rows: Vec<(String, usize, &str)> = vec![
        (
            format!(
                r#"{{"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000}}, {start_a}, {{"do": "start", "phone": "c", "tone_hz": 600}}, {{"do": "merge", "phones": ["a", "b"], "error": "wrong_state"}}, {{"do": "split", "phone": "b", "error": "not_merged"}}, {{"do": "focus", "phone": "a"}}, {{"do": "bridge_hold", "phone": "a", "error": "merged"}}, {{"expect": "tone", "phone": "bridge", "hz": 800, "present": false, "window_ms": 500}}, {{"expect": "tone", "phone": "c", "hz": 800, "present": true}}, {{"expect": "leg", "phone": "a", "mode": "merged"}}"#
            ),
            4,
            "",
        ),
        (
            steps_of(r#"{"do": "merge", "phones": ["a", "b"], "colour": "red"}"#),
            4,
            "step 1: unknown field \"colour\"",
        ),
        (
            steps_of(r#"{"do": "bridge", "phones": ["a"], "tone_hz": 1000, "colour": "red"}"#),
            4,
            "step 1: unknown field \"colour\"",
        ),
        (
            steps_of(r#"{"do": "start", "phone": "e"}"#),
            4,
            "step 1: unknown phone \"e\"",
        ),
        (
            steps_of(r#"{"do": "merge", "phones": ["a", "e"]}"#),
            4,
            "step 1: unknown phone \"e\"",
        ),
        (
            steps_of(r#"{"expect": "tone", "phone": "c", "present": true}"#),
            4,
            "step 1: field \"hz\" is missing",
        ),
        (
            steps_of(r#"{"expect": "tone", "phone": "c", "hz": 600}"#),
            4,
            "step 1: field \"present\" is missing",
        ),
        (
            steps_of(
                r#"{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": 100}"#,
            ),
            4,
            "step 1: field \"window_ms\" is 100",
        ),
        (
            steps_of(r#"{"expect": "leg", "phone": "a", "mode": "frobnicated"}"#),
            4,
            "step 1: unknown leg mode \"frobnicated\"",
        ),
        (
            steps_of(r#"{"do": "split", "phone": "b", "error": "frobnicated"}"#),
            4,
            "step 1: unknown command error \"frobnicated\"",
        ),
        (
            format!(r#"{start_a}, {{"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000}}"#),
            4,
            "step 2: bridge names phone a after its start",
        ),
        (
            steps_of(r#"{"do": "bridge", "phones": ["a"]}, {"do": "bridge", "phones": ["b"]}"#),
            4,
            "step 2: a scenario has one bridge",
        ),
        (
            format!(r#"{start_a}, {{"do": "start", "phone": "c"}}"#),
            2,
            "step 2: phone c has no user",
        ),
        (
            steps_of(r#"{"do": "dial", "phone": "a", "to": "d"}"#),
            3,
            "step 1: phone d has no user",
        ),
    ];
    for (steps, users, wants) in rows {
        let text = if steps.starts_with('{') && !steps.contains("\"servers\"") {
            steps_of(&steps)
        } else {
            steps
        };
        let refusal = match parse_scenario(&text) {
            Err(why) => Some(why),
            Ok(scenario) => setup_error(&scenario, users),
        };
        match (refusal, wants) {
            (None, "") => {}
            (Some(why), wants) if !wants.is_empty() && why.contains(wants) => {}
            (got, wants) => panic!("{text}\nwanted: {wants:?}\ngot: {got:?}"),
        }
    }
}

#[test]
fn a_scenario_with_bridge_steps_plays_on_the_test_proxy() {
    // Scenario 14 of the next slice in small: two far ends call two phones of one Bridge.
    let steps = r#"
        {"do": "bridge", "phones": ["a", "b"], "tone_hz": 1000},
        {"do": "start", "phone": "a"}, {"do": "start", "phone": "b"},
        {"do": "start", "phone": "c", "tone_hz": 600}, {"do": "start", "phone": "d", "tone_hz": 800},
        {"expect": "registration", "phone": "a", "state": "registered"},
        {"expect": "registration", "phone": "b", "state": "registered"},
        {"expect": "registration", "phone": "c", "state": "registered"},
        {"expect": "registration", "phone": "d", "state": "registered"},
        {"do": "dial", "phone": "c", "to": "a"},
        {"expect": "call", "phone": "a", "state": "incoming"},
        {"do": "answer", "phone": "a"},
        {"do": "dial", "phone": "d", "to": "b"},
        {"expect": "call", "phone": "b", "state": "incoming"},
        {"do": "answer", "phone": "b"},
        {"expect": "call", "phone": "a", "state": "active"},
        {"expect": "call", "phone": "b", "state": "active"},
        {"expect": "leg", "phone": "a", "mode": "held"},
        {"expect": "leg", "phone": "b", "mode": "private"},
        {"do": "split", "phone": "b", "error": "not_merged"},
        {"do": "merge", "phones": ["a", "b"]},
        {"expect": "leg", "phone": "a", "mode": "merged"},
        {"expect": "tone", "phone": "c", "hz": 800, "present": true},
        {"expect": "tone", "phone": "c", "hz": 600, "present": false},
        {"expect": "tone", "phone": "bridge", "hz": 600, "present": true},
        {"expect": "tone", "phone": "bridge", "hz": 1000, "present": false},
        {"do": "split", "phone": "b"},
        {"expect": "tone", "phone": "d", "hz": 1000, "present": true},
        {"expect": "tone", "phone": "c", "hz": 800, "present": false},
        {"do": "hang_up", "phone": "c"},
        {"do": "hang_up", "phone": "d"},
        {"expect": "call", "phone": "a", "state": "ended"},
        {"expect": "call", "phone": "b", "state": "ended"}
    "#;
    let scenario = parse_scenario(&steps_of(steps)).unwrap();
    let proxy = TestProxy::start(0).unwrap();
    if let Err(why) = play(&scenario, &proxy_server(&proxy)) {
        panic!("{why}");
    }
}

#[test]
fn a_tone_window_outside_400_to_5000_ms_is_refused_naming_the_field() {
    for (window, wants) in [
        (300, "field \"window_ms\" is 300"),
        (399, "field \"window_ms\" is 399"),
        (400, ""),
        (5000, ""),
        (5001, "field \"window_ms\" is 5001"),
        (6000, "field \"window_ms\" is 6000"),
    ] {
        let text = steps_of(&format!(
            r#"{{"expect": "tone", "phone": "c", "hz": 600, "present": true, "window_ms": {window}}}"#
        ));
        match (parse_scenario(&text), wants) {
            (Ok(_), "") => {}
            (Err(why), wants) if !wants.is_empty() && why.contains(wants) => {}
            (got, wants) => panic!("window {window}: wanted {wants:?}, got {:?}", got.err()),
        }
    }
}

#[test]
fn the_users_of_a_run_are_two_to_four_pairs() {
    assert_eq!(users_of("a:x,b:y").unwrap().len(), 2);
    assert_eq!(users_of("a:x,b:y,c:z,d:w").unwrap().len(), 4);
    assert!(users_of("a:x").unwrap_err().contains("1 users"));
    let five = users_of("a:x,b:y,c:z,d:w,e:v").unwrap_err();
    assert!(
        five.contains("5 users") && five.contains("two to four"),
        "{five}"
    );
    assert!(users_of("a:x,b").unwrap_err().contains("not user:password"));
}

#[test]
fn a_bridge_step_naming_a_phone_never_started_fails_at_run_time() {
    let proxy = TestProxy::start(0).unwrap();
    let server = proxy_server(&proxy);
    let bridge_b_never_started = steps_of(
        r#"{"do": "bridge", "phones": ["a", "b"]}, {"do": "start", "phone": "a"}, {"do": "wait", "ms": 1}"#,
    );
    let why = play(&parse_scenario(&bridge_b_never_started).unwrap(), &server).unwrap_err();
    assert!(
        why.contains("the bridge names phone b, which was never started"),
        "{why}"
    );
    let merge_before_start = steps_of(
        r#"{"do": "bridge", "phones": ["a", "b"]}, {"do": "start", "phone": "a"}, {"do": "merge", "phones": ["a", "b"]}"#,
    );
    let why = play(&parse_scenario(&merge_before_start).unwrap(), &server).unwrap_err();
    assert!(
        why.contains("step 3") && why.contains("phone b has not been started"),
        "{why}"
    );
    // A scenario that needs more phones than the run has users is a failed scenario, not an abort.
    let needs_c = steps_of(r#"{"do": "start", "phone": "c"}"#);
    let few = Server {
        users: server.users[..2].to_vec(),
        host: server.host.clone(),
        kind: server.kind.clone(),
        port: server.port,
    };
    let why = play(&parse_scenario(&needs_c).unwrap(), &few).unwrap_err();
    assert!(
        why.starts_with("setup: step 1: phone c has no user"),
        "{why}"
    );
}

#[test]
fn only_audio_received_after_the_mark_counts_towards_a_window() {
    let heard = Heard::default();
    let mut old = vec![0i16; 8 * 1000];
    Tone::new(1000, 8000, 8000).fill(&mut old);
    heard.push(&old);
    let mark = heard.mark();
    // Before the step: a second of 1000 Hz is there, but none of it is after the mark.
    assert_eq!(heard.newest_since(mark, 400), None);
    // 300 ms of silence after the mark is not enough for 400 ms, and it is not mixed with the old tone.
    heard.push(&[0i16; 8 * 300]);
    assert_eq!(heard.newest_since(mark, 400), None);
    assert_eq!(heard.ms_since(mark), 300);
    heard.push(&[0i16; 8 * 100]);
    let window = heard.newest_since(mark, 400).unwrap();
    assert_eq!(window.len(), 3200);
    assert!(tone_power(&window, 1000, 8000) < TONE_ABSENT);
}

#[test]
fn the_tone_judgement_of_the_readme_gives_its_test_vector() {
    let mut samples = vec![0i16; 8 * 400];
    Tone::new(600, 8000, 8000).fill(&mut samples);
    let at_600 = tone_power(&samples, 600, 8000);
    assert!((at_600 - 1.6e7).abs() < 1.0e6, "{at_600}");
    assert!(tone_power(&samples, 800, 8000) < 1.0e5);
    assert!(at_600 > TONE_PRESENT);
    assert_eq!(TONE_PRESENT, 4.0e6);
    assert_eq!(TONE_ABSENT, 4.0e5);
}

/// Play one scenario text from a directory of its own, on `server`.
fn outcome_of(text: &str, server: &Server) -> Outcome {
    let dir = temp_dir("one-scenario");
    fs::write(dir.join("99-t.json"), text).unwrap();
    let mut results = run_dir(&dir, server);
    let _ = fs::remove_dir_all(&dir);
    results.remove(0).1
}

#[test]
fn a_message_step_the_format_does_not_allow_is_refused_as_a_fail_naming_the_step() {
    let proxy = TestProxy::start(0).unwrap();
    let mut two_users = proxy_server(&proxy);
    two_users.users.truncate(2);
    let start_a = r#"{"do": "start", "phone": "a"}"#;
    // (steps, server, text the FAIL holds)
    let rows: Vec<(String, &Server, &str)> = vec![
        (
            steps_of(&format!(
                r#"{start_a}, {{"do": "send_text", "phone": "a", "to": "c", "text": "hi"}}"#
            )),
            &two_users,
            "step 2: phone c has no user",
        ),
        (
            steps_of(r#"{"expect": "text", "phone": "b", "from": "a", "encrypted": true}"#),
            &two_users,
            "step 1: field \"text\" is missing",
        ),
        (
            steps_of(&format!(
                r#"{start_a}, {{"do": "send_text", "phone": "a", "text": "hi"}}"#
            )),
            &two_users,
            "step 2: field \"to\" is missing",
        ),
        (
            steps_of(r#"{"expect": "text", "phone": "b", "text": "hi"}"#),
            &two_users,
            "step 1: field \"from\" is missing",
        ),
        (
            steps_of(&format!(
                r#"{start_a}, {{"do": "send_text", "phone": "a", "to": "b", "text": "hi", "colour": "red"}}"#
            )),
            &two_users,
            "step 2: unknown field \"colour\"",
        ),
    ];
    for (text, server, wants) in rows {
        match outcome_of(&text, server) {
            Outcome::Fail(why) if why.contains(wants) => {}
            Outcome::Fail(why) => panic!("{text}\nwanted: {wants}\ngot: {why}"),
            _ => panic!("{text}\nwas not refused as a FAIL"),
        }
    }
}

#[test]
fn a_text_to_a_phone_with_no_user_is_refused_before_any_phone_starts() {
    let scenario = parse_scenario(&steps_of(
        r#"{"do": "start", "phone": "a"}, {"do": "send_text", "phone": "a", "to": "d", "text": "hi"}"#,
    ))
    .unwrap();
    let mut server = proxy_server(&TestProxy::start(0).unwrap());
    server.users.truncate(3);
    let why = play(&scenario, &server).unwrap_err();
    // `play` answers before it starts a phone: the proxy above is gone, and a phone that had
    // started would have said so.
    assert!(why.starts_with("setup: step 2"), "{why}");
}
