//! The model contract of AD14 (#56, docs/AD14-Model.md, decision I79): a provider-neutral
//! request, the streamed events of its response, cancellation and errors, the credential that
//! authenticates it, and the Anthropic Messages and OpenAI Responses adapters.
//!
//! The module does no input or output: a caller sends `anthropic::request`'s bytes over its
//! own connection (TLS in the guest, `tls` crate), hands every received byte to
//! `Response::feed`, takes the events with `Response::next`, and calls `Response::finish` when
//! the connection ended cleanly. Cancelling is the caller's: it stops reading, closes the
//! connection and reports `Error::Cancelled`. It holds no `crate::` path, so guest applications
//! include it with `#[path]` as they include `shell`.
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// Who wrote a message of the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// One message of the conversation: its text only.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    pub role: Role,
    pub text: &'a str,
}

/// A request: the model, an optional system prompt, the conversation and the most tokens the
/// model may produce. The response always streams.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub model: &'a str,
    pub system: Option<&'a str>,
    pub messages: &'a [Message<'a>],
    pub max_tokens: u32,
}

/// What a response delivers, in order: text as it is produced, then once `End` with the
/// provider's reason for stopping (`end_turn`, `max_tokens`, `refusal` and others, passed on
/// unchanged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Text(String),
    End(String),
}

/// Why a request produced no complete response. Text delivered before an error is part of an
/// incomplete response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    RateLimited {
        retry_after_seconds: Option<u32>,
    },
    /// The service refused the request: its HTTP status, error type and message.
    Refused {
        status: u16,
        kind: String,
        message: String,
    },
    /// The service reported an error inside the stream: its error type and message.
    Failed {
        kind: String,
        message: String,
    },
    /// The connection ended before the response did.
    Disconnected,
    /// The caller cancelled the request.
    Cancelled,
    /// The connection failed below HTTP (TLS, certificate, transport): the caller's text.
    Transport(String),
    /// The bytes break the protocol: which rule.
    Protocol(&'static str),
    /// A part of the response exceeds its bound.
    TooLarge,
    /// The request cannot be sent: a credential, host or bound it refuses.
    Invalid(&'static str),
    /// The response ended for a reason other than a finished turn (`max_tokens`, `refusal`
    /// and others): its text is incomplete and must not be acted on.
    Stopped(String),
}

/// `Ok` when a response that ended with stop reason `reason` holds a finished turn
/// (`end_turn`, or `stop_sequence` for a stop sequence the caller asked for); otherwise
/// `Stopped` with the reason, so a cut or refused reply is never read as complete (#622).
pub fn finished(reason: &str) -> Result<(), Error> {
    match reason {
        "end_turn" | "stop_sequence" => Ok(()),
        r => Err(Error::Stopped(r.into())),
    }
}

/// Bytes of a credential at most.
pub const KEY_MAX: usize = 512;
/// Bytes of the response's status line and headers at most.
pub const HEAD_MAX: usize = 16 << 10;
/// Bytes of one line of the event stream at most, and of one event's data.
pub const LINE_MAX: usize = 1 << 20;
/// Bytes of an error response's body at most.
pub const ERROR_MAX: usize = 64 << 10;
/// Nesting of JSON values at most.
const DEPTH_MAX: usize = 32;
/// Values in one JSON text at most, so a hostile event cannot inflate a 1 MiB line into many
/// times its size in parsed values.
const VALUES_MAX: usize = 4096;
/// What `Credential::redact` writes in place of the secret.
pub const REDACTED: &str = "[redacted]";

/// A secret that authenticates requests: printable ASCII without spaces, quotes or
/// backslashes, so it cannot end a header line or add one, and `Debug` and JSON escaping leave
/// it unchanged, where `redact` finds it. It never prints (`Debug` shows `[redacted]`), and its
/// bytes are overwritten when it is dropped.
pub struct Credential(Vec<u8>);

impl Credential {
    /// The secret in `bytes`, as a credential file holds it: trailing whitespace (a final line
    /// end) is dropped. `Invalid` for an empty secret, one over `KEY_MAX` bytes, or one with a
    /// byte that is not printable ASCII or is `"`, `'` or `\`.
    pub fn new(bytes: &[u8]) -> Result<Self, Error> {
        let end = bytes
            .iter()
            .rposition(|c| !c.is_ascii_whitespace())
            .map_or(0, |i| i + 1);
        let key = &bytes[..end];
        let plain = |c: &u8| c.is_ascii_graphic() && !matches!(c, b'"' | b'\'' | b'\\');
        if key.is_empty() || key.len() > KEY_MAX || !key.iter().all(plain) {
            return Err(Error::Invalid("credential"));
        }
        Ok(Self(key.to_vec()))
    }

    /// `text` with every occurrence of the secret replaced by `REDACTED`.
    pub fn redact(&self, text: &str) -> String {
        // The secret is ASCII, so it is valid UTF-8 and every match lies on char boundaries.
        let key = core::str::from_utf8(&self.0).unwrap_or(REDACTED);
        text.replace(key, REDACTED)
    }
}

impl core::fmt::Debug for Credential {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        write!(f, "Credential({REDACTED})")
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Overwrites `bytes` with zeros in a way the compiler keeps, for buffers that held a secret
/// (a credential, a request with its header) and are freed or reused next.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        // SAFETY: `b` is a valid, aligned byte of the slice; the volatile write keeps the
        // compiler from removing a store to memory that is not read again.
        unsafe { core::ptr::write_volatile(b, 0) };
    }
}

/// The second provider: AD14's bridge (#292, docs/AD14-Bridge.md, decision I82), the Claude
/// Code CLI on the host, signed in with the user's subscription, behind the wire format of
/// `anthropic`. A caller builds the request with `anthropic::request(req, NAME, token)` and
/// decodes the response with `anthropic::Response`; only the address and the authentication
/// differ. The guest verifies the bridge's certificate for `NAME` against the bridge's own
/// root, read from `CA_FILE`, and nothing else, and sends the bridge's token from `KEY_FILE`
/// as the credential.
pub mod bridge {
    use super::*;

    /// The name in the bridge's certificate; the guest reaches the bridge at 10.0.2.2.
    pub const NAME: &str = "claude-bridge.internal";
    /// The bridge's default port (`claude_bridge.py`'s `PORT`).
    pub const PORT: u16 = 47821;
    /// The token's file at the file service's top level, which no confined process can name.
    pub const KEY_FILE: &[u8] = b"Bridge.KEY";
    /// The root's file beside it: the root certificate's DER in hex digits.
    pub const CA_FILE: &[u8] = b"Bridge.CA";
    /// Bytes of the root certificate at most.
    pub const CA_MAX: usize = 2048;

    /// The root certificate's DER from `CA_FILE`'s bytes: hex digits, upper or lower case,
    /// then optional white space. `Invalid` for anything else, an odd count or an empty or
    /// oversized certificate. The certificate itself is checked when rustls takes it.
    pub fn root(text: &[u8]) -> Result<Vec<u8>, Error> {
        let end = text
            .iter()
            .rposition(|c| !c.is_ascii_whitespace())
            .map_or(0, |i| i + 1);
        let hex = &text[..end];
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        if hex.is_empty() || !hex.len().is_multiple_of(2) || hex.len() > 2 * CA_MAX {
            return Err(Error::Invalid("bridge root"));
        }
        hex.chunks(2)
            .map(|p| Some(digit(p[0])? << 4 | digit(p[1])?))
            .collect::<Option<Vec<u8>>>()
            .ok_or(Error::Invalid("bridge root"))
    }
}

/// OpenAI Responses. One workspace function per turn, no parallel calls or hosted tools.
pub mod openai {
    use super::*;
    use json::Value;
    pub const HOST: &str = "api.openai.com";
    const BAD: Error = Error::Protocol("responses event");
    const MAX: usize = 32 << 10;

    #[derive(Debug)]
    pub struct Call {
        pub id: String,
        pub command: String,
    }

    pub fn request(
        req: &Request,
        host: &str,
        key: &Credential,
        result: Option<(&Call, &str, Option<&str>)>,
        tools: bool,
    ) -> Result<Vec<u8>, Error> {
        if host != HOST && !(host == "tls.test" && req.model == "openai-fixture") {
            return Err(Error::Invalid("OpenAI host"));
        }
        if req.messages.is_empty() || req.max_tokens == 0 {
            return Err(Error::Invalid("request"));
        }
        let mut body = String::from("{\"model\":");
        quote(&mut body, req.model);
        body.push_str(&alloc::format!(
            ",\"stream\":true,\"store\":false,\"max_output_tokens\":{}",
            req.max_tokens
        ));
        if tools {
            body.push_str(r#","parallel_tool_calls":false,"tools":[{"type":"function","name":"workspace","description":"Run one AD15 tool. command is the text after @tool including any patch body, without the @end line.","strict":true,"parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false}}]"#);
            if let Some(system) = req.system {
                body.push_str(",\"instructions\":");
                quote(
                    &mut body,
                    &alloc::format!(
                        "{system}\nUse only the workspace function for tools. Never put an @tool line in output text."
                    ),
                );
            }
        }
        body.push_str(",\"input\":[");
        for (i, m) in req.messages.iter().enumerate() {
            if i != 0 {
                body.push(',')
            }
            body.push_str(match m.role {
                Role::User => r#"{"role":"user","content":"#,
                Role::Assistant => r#"{"role":"assistant","content":"#,
            });
            quote(&mut body, m.text);
            body.push('}');
        }
        if let Some((c, output, instruction)) = result {
            body.push_str(r#",{"type":"function_call","name":"workspace","call_id":"#);
            quote(&mut body, &c.id);
            body.push_str(",\"arguments\":");
            let mut args = String::from("{\"command\":");
            quote(&mut args, &c.command);
            args.push('}');
            quote(&mut body, &args);
            body.push_str(r#"},{"type":"function_call_output","call_id":"#);
            quote(&mut body, &c.id);
            body.push_str(",\"output\":");
            quote(&mut body, output);
            body.push('}');
            if let Some(text) = instruction {
                body.push_str(r#",{"role":"user","content":"#);
                quote(&mut body, text);
                body.push('}');
            }
        }
        body.push_str("]}");
        let mut out =
            alloc::format!("POST /v1/responses HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer ")
                .into_bytes();
        out.extend_from_slice(&key.0);
        let headers = alloc::format!(
            "\r\nContent-Type: application/json\r\nAccept: text/event-stream\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        out.extend_from_slice(headers.as_bytes());
        out.extend_from_slice(body.as_bytes());
        Ok(out)
    }

    #[derive(Debug, Default, PartialEq)]
    enum Phase {
        #[default]
        Idle,
        Message,
        Text,
        TextDone,
        PartDone,
        Args,
        ArgsDone,
    }

    #[derive(Debug, Default)]
    pub(super) struct Stream {
        seq: u32,
        first: u32,
        response: String,
        item: String,
        phase: Phase,
        text: String,
        args: String,
        call_id: String,
        items: Vec<Value>,
        pub(super) call: Option<Call>,
        pub(super) completed: bool,
    }

    fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str, Error> {
        v.get(k).and_then(Value::str).ok_or(BAD)
    }
    fn id(v: &Value, k: &str) -> Result<String, Error> {
        let s = field(v, k)?;
        require(
            (1..=256).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        )?;
        Ok(s.into())
    }
    fn require(ok: bool) -> Result<(), Error> {
        if ok { Ok(()) } else { Err(BAD) }
    }
    fn number(v: &Value, k: &str, n: u32) -> Result<(), Error> {
        require(v.get(k).and_then(Value::unsigned) == Some(n))
    }

    // Function items may omit status independently in each snapshot. Message status
    // remains mandatory. No supplied status may contradict its phase.
    fn item_status(item: &Value, expected: &str) -> bool {
        match item.get("status") {
            Some(status) => status.str() == Some(expected),
            None => field(item, "type") == Ok("function_call"),
        }
    }

    fn same_item(a: &Value, b: &Value) -> bool {
        if field(a, "type") != Ok("function_call") {
            return a == b;
        }
        let (Value::Obj(left), Value::Obj(right)) = (a, b) else {
            return false;
        };
        item_status(b, "completed")
            && left
                .iter()
                .filter(|(k, _)| k != "status")
                .eq(right.iter().filter(|(k, _)| k != "status"))
    }
    fn append(s: &mut String, d: &str) -> Result<(), Error> {
        if d.len() > MAX - s.len() {
            return Err(Error::TooLarge);
        }
        s.push_str(d);
        Ok(())
    }

    impl Stream {
        pub(super) fn event(
            &mut self,
            data: &[u8],
            events: &mut VecDeque<Event>,
        ) -> Result<(), Error> {
            use Phase::*;
            let v = json::unique(data).ok_or(BAD)?;
            let kind = field(&v, "type")?;
            require(!self.completed && self.seq < 65536)?;
            // The reference examples start at 1. A zero-based stream is also valid.
            if self.seq == 0 && v.get("sequence_number").and_then(Value::unsigned) == Some(1) {
                self.first = 1;
            }
            number(&v, "sequence_number", self.seq + self.first)?;
            self.seq += 1;
            if let Some(r) = v.get("response_id") {
                require(r.str() == Some(&self.response))?
            }
            if kind == "error"
                && matches!(
                    field(&v, "code")?,
                    "rate_limit_exceeded" | "rate_limit_error" | "slow_down"
                )
            {
                return Err(Error::RateLimited {
                    retry_after_seconds: None,
                });
            }
            if matches!(
                kind,
                "response.incomplete"
                    | "response.failed"
                    | "response.refusal.delta"
                    | "response.refusal.done"
            ) {
                return Err(Error::Stopped(kind.into()));
            }
            if matches!(
                kind,
                "response.created" | "response.in_progress" | "response.completed"
            ) {
                let r = v.get("response").ok_or(BAD)?;
                let rid = id(r, "id")?;
                if kind == "response.created" {
                    require(self.seq == 1)?;
                    self.response = rid;
                } else {
                    require(rid == self.response)?
                }
                let Some(Value::Arr(output)) = r.get("output") else {
                    return Err(BAD);
                };
                require(
                    matches!(r.get("error"), None | Some(Value::Null))
                        && matches!(r.get("incomplete_details"), None | Some(Value::Null)),
                )?;
                if kind == "response.completed" {
                    require(
                        self.phase == Idle
                            && field(r, "status")? == "completed"
                            && output.len() == self.items.len()
                            && self.items.iter().zip(output).all(|(a, b)| same_item(a, b))
                            && (self.call.is_some() || !self.text.trim().is_empty()),
                    )?;
                    self.completed = true;
                } else {
                    require(
                        self.seq <= 2 && field(r, "status")? == "in_progress" && output.is_empty(),
                    )?;
                }
                return Ok(());
            }
            require(!self.response.is_empty())?;
            number(&v, "output_index", self.items.len() as u32)?;
            if kind == "response.output_item.added" {
                require(self.phase == Idle && self.call.is_none())?;
                let i = v.get("item").ok_or(BAD)?;
                self.item = id(i, "id")?;
                require(
                    self.items
                        .iter()
                        .all(|old| field(old, "id") != Ok(&self.item)),
                )?;
                require(item_status(i, "in_progress"))?;
                match field(i, "type")? {
                    "function_call" => {
                        require(
                            field(i, "name")? == "workspace" && field(i, "arguments")?.is_empty(),
                        )?;
                        self.call_id = id(i, "call_id")?;
                        self.phase = Args;
                    }
                    "message" => {
                        require(
                            self.items.is_empty()
                                && field(i, "role")? == "assistant"
                                && matches!(i.get("content"),Some(Value::Arr(a)) if a.is_empty()),
                        )?;
                        self.phase = Message;
                    }
                    _ => return Err(BAD),
                }
                return Ok(());
            }
            if kind == "response.output_item.done" {
                let Value::Obj(mut fields) = v else {
                    return Err(BAD);
                };
                let (_, i) = fields.drain(..).find(|(k, _)| k == "item").ok_or(BAD)?;
                require(field(&i, "id")? == self.item && item_status(&i, "completed"))?;
                match self.phase {
                    ArgsDone => {
                        require(
                            field(&i, "type")? == "function_call"
                                && field(&i, "name")? == "workspace"
                                && field(&i, "arguments")? == self.args
                                && field(&i, "call_id")? == self.call_id,
                        )?;
                        let args = json::unique(self.args.as_bytes()).ok_or(BAD)?;
                        let command = field(&args, "command")?;
                        require(
                            matches!(&args,Value::Obj(a) if a.len()==1)
                                && !command.is_empty()
                                // AD15 appends LF even after a terminal CR.
                                && !command.split('\n').any(|l| matches!(l, "@end" | "@end\r")),
                        )?;
                        self.call = Some(Call {
                            id: core::mem::take(&mut self.call_id),
                            command: command.into(),
                        });
                    }
                    PartDone => {
                        require(
                            field(&i, "type")? == "message" && field(&i, "role")? == "assistant",
                        )?;
                        let Some(Value::Arr(parts)) = i.get("content") else {
                            return Err(BAD);
                        };
                        let [p] = parts.as_slice() else {
                            return Err(BAD);
                        };
                        require(
                            field(p, "type")? == "output_text" && field(p, "text")? == self.text,
                        )?;
                    }
                    _ => return Err(BAD),
                }
                self.items.push(i);
                self.phase = Idle;
                return Ok(());
            }
            require(field(&v, "item_id")? == self.item)?;
            if matches!(self.phase, Message | Text | TextDone) {
                number(&v, "content_index", 0)?
            }
            match (&self.phase, kind) {
                (Args, "response.function_call_arguments.delta") => {
                    append(&mut self.args, field(&v, "delta")?)?
                }
                (Args, "response.function_call_arguments.done") => {
                    require(
                        field(&v, "arguments")? == self.args
                            && v.get("name").is_none_or(|n| n.str() == Some("workspace")),
                    )?;
                    self.phase = ArgsDone;
                }
                (Message, "response.content_part.added") => {
                    let p = v.get("part").ok_or(BAD)?;
                    require(field(p, "type")? == "output_text" && field(p, "text")?.is_empty())?;
                    self.phase = Text;
                }
                (Text, "response.output_text.delta") => {
                    let d = field(&v, "delta")?;
                    append(&mut self.text, d)?;
                    if !d.is_empty() {
                        events.push_back(Event::Text(d.into()))
                    }
                }
                (Text, "response.output_text.done") => {
                    require(field(&v, "text")? == self.text)?;
                    self.phase = TextDone;
                }
                (TextDone, "response.content_part.done") => {
                    let p = v.get("part").ok_or(BAD)?;
                    require(field(p, "type")? == "output_text" && field(p, "text")? == self.text)?;
                    self.phase = PartDone;
                }
                _ => return Err(BAD),
            }
            Ok(())
        }
    }
}

/// Anthropic's Messages API, `POST /v1/messages` with `"stream": true`, as documented at
/// platform.claude.com (API version `VERSION`).
pub mod anthropic {
    use super::*;

    /// The service's host name; the guest reaches it at an address the caller resolves.
    pub const HOST: &str = "api.anthropic.com";
    /// The `anthropic-version` header.
    pub const VERSION: &str = "2026-10-21";

    /// The HTTP/1.1 request for `req` to `host`, authenticated by `key`. The connection closes
    /// after the response (`Connection: close`) and the service listens on its default port
    /// (443). `Invalid` for a host that is not a DNS name or IPv4 address (labels of 1 to 63
    /// letters, digits and inner hyphens), an empty conversation, or a `max_tokens` of 0.
    pub fn request(req: &Request, host: &str, key: &Credential) -> Result<Vec<u8>, Error> {
        request_with(req, host, key, false)
    }

    /// `request`, with `"thinking":{"type":"disabled"}` when `no_thinking`: a model that thinks
    /// by default spends `max_tokens` on thinking too, so a small bound can end in `max_tokens`
    /// before any text (#622). Models that refuse to disable thinking answer 400.
    pub fn request_with(
        req: &Request,
        host: &str,
        key: &Credential,
        no_thinking: bool,
    ) -> Result<Vec<u8>, Error> {
        let label = |l: &str| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        };
        let host_ok = host.len() <= 253 && host.split('.').all(label);
        if !host_ok {
            return Err(Error::Invalid("host"));
        }
        if req.messages.is_empty() || req.max_tokens == 0 {
            return Err(Error::Invalid("request"));
        }
        let mut body = String::from("{\"model\":");
        quote(&mut body, req.model);
        body.push_str(&alloc::format!(
            ",\"max_tokens\":{},\"stream\":true",
            req.max_tokens
        ));
        if no_thinking {
            body.push_str(",\"thinking\":{\"type\":\"disabled\"}");
        }
        if let Some(s) = req.system {
            body.push_str(",\"system\":");
            quote(&mut body, s);
        }
        body.push_str(",\"messages\":[");
        for (i, m) in req.messages.iter().enumerate() {
            if i > 0 {
                body.push(',');
            }
            body.push_str(match m.role {
                Role::User => "{\"role\":\"user\",\"content\":",
                Role::Assistant => "{\"role\":\"assistant\",\"content\":",
            });
            quote(&mut body, m.text);
            body.push('}');
        }
        body.push_str("]}");
        let mut out = alloc::format!("POST /v1/messages HTTP/1.1\r\nHost: {host}\r\nx-api-key: ")
            .into_bytes();
        out.extend_from_slice(&key.0);
        out.extend_from_slice(
            alloc::format!(
                "\r\nanthropic-version: {VERSION}\r\ncontent-type: application/json\r\n\
                 accept: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        );
        out.extend_from_slice(body.as_bytes());
        Ok(out)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Body {
        /// Bytes left of a `Content-Length` body.
        Length(usize),
        /// `Transfer-Encoding: chunked`.
        Chunked(Chunk),
        /// Neither header: the body ends with the connection.
        Close,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Chunk {
        /// Reading a chunk-size line.
        Size,
        /// Bytes left of a chunk's data.
        Data(usize),
        /// The line end after a chunk's data.
        DataEnd,
        /// Reading trailer lines after the last chunk.
        Trailer,
    }

    /// The decoder of one response: status and headers, the body's framing, then either the
    /// event stream (status 200) or the error body.
    #[derive(Debug, Default)]
    pub struct Response {
        /// Bytes of the head, then of the current line of the event stream.
        buf: Vec<u8>,
        /// Bytes of the current chunk-size or trailer line.
        chunk: Vec<u8>,
        status: u16,
        body: Option<Body>,
        /// The error body of a status other than 200.
        error: Vec<u8>,
        /// The event's `data` lines, joined by line ends.
        data: Vec<u8>,
        has_data: bool,
        stop: Option<String>,
        events: VecDeque<Event>,
        done: bool,
        failed: Option<Error>,
        responses: Option<openai::Stream>,
        retry_after: Option<u32>,
        trailer_bytes: usize,
    }

    impl Response {
        /// Shared HTTP/SSE framing, with Responses events and a framing commit barrier.
        pub fn responses() -> Self {
            Self {
                responses: Some(openai::Stream::default()),
                ..Self::default()
            }
        }

        pub fn call(&self) -> Option<&openai::Call> {
            if !self.done || self.failed.is_some() {
                return None;
            }
            self.responses.as_ref()?.call.as_ref()
        }

        pub fn new() -> Self {
            Self::default()
        }

        /// The next event, in order.
        #[allow(clippy::should_implement_trait)] // events can arrive after `None`
        pub fn next(&mut self) -> Option<Event> {
            self.events.pop_front()
        }

        /// Whether the response ended (`End` is queued); further bytes are ignored.
        pub fn done(&self) -> bool {
            self.done
        }

        /// The HTTP status, 0 before the head is complete.
        pub fn status(&self) -> u16 {
            self.status
        }

        /// Takes received bytes. An error is final: every later call returns it again.
        pub fn feed(&mut self, mut data: &[u8]) -> Result<(), Error> {
            if let Some(e) = &self.failed {
                return Err(e.clone());
            }
            let r = (|| {
                if self.body.is_none() {
                    let take = self.head(data)?;
                    data = &data[take..];
                }
                self.framed(data)
            })();
            if let Err(e) = &r {
                self.failed = Some(e.clone());
            }
            r
        }

        /// The connection ended cleanly (TLS `close_notify`, or the end of a plain stream).
        /// `Ok` only if the response is complete; an error body read to the end of the
        /// connection becomes its `Refused` here.
        pub fn finish(&mut self) -> Result<(), Error> {
            if let Some(e) = &self.failed {
                return Err(e.clone());
            }
            if self.done {
                return Ok(());
            }
            if self.responses.is_some() && self.body == Some(Body::Close) && self.status == 200 {
                let result = self.body_end();
                self.failed = result.as_ref().err().cloned();
                return result;
            }
            let e = match self.body {
                Some(Body::Close) if self.status != 200 => self.refused(),
                _ => Error::Disconnected,
            };
            self.failed = Some(e.clone());
            Err(e)
        }

        /// Collects the head; returns how many bytes of `data` it used.
        fn head(&mut self, data: &[u8]) -> Result<usize, Error> {
            let old = self.buf.len();
            let room = HEAD_MAX + 4 - old;
            self.buf.extend_from_slice(&data[..data.len().min(room)]);
            // The end may straddle the previous piece: search from three bytes before it.
            let from = old.saturating_sub(3);
            let Some(end) = find(&self.buf[from..], b"\r\n\r\n").map(|i| i + from) else {
                return if self.buf.len() >= HEAD_MAX + 4 {
                    Err(Error::TooLarge)
                } else {
                    Ok(data.len())
                };
            };
            if end > HEAD_MAX {
                return Err(Error::TooLarge);
            }
            let head = core::mem::take(&mut self.buf);
            let strict = self.responses.is_some();
            if strict
                && head[..end + 2]
                    .windows(2)
                    .any(|w| (w[0] == b'\r') != (w[1] == b'\n'))
            {
                return Err(Error::Protocol("header crlf"));
            }
            let mut lines = head[..end]
                .split(|&c| c == b'\n')
                .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
            let status = lines.next().unwrap_or(b"");
            let code = status
                .strip_prefix(b"HTTP/1.1 ")
                .or_else(|| status.strip_prefix(b"HTTP/1.0 "))
                .filter(|s| s.len() >= 3 && (s.len() == 3 || s[3] == b' '))
                .map(|s| &s[..3])
                .filter(|s| s.iter().all(u8::is_ascii_digit) && s[0] != b'0')
                .ok_or(Error::Protocol("status line"))?;
            self.status = code.iter().fold(0, |n, d| n * 10 + u16::from(d - b'0'));
            if self.status < 200 {
                // An interim response (100 Continue) is not expected without asking for it.
                return Err(Error::Protocol("interim status"));
            }
            let mut body = Body::Close;
            let mut length = None;
            let mut stream = false;
            for line in lines {
                let colon = line
                    .iter()
                    .position(|&c| c == b':')
                    .ok_or(Error::Protocol("header"))?;
                let (name, value) = (&line[..colon], trim(&line[colon + 1..]));
                if strict && !valid_field(line) {
                    return Err(Error::Protocol("header field"));
                }
                if name.eq_ignore_ascii_case(b"retry-after") {
                    self.retry_after = decimal(value).and_then(|n| u32::try_from(n).ok());
                } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
                    if !value.eq_ignore_ascii_case(b"chunked") || (strict && body != Body::Close) {
                        return Err(Error::Protocol("transfer-encoding"));
                    }
                    body = Body::Chunked(Chunk::Size);
                } else if name.eq_ignore_ascii_case(b"content-length") {
                    let n = decimal(value).ok_or(Error::Protocol("content-length"))?;
                    if length.is_some_and(|l| strict || l != n) {
                        return Err(Error::Protocol("content-length"));
                    }
                    length = Some(n);
                } else if name.eq_ignore_ascii_case(b"content-type") {
                    if strict && self.status == 200 {
                        let (mime, params) = split_params(value);
                        if stream
                            || !trim(mime).eq_ignore_ascii_case(b"text/event-stream")
                            || !parameters(params, true)
                        {
                            return Err(Error::Protocol("content-type"));
                        }
                        stream = true;
                    } else {
                        stream = value.len() >= 17
                            && value[..17].eq_ignore_ascii_case(b"text/event-stream");
                    }
                }
            }
            if self.responses.is_some() && body != Body::Close && length.is_some() {
                return Err(Error::Protocol("ambiguous framing"));
            }
            if let (Body::Close, Some(n)) = (body, length) {
                body = Body::Length(n);
            }
            if self.status == 200 && !stream {
                return Err(Error::Protocol("content-type"));
            }
            self.body = Some(body);
            // The bytes of `data` after the head: the head ended at `end + 4` of the
            // collected bytes, of which `old` came from earlier calls.
            let used = end + 4 - old;
            if body == Body::Length(0) {
                self.body_end()?;
            }
            Ok(used)
        }

        /// Undoes the body's framing.
        fn framed(&mut self, mut data: &[u8]) -> Result<(), Error> {
            while !data.is_empty() && !self.done {
                let Some(body) = self.body else { return Ok(()) };
                match body {
                    Body::Close => return self.content(data),
                    Body::Length(0) => return Ok(()), // anything after the body is ignored
                    Body::Length(n) => {
                        let k = n.min(data.len());
                        self.body = Some(Body::Length(n - k));
                        self.content(&data[..k])?;
                        data = &data[k..];
                        if n == k {
                            self.body_end()?;
                        }
                    }
                    Body::Chunked(Chunk::Data(n)) => {
                        let k = n.min(data.len());
                        self.body = Some(Body::Chunked(if n == k {
                            Chunk::DataEnd
                        } else {
                            Chunk::Data(n - k)
                        }));
                        self.content(&data[..k])?;
                        data = &data[k..];
                    }
                    Body::Chunked(state) => {
                        let Some(i) = data.iter().position(|&c| c == b'\n') else {
                            push(&mut self.chunk, data, 1024)?;
                            return Ok(());
                        };
                        push(&mut self.chunk, &data[..i], 1024)?;
                        data = &data[i + 1..];
                        let line = core::mem::take(&mut self.chunk);
                        if self.responses.is_some() && !line.ends_with(b"\r") {
                            return Err(Error::Protocol("chunk crlf"));
                        }
                        let line = line.strip_suffix(b"\r").unwrap_or(&line);
                        match state {
                            Chunk::DataEnd if line.is_empty() => {
                                self.body = Some(Body::Chunked(Chunk::Size))
                            }
                            Chunk::DataEnd => return Err(Error::Protocol("chunk end")),
                            Chunk::Size => {
                                let (size, params) = split_params(line);
                                if self.responses.is_some()
                                    && (size.first().is_none_or(|c| !c.is_ascii_hexdigit())
                                        || (params.is_empty() && size != trim(size))
                                        || !parameters(params, false))
                                {
                                    return Err(Error::Protocol("chunk size"));
                                }
                                let n = hex(trim(size)).ok_or(Error::Protocol("chunk size"))?;
                                self.body = Some(Body::Chunked(if n == 0 {
                                    Chunk::Trailer
                                } else {
                                    Chunk::Data(n)
                                }));
                            }
                            Chunk::Trailer if line.is_empty() => {
                                self.body = Some(Body::Length(0));
                                self.body_end()?;
                            }
                            Chunk::Trailer if self.responses.is_some() => {
                                self.trailer_bytes += line.len() + 2;
                                let name = line.split(|&b| b == b':').next().unwrap_or_default();
                                if self.trailer_bytes > HEAD_MAX
                                    || !valid_field(line)
                                    || [
                                        b"content-length".as_slice(),
                                        b"transfer-encoding",
                                        b"content-type",
                                        b"host",
                                        b"trailer",
                                    ]
                                    .iter()
                                    .any(|k| name.eq_ignore_ascii_case(k))
                                {
                                    return Err(Error::Protocol("trailer"));
                                }
                            }
                            Chunk::Trailer => {}
                            Chunk::Data(_) => unreachable!(),
                        }
                    }
                }
            }
            Ok(())
        }

        /// The body ended by its framing: an error body becomes `Refused`, an event stream
        /// without its end becomes `Disconnected`.
        fn body_end(&mut self) -> Result<(), Error> {
            if self.status != 200 {
                return Err(self.refused());
            }
            if let Some(s) = &self.responses {
                if !s.completed || self.has_data || !self.buf.is_empty() {
                    return Err(Error::Disconnected);
                }
                self.events.push_back(Event::End("end_turn".into()));
                self.done = true;
            }
            if !self.done {
                return Err(Error::Disconnected);
            }
            Ok(())
        }

        /// Body bytes: the error body, or lines of the event stream.
        fn content(&mut self, mut data: &[u8]) -> Result<(), Error> {
            if self.status != 200 {
                // Past its bound the error body is dropped: the status still becomes `Refused`.
                let room = ERROR_MAX - self.error.len();
                self.error.extend_from_slice(&data[..data.len().min(room)]);
                return Ok(());
            }
            while !data.is_empty() && !self.done {
                let Some(i) = data.iter().position(|&c| c == b'\n') else {
                    return push(&mut self.buf, data, LINE_MAX);
                };
                push(&mut self.buf, &data[..i], LINE_MAX)?;
                data = &data[i + 1..];
                let line = core::mem::take(&mut self.buf);
                self.line(line.strip_suffix(b"\r").unwrap_or(&line))?;
            }
            Ok(())
        }

        /// One line of the event stream (the WHATWG server-sent events format, with lines
        /// ended by LF or CRLF).
        fn line(&mut self, line: &[u8]) -> Result<(), Error> {
            if line.is_empty() {
                if self.has_data {
                    let data = core::mem::take(&mut self.data);
                    self.has_data = false;
                    self.event(&data)?;
                }
                return Ok(());
            }
            let (field, value) = match line.iter().position(|&c| c == b':') {
                Some(0) => return Ok(()), // a comment
                Some(i) => (
                    &line[..i],
                    line[i + 1..].strip_prefix(b" ").unwrap_or(&line[i + 1..]),
                ),
                None => (line, &b""[..]),
            };
            if field == b"data" {
                if self.has_data {
                    push(&mut self.data, b"\n", LINE_MAX)?;
                }
                push(&mut self.data, value, LINE_MAX)?;
                self.has_data = true;
            }
            // `event`, `id`, `retry` and unknown fields: the data's own `type` names the event.
            Ok(())
        }

        /// One event's data: a JSON object whose `type` names it. Unknown types are ignored,
        /// as the documentation asks of clients.
        fn event(&mut self, data: &[u8]) -> Result<(), Error> {
            if let Some(s) = &mut self.responses {
                return s.event(data, &mut self.events);
            }
            let v = json::parse(data).ok_or(Error::Protocol("event json"))?;
            let text = |v: Option<&json::Value>| v.and_then(json::Value::str).map(String::from);
            match v.get("type").and_then(json::Value::str) {
                Some("content_block_start") => {
                    let b = v.get("content_block");
                    if b.and_then(|b| b.get("type")).and_then(json::Value::str) == Some("text")
                        && let Some(t) =
                            text(b.and_then(|b| b.get("text"))).filter(|t| !t.is_empty())
                    {
                        self.events.push_back(Event::Text(t));
                    }
                }
                Some("content_block_delta") => {
                    let d = v.get("delta");
                    if d.and_then(|d| d.get("type")).and_then(json::Value::str)
                        == Some("text_delta")
                    {
                        let t = text(d.and_then(|d| d.get("text")))
                            .ok_or(Error::Protocol("text_delta"))?;
                        self.events.push_back(Event::Text(t));
                    }
                }
                Some("message_delta") => {
                    if let Some(s) = text(v.get("delta").and_then(|d| d.get("stop_reason"))) {
                        self.stop = Some(s);
                    }
                }
                Some("message_stop") => {
                    self.events
                        .push_back(Event::End(self.stop.take().unwrap_or_default()));
                    self.done = true;
                }
                Some("error") => {
                    let e = v.get("error");
                    return Err(Error::Failed {
                        kind: text(e.and_then(|e| e.get("type"))).unwrap_or_default(),
                        message: text(e.and_then(|e| e.get("message"))).unwrap_or_default(),
                    });
                }
                Some(_) => {} // message_start, ping, content_block_stop and later additions
                None => return Err(Error::Protocol("event type")),
            }
            Ok(())
        }

        /// The error body as `Refused`; a body that is not the documented error object keeps
        /// the status with an empty type.
        fn refused(&self) -> Error {
            if self.responses.is_some() && self.status == 429 {
                return Error::RateLimited {
                    retry_after_seconds: self.retry_after,
                };
            }
            let v = json::parse(&self.error);
            let e = v.as_ref().and_then(|v| v.get("error"));
            let s = |k| {
                e.and_then(|e| e.get(k))
                    .and_then(json::Value::str)
                    .map(String::from)
            };
            Error::Refused {
                status: self.status,
                kind: s("type").unwrap_or_default(),
                message: s("message").unwrap_or_default(),
            }
        }
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    fn token(c: u8) -> bool {
        c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_~\x60|".contains(&c)
    }

    fn field_byte(c: u8) -> bool {
        c == b'\t' || (c >= b' ' && c != 127)
    }

    fn valid_field(line: &[u8]) -> bool {
        let Some(i) = line.iter().position(|&b| b == b':') else {
            return false;
        };
        i != 0
            && line[..i].iter().copied().all(token)
            && line[i + 1..].iter().copied().all(field_byte)
    }

    fn split_params(line: &[u8]) -> (&[u8], &[u8]) {
        line.split_at(line.iter().position(|&b| b == b';').unwrap_or(line.len()))
    }

    // Media parameters require a value. Chunk extensions also allow a bare token.
    // Quoted strings can contain semicolons and escaped characters.
    fn parameters(mut rest: &[u8], media: bool) -> bool {
        // Chunk BWS belongs to a following ';' or '=' production. Trimming
        // while parsing must not consume whitespace after the last extension.
        if !media && matches!(rest.last(), Some(b' ' | b'\t')) {
            return false;
        }
        while !rest.is_empty() {
            let Some(next) = rest.strip_prefix(b";") else {
                return false;
            };
            rest = trim(next);
            if media && (rest.is_empty() || rest.starts_with(b";")) {
                continue; // RFC 9110 §5.6.6 permits an empty parameter slot.
            }
            let n = rest.iter().take_while(|&&b| token(b)).count();
            if n == 0 {
                return false;
            }
            // Media parameters require name=value. Chunk extensions permit BWS
            // on either side of '=' (RFC 9110 §5.6.6 and RFC 9112 §7.1.1).
            rest = if media { &rest[n..] } else { trim(&rest[n..]) };
            let Some(value) = rest.strip_prefix(b"=") else {
                if media {
                    return false;
                }
                continue;
            };
            rest = if media { value } else { trim(value) };
            if let Some(mut quoted) = rest.strip_prefix(b"\"") {
                loop {
                    let Some((&b, tail)) = quoted.split_first() else {
                        return false;
                    };
                    if b == b'"' {
                        rest = trim(tail);
                        break;
                    }
                    if !field_byte(b) {
                        return false;
                    }
                    quoted = tail;
                    if b == b'\\' {
                        let Some((&escaped, tail)) = quoted.split_first() else {
                            return false;
                        };
                        if !field_byte(escaped) {
                            return false;
                        }
                        quoted = tail;
                    }
                }
            } else {
                let n = rest.iter().take_while(|&&b| token(b)).count();
                if n == 0 {
                    return false;
                }
                rest = trim(&rest[n..]);
            }
        }
        true
    }

    fn trim(v: &[u8]) -> &[u8] {
        let s = v
            .iter()
            .position(|c| !matches!(c, b' ' | b'\t'))
            .unwrap_or(v.len());
        let e = v
            .iter()
            .rposition(|c| !matches!(c, b' ' | b'\t'))
            .map_or(s, |i| i + 1);
        &v[s..e]
    }

    fn decimal(v: &[u8]) -> Option<usize> {
        if v.is_empty() || v.len() > 12 || !v.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(v.iter().fold(0, |n, d| n * 10 + usize::from(d - b'0')))
    }

    fn hex(v: &[u8]) -> Option<usize> {
        if v.is_empty() || v.len() > 8 {
            return None;
        }
        v.iter()
            .try_fold(0, |n, &d| Some(n * 16 + (d as char).to_digit(16)? as usize))
    }
}

/// Appends `data` to `buf` while it stays within `max` bytes.
fn push(buf: &mut Vec<u8>, data: &[u8], max: usize) -> Result<(), Error> {
    if buf.len() + data.len() > max {
        return Err(Error::TooLarge);
    }
    buf.extend_from_slice(data);
    Ok(())
}

/// `s` as a JSON string (RFC 8259): quotes, backslashes and control characters escaped.
pub fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&alloc::format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A bounded JSON reader (RFC 8259) for the events and error bodies: strings are kept, numbers
/// retain their spelling so different non-integer values cannot compare equal.
pub mod json {
    use super::{DEPTH_MAX, VALUES_MAX};
    use alloc::string::String;
    use alloc::vec::Vec;

    #[derive(Debug, PartialEq)]
    pub enum Value {
        Null,
        Bool(bool),
        Num(String),
        Str(String),
        Arr(Vec<Value>),
        Obj(Vec<(String, Value)>),
    }

    impl Value {
        pub(super) fn unsigned(&self) -> Option<u32> {
            match self {
                Self::Num(s) => s.parse().ok(),
                _ => None,
            }
        }
        /// The member `k` of an object; the first, if it repeats.
        pub fn get(&self, k: &str) -> Option<&Value> {
            match self {
                Value::Obj(m) => m.iter().find(|(n, _)| n == k).map(|(_, v)| v),
                _ => None,
            }
        }

        pub fn str(&self) -> Option<&str> {
            match self {
                Value::Str(s) => Some(s),
                _ => None,
            }
        }
    }

    /// The single value of `text` with optional white space around it, or `None`.
    pub fn parse(text: &[u8]) -> Option<Value> {
        read(text, false)
    }

    pub(super) fn unique(text: &[u8]) -> Option<Value> {
        read(text, true)
    }

    fn read(text: &[u8], unique: bool) -> Option<Value> {
        let mut p = Parser {
            unique,
            s: text,
            i: 0,
            values: 0,
        };
        let v = p.value(0)?;
        p.ws();
        (p.i == text.len()).then_some(v)
    }

    struct Parser<'a> {
        unique: bool,
        s: &'a [u8],
        i: usize,
        values: usize,
    }

    impl Parser<'_> {
        fn ws(&mut self) {
            while matches!(self.s.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                self.i += 1;
            }
        }

        fn eat(&mut self, c: u8) -> Option<()> {
            (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
        }

        fn word(&mut self, w: &[u8], v: Value) -> Option<Value> {
            self.s[self.i..].starts_with(w).then(|| {
                self.i += w.len();
                v
            })
        }

        fn value(&mut self, depth: usize) -> Option<Value> {
            self.values += 1;
            if depth > DEPTH_MAX || self.values > VALUES_MAX {
                return None;
            }
            self.ws();
            match *self.s.get(self.i)? {
                b'{' => {
                    self.i += 1;
                    let mut m = Vec::new();
                    self.ws();
                    if self.eat(b'}').is_some() {
                        return Some(Value::Obj(m));
                    }
                    loop {
                        self.ws();
                        let k = self.string()?;
                        self.ws();
                        self.eat(b':')?;
                        m.push((k, self.value(depth + 1)?));
                        self.ws();
                        if self.eat(b'}').is_some() {
                            // Canonicalize only strict Responses objects. The Messages
                            // reader deliberately keeps the first occurrence of a key.
                            if self.unique {
                                m.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                                if m.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                                    return None;
                                }
                            }
                            return Some(Value::Obj(m));
                        }
                        self.eat(b',')?;
                    }
                }
                b'[' => {
                    self.i += 1;
                    let mut a = Vec::new();
                    self.ws();
                    if self.eat(b']').is_some() {
                        return Some(Value::Arr(a));
                    }
                    loop {
                        a.push(self.value(depth + 1)?);
                        self.ws();
                        if self.eat(b']').is_some() {
                            return Some(Value::Arr(a));
                        }
                        self.eat(b',')?;
                    }
                }
                b'"' => self.string().map(Value::Str),
                b't' => self.word(b"true", Value::Bool(true)),
                b'f' => self.word(b"false", Value::Bool(false)),
                b'n' => self.word(b"null", Value::Null),
                _ => self.number(),
            }
        }

        fn digits(&mut self) -> usize {
            let s = self.i;
            while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                self.i += 1;
            }
            self.i - s
        }

        fn number(&mut self) -> Option<Value> {
            let start = self.i;
            let _ = self.eat(b'-');
            if self.eat(b'0').is_none() && self.digits() == 0 {
                return None;
            }
            if self.eat(b'.').is_some() && self.digits() == 0 {
                return None;
            }
            if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
                self.i += 1;
                if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                    self.i += 1;
                }
                if self.digits() == 0 {
                    return None;
                }
            }
            Some(Value::Num(
                core::str::from_utf8(&self.s[start..self.i]).ok()?.into(),
            ))
        }

        fn hex4(&mut self) -> Option<u32> {
            let h = self.s.get(self.i..self.i + 4)?;
            self.i += 4;
            h.iter()
                .try_fold(0, |n, &d| Some(n * 16 + (d as char).to_digit(16)?))
        }

        fn string(&mut self) -> Option<String> {
            self.eat(b'"')?;
            let mut out = Vec::new();
            loop {
                let c = *self.s.get(self.i)?;
                self.i += 1;
                match c {
                    b'"' => return String::from_utf8(out).ok(),
                    b'\\' => {
                        let e = *self.s.get(self.i)?;
                        self.i += 1;
                        let ch = match e {
                            b'"' => '"',
                            b'\\' => '\\',
                            b'/' => '/',
                            b'b' => '\u{8}',
                            b'f' => '\u{c}',
                            b'n' => '\n',
                            b'r' => '\r',
                            b't' => '\t',
                            b'u' => {
                                let hi = self.hex4()?;
                                let code = if (0xd800..0xdc00).contains(&hi) {
                                    self.eat(b'\\')?;
                                    self.eat(b'u')?;
                                    let lo = self.hex4()?;
                                    if !(0xdc00..0xe000).contains(&lo) {
                                        return None;
                                    }
                                    0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                                } else {
                                    hi
                                };
                                char::from_u32(code)? // a lone low surrogate fails here
                            }
                            _ => return None,
                        };
                        let mut b = [0; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
                    }
                    0..0x20 => return None,
                    c => out.push(c),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::anthropic::{Response, request};
    use super::*;
    use alloc::format;
    use alloc::string::ToString;
    use alloc::vec;

    const KEY: &str = "sk-test-0123456789abcdef";

    fn sse(events: &[&str]) -> String {
        events
            .iter()
            .map(|d| format!("event: x\ndata: {d}\n\n"))
            .collect()
    }

    #[test]
    fn responses_request_and_framing() {
        let req = Request {
            model: "gpt-4.1-nano",
            system: None,
            messages: &[Message {
                role: Role::User,
                text: "hello",
            }],
            max_tokens: 256,
        };
        let key = Credential::new(KEY.as_bytes()).unwrap();
        for host in ["wrong.test", "tls.test", "api.openai.com\r\nX: bad"] {
            assert_eq!(
                openai::request(&req, host, &key, None, false),
                Err(Error::Invalid("OpenAI host"))
            );
        }
        let wire = openai::request(&req, openai::HOST, &key, None, false).unwrap();
        let (head, body) = core::str::from_utf8(&wire)
            .unwrap()
            .split_once("\r\n\r\n")
            .unwrap();
        assert!(head.starts_with("POST /v1/responses HTTP/1.1\r\nHost: api.openai.com\r\n"));
        assert!(head.contains(&format!("Authorization: Bearer {KEY}\r\n")));
        assert!(!body.contains(KEY));
        let body = json::unique(body.as_bytes()).unwrap();
        assert_eq!(
            body.get("max_output_tokens"),
            Some(&json::Value::Num("256".into()))
        );
        assert!(body.get("tools").is_none());
        let mut r = Response::responses();
        assert_eq!(r.feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 1\r\nContent-Type: text/event-stream\r\n\r\n"),Err(Error::Protocol("ambiguous framing")));
        assert!(r.call().is_none());
    }

    #[test]
    fn responses_commit_only_after_body() {
        let item = r#"{"id":"fc","type":"function_call","call_id":"c","name":"workspace","arguments":"{\"command\":\"list\"}","status":"completed"}"#;
        let start = item
            .replace("completed", "in_progress")
            .replace(r#"{\"command\":\"list\"}"#, "");
        let events = [
            r#"{"type":"response.created","sequence_number":0,"response":{"id":"r","status":"in_progress","output":[]}}"#.into(),
            format!(r#"{{"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":{start}}}"#),
            r#"{"type":"response.function_call_arguments.delta","sequence_number":2,"output_index":0,"item_id":"fc","delta":"{\"command\":"}"#.into(),
            r#"{"type":"response.function_call_arguments.delta","sequence_number":3,"output_index":0,"item_id":"fc","delta":"\"list\"}"}"#.into(),
            r#"{"type":"response.function_call_arguments.done","sequence_number":4,"output_index":0,"item_id":"fc","arguments":"{\"command\":\"list\"}"}"#.into(),
            format!(r#"{{"type":"response.output_item.done","sequence_number":5,"output_index":0,"item":{item}}}"#),
            format!(r#"{{"type":"response.completed","sequence_number":6,"response":{{"id":"r","status":"completed","output":[{item}]}}}}"#),
        ];
        let good = events
            .iter()
            .map(|e| format!("data: {e}\n\n"))
            .collect::<String>();
        let check = |body: &str, complete: bool| {
            let mut r = Response::responses();
            let wire = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            for b in wire.bytes() {
                if r.feed(&[b]).is_err() {
                    break;
                }
            }
            assert_eq!(r.done(), complete);
            assert_eq!(
                r.call().map(|c| c.command.as_str()),
                complete.then_some("list")
            );
            assert_eq!(r.next().is_some(), complete);
        };
        check(&good, true);
        // Each fragment and snapshot carries JSON-escaped arguments inside SSE JSON.
        check(&good.replace("list", r"list\\r\\n@end\\r"), false);
        check(&good.replace("list", r"list\\r\\n@end\\r\\nextra"), false);
        let omitted = good
            .replace(r#","status":"in_progress"}"#, "}")
            .replace(r#","status":"completed"}"#, "}");
        check(&omitted, true);
        check(
            &good.replacen(r#""status":"in_progress"}"#, r#""status":"completed"}"#, 1),
            false,
        );
        let reordered = item.replace(
            r#""id":"fc","type":"function_call""#,
            r#""type":"function_call","id":"fc""#,
        );
        check(
            &good.replace(&events[6], &events[6].replace(item, &reordered)),
            true,
        );
        check(
            &good.replace(&events[6], &events[6].replace("list", "lost")),
            false,
        );
        assert_ne!(json::unique(b"[1,2]"), json::unique(b"[2,1]"));
        assert_ne!(json::unique(b"[-1]"), json::unique(b"[-2]"));

        let close = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
        let mut patch = Response::responses();
        patch.feed(close.as_bytes()).unwrap();
        patch
            .feed(
                good.replace("list", r"patch a.rs new\\r\\n@with\\r\\n@tool list")
                    .as_bytes(),
            )
            .unwrap();
        patch.finish().unwrap();
        assert_eq!(
            patch.call().map(|c| c.command.as_str()),
            Some("patch a.rs new\r\n@with\r\n@tool list")
        );
        let mut eof = Response::responses();
        eof.feed(close.as_bytes()).unwrap();
        let (prefix, tail) = good.split_at(good.len() - 1);
        eof.feed(prefix.as_bytes()).unwrap();
        assert_eq!(eof.finish(), Err(Error::Disconnected));
        assert_eq!(eof.feed(tail.as_bytes()), Err(Error::Disconnected));
        assert_eq!(eof.finish(), Err(Error::Disconnected));
        assert_eq!(eof.status(), 200);
        assert!(!eof.done() && eof.call().is_none() && eof.next().is_none());

        let chunked = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{good}\r\n0\r\nX-End: ok\r\n\r\n",
            good.len()
        );
        let mut valid = Response::responses();
        for b in chunked.bytes() {
            valid.feed(&[b]).unwrap()
        }
        assert!(valid.call().is_some());
        let mut extension = Response::responses();
        extension
            .feed(
                chunked
                    .replace("\r\n0\r\n", "\r\n0; extra = value\r\n")
                    .as_bytes(),
            )
            .unwrap();
        assert!(extension.call().is_some());
        for media in [
            "text/event-stream;",
            "text/event-stream; ; charset=utf-8;\t;",
        ] {
            let mut r = Response::responses();
            r.feed(
                chunked
                    .replace("text/event-stream; charset=utf-8", media)
                    .as_bytes(),
            )
            .unwrap();
            assert!(r.call().is_some());
        }
        for malformed in [
            chunked.replace("\r\n0\r\n", "\r\n0;flag \r\n"),
            chunked.replace("\r\n0\r\n", "\r\n0;extra=value\t\r\n"),
            chunked.replace("\r\n0\r\n", "\r\n0;extra=\"value\" \r\n"),
            chunked.replace("charset=utf-8", "charset = utf-8"),
            chunked.replace("charset=utf-8", "charset\t=utf-8"),
            chunked.replace("charset=utf-8", "charset= \"utf-8\""),
            chunked.replace("event-stream;", "event-streamx;"),
            chunked.replace("charset=utf-8", "invalid"),
            chunked.replace("\r\n\r\n", "\r\n\n"),
            chunked.replace("\r\ndata:", "\ndata:"),
            chunked.replace("\r\n0\r\n", "\n0\r\n"),
            chunked.replace("\r\n0\r\n", "\r\n0\n"),
            chunked.replace("\r\n0\r\n", "\r\n0;=bad\r\n"),
            chunked.replace("X-End: ok", "no colon"),
            chunked.replace("X-End: ok", "bad name: value"),
            chunked.replace("X-End: ok", "X-End: \0"),
            chunked.replace("X-End: ok", "Content-Length: 0"),
            chunked.replace("ok\r\n", "ok\n"),
        ] {
            let mut r = Response::responses();
            assert!(
                r.feed(malformed.as_bytes())
                    .and_then(|()| r.finish())
                    .is_err()
            );
            assert!(!r.done() && r.call().is_none() && r.next().is_none());
        }
        let mut cut = Response::responses();
        let wire = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{good}",
            good.len() + 1
        );
        assert_eq!(cut.feed(wire.as_bytes()), Ok(()));
        assert_eq!(cut.finish(), Err(Error::Disconnected));
        assert!(cut.call().is_none() && cut.next().is_none());
        let mut limited = Response::responses();
        let wire = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{}data: {{\"type\":\"error\",\"code\":\"slow_down\",\"sequence_number\":6}}\n\n",
            good.split("data: {\"type\":\"response.completed")
                .next()
                .unwrap_or_default()
        );
        assert_eq!(
            limited.feed(wire.as_bytes()),
            Err(Error::RateLimited {
                retry_after_seconds: None
            })
        );
        assert!(limited.call().is_none() && limited.next().is_none());
        for bad in [
            format!(
                "data: {}\n\ndata: {{\"type\":\"response.completed\",\"sequence_number\":1,\"response\":{{\"id\":\"r\",\"status\":\"completed\",\"output\":[]}}}}\n\n",
                events[0]
            ),
            good.replace("response.completed", "response.refusal.done"),
            good.replace(r#"\"command\":"#, r#"\"command\":\"bad\",\"command\":"#),
            good.replace(
                &events[6],
                &events[1]
                    .replace("number\":1", "number\":6")
                    .replace("index\":0", "index\":1"),
            ),
            good.replace("number\":3", "number\":2"),
            good.replacen("list", "lost", 1),
            good.replace("arguments.delta", "unknown"),
            good.replace("status\":\"completed", "status\":\"incomplete"),
            good.replace("item_id\":\"fc", "item_id\":\"x"),
            good.replace("list", &"x".repeat(32769)),
            good.replace("\"delta\":", "\"delta\":\"\",\"delta\":"),
            good.replace("response.completed", "response.incomplete"),
            good.replace("response.completed", "error"),
            format!("{good}data: {}\n\n", events[2]),
            good[..good.len() - 2].into(),
        ] {
            check(&bad, false)
        }
    }

    fn good_events() -> String {
        sse(&[
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"usage":{"input_tokens":5,"output_tokens":1}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"ping"}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo é😀 \"q\"\n"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"some_future_event","x":[1,2.5e3,-0,true,false,null]}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":12}}"#,
            r#"{"type":"message_stop"}"#,
        ])
    }

    const GOOD_TEXT: &str = "Hello \u{e9}\u{1f600} \"q\"\n";

    fn chunked(body: &[u8], size: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for c in body.chunks(size) {
            out.extend_from_slice(format!("{:x};ext=1\r\n", c.len()).as_bytes());
            out.extend_from_slice(c);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\nx-trailer: 1\r\n\r\n");
        out
    }

    fn stream_head() -> &'static [u8] {
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\nrequest-id: req_1\r\n\r\n"
    }

    /// Feeds `bytes` in pieces of `step`, then `finish` when `clean`: the text, the stop
    /// reason and the error.
    fn run(bytes: &[u8], step: usize, clean: bool) -> (String, Option<String>, Option<Error>) {
        let mut r = Response::new();
        let (mut text, mut end, mut err) = (String::new(), None, None);
        for part in bytes.chunks(step.max(1)) {
            if let Err(e) = r.feed(part) {
                err = Some(e);
                break;
            }
        }
        if err.is_none() && clean {
            err = r.finish().err();
        }
        while let Some(e) = r.next() {
            match e {
                Event::Text(t) => text.push_str(&t),
                Event::End(s) => end = Some(s),
            }
        }
        (text, end, err)
    }

    fn good_response(size: usize) -> Vec<u8> {
        [stream_head(), &chunked(good_events().as_bytes(), size)].concat()
    }

    #[test]
    fn request_bytes() {
        let key = Credential::new(format!("{KEY}\r\n").as_bytes()).unwrap();
        let msgs = [
            Message {
                role: Role::User,
                text: "hi \"there\"\n\u{1}",
            },
            Message {
                role: Role::Assistant,
                text: "\u{e9}",
            },
        ];
        let req = Request {
            model: "claude-opus-5-5",
            system: Some("be\\brief"),
            messages: &msgs,
            max_tokens: 64,
        };
        let got = String::from_utf8(request(&req, "api.anthropic.com", &key).unwrap()).unwrap();
        let body = "{\"model\":\"claude-opus-5-5\",\"max_tokens\":64,\"stream\":true,\"system\":\"be\\\\brief\",\
                    \"messages\":[{\"role\":\"user\",\"content\":\"hi \\\"there\\\"\\n\\u0001\"},\
                    {\"role\":\"assistant\",\"content\":\"\u{e9}\"}]}";
        let want = format!(
            "POST /v1/messages HTTP/1.1\r\nHost: api.anthropic.com\r\nx-api-key: {KEY}\r\n\
             anthropic-version: 2026-10-21\r\ncontent-type: application/json\r\naccept: text/event-stream\r\n\
             content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(got, want);
        assert!(json::parse(body.as_bytes()).is_some());
        let off = String::from_utf8(
            anthropic::request_with(&req, "api.anthropic.com", &key, true).unwrap(),
        )
        .unwrap();
        let body_off = body.replacen(
            "\"stream\":true,",
            "\"stream\":true,\"thinking\":{\"type\":\"disabled\"},",
            1,
        );
        assert!(off.ends_with(&format!(
            "content-length: {}\r\nconnection: close\r\n\r\n{body_off}",
            body_off.len()
        )));
        assert!(json::parse(body_off.as_bytes()).is_some());
        let none = Request {
            messages: &[],
            ..req
        };
        assert_eq!(request(&none, "h", &key), Err(Error::Invalid("request")));
        let zero = Request {
            max_tokens: 0,
            ..req
        };
        assert_eq!(request(&zero, "h", &key), Err(Error::Invalid("request")));
        for host in [
            "",
            "a b",
            "h\r\nx: y",
            "h/x",
            "..",
            "a..b",
            "-a",
            "a-",
            "a.",
            "h:443",
        ] {
            assert_eq!(request(&req, host, &key), Err(Error::Invalid("host")));
        }
    }

    #[test]
    fn credential_rules() {
        for bad in [
            &b""[..],
            b"\n",
            b"a b",
            b"a\r\nx-evil: 1",
            b"a\x00",
            b"a\"b",
            b"a'b",
            b"a\\b",
            "\u{e9}".as_bytes(),
            &[b'a'; KEY_MAX + 1],
        ] {
            assert_eq!(
                Credential::new(bad).err(),
                Some(Error::Invalid("credential")),
                "{bad:?}"
            );
        }
        let k = Credential::new(format!("{KEY} \n").as_bytes()).unwrap();
        assert_eq!(format!("{k:?}"), "Credential([redacted])");
        assert_eq!(
            k.redact(&format!("a {KEY}{KEY} b")),
            "a [redacted][redacted] b"
        );
        assert_eq!(k.redact("nothing"), "nothing");
        assert!(Credential::new(&[b'a'; KEY_MAX]).is_ok());
    }

    #[test]
    fn bridge_root_and_request() {
        assert_eq!(
            bridge::root(b"3082aBff\r\n"),
            Ok(vec![0x30, 0x82, 0xab, 0xff])
        );
        let long = "00".repeat(bridge::CA_MAX);
        assert_eq!(
            bridge::root(long.as_bytes()).map(|r| r.len()),
            Ok(bridge::CA_MAX)
        );
        for bad in [
            &b""[..],
            b" \n",
            b"308",
            b"30 82",
            b"3g",
            b"+1",
            b"\n3082",
            format!("{long}00").as_bytes(),
        ] {
            assert_eq!(
                bridge::root(bad),
                Err(Error::Invalid("bridge root")),
                "{bad:?}"
            );
        }
        let token = "0123456789abcdef".repeat(4);
        let key = Credential::new(token.as_bytes()).unwrap();
        let msgs = [Message {
            role: Role::User,
            text: "hi",
        }];
        let req = Request {
            model: "claude-opus-5-5",
            system: None,
            messages: &msgs,
            max_tokens: 64,
        };
        let r = String::from_utf8(request(&req, bridge::NAME, &key).unwrap()).unwrap();
        assert!(r.starts_with(&format!(
            "POST /v1/messages HTTP/1.1\r\nHost: claude-bridge.internal\r\nx-api-key: {token}\r\n"
        )));
    }

    #[test]
    fn stream_at_every_split() {
        let bytes = good_response(7);
        for step in [1, 2, 3, 5, 13, 64, bytes.len()] {
            let (text, end, err) = run(&bytes, step, true);
            assert_eq!(
                (text.as_str(), end.as_deref(), err),
                (GOOD_TEXT, Some("end_turn"), None),
                "step {step}"
            );
        }
        // Content-Length and read-to-close framing, and CRLF event lines.
        let body = good_events().replace('\n', "\r\n");
        let len = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(run(len.as_bytes(), 9, true).0, GOOD_TEXT);
        let close = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{body}");
        assert_eq!(
            run(close.as_bytes(), 9, true),
            (GOOD_TEXT.to_string(), Some("end_turn".to_string()), None)
        );
    }

    #[test]
    fn data_lines_join_and_comments() {
        let body = ": comment\nid: 1\nretry: 5\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\ndata: \"delta\":{\"type\":\"text_delta\",\"text\":\"a\"}}\n\n\
                    data:{\"type\":\"message_stop\"}\n\n";
        let r = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{body}");
        assert_eq!(
            run(r.as_bytes(), 4, true),
            ("a".to_string(), Some(String::new()), None)
        );
    }

    #[test]
    fn disconnects() {
        let bytes = good_response(4096); // one chunk, so the event names stay whole
        // Cut anywhere before message_stop's line: the text so far, then Disconnected.
        let stop = find_sub(&bytes, b"message_stop").unwrap();
        for cut in [0, 10, stream_head().len(), stop - 20, stop] {
            let (text, end, err) = run(&bytes[..cut], 3, true);
            assert_eq!((end, err), (None, Some(Error::Disconnected)), "cut {cut}");
            assert!(GOOD_TEXT.starts_with(&text));
        }
        // A chunked body that ends with its last chunk but without message_stop.
        let events =
            sse(&[r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"x"}}"#]);
        let r = [stream_head(), &chunked(events.as_bytes(), 5)].concat();
        assert_eq!(
            run(&r, 4, false),
            ("x".to_string(), None, Some(Error::Disconnected))
        );
    }

    fn find_sub(h: &[u8], n: &[u8]) -> Option<usize> {
        h.windows(n.len()).position(|w| w == n)
    }

    #[test]
    fn refusals() {
        let body = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"},"request_id":"req_2"}"#;
        let want = Error::Refused {
            status: 401,
            kind: "authentication_error".into(),
            message: "invalid x-api-key".into(),
        };
        let len = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(run(len.as_bytes(), 5, false).2, Some(want.clone()));
        let ch = [
            &b"HTTP/1.1 401 x\r\nTransfer-Encoding: chunked\r\n\r\n"[..],
            &chunked(body.as_bytes(), 10),
        ]
        .concat();
        assert_eq!(run(&ch, 5, false).2, Some(want.clone()));
        let close = format!("HTTP/1.1 401 x\r\n\r\n{body}");
        assert_eq!(run(close.as_bytes(), 5, true).2, Some(want));
        // An overloaded service, and a body that is not the error object.
        let o = r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        let r = format!("HTTP/1.1 529 x\r\ncontent-length: {}\r\n\r\n{o}", o.len());
        assert!(
            matches!(run(r.as_bytes(), 64, false).2, Some(Error::Refused { status: 529, kind, .. }) if kind == "overloaded_error")
        );
        let r = "HTTP/1.1 502 Bad Gateway\r\ncontent-length: 4\r\n\r\n<h1>";
        assert_eq!(
            run(r.as_bytes(), 64, false).2,
            Some(Error::Refused {
                status: 502,
                kind: String::new(),
                message: String::new()
            })
        );
        let r = "HTTP/1.1 500 x\r\ncontent-length: 0\r\n\r\n";
        assert!(matches!(
            run(r.as_bytes(), 64, false).2,
            Some(Error::Refused { status: 500, .. })
        ));
    }

    #[test]
    fn error_in_stream() {
        let events = sse(&[
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"pa"}}"#,
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            r#"{"type":"message_stop"}"#,
        ]);
        let r = [stream_head(), &chunked(events.as_bytes(), 11)].concat();
        let (text, end, err) = run(&r, 6, true);
        assert_eq!((text.as_str(), end), ("pa", None));
        assert_eq!(
            err,
            Some(Error::Failed {
                kind: "overloaded_error".into(),
                message: "Overloaded".into()
            })
        );
        // The error is final.
        let mut resp = Response::new();
        assert!(resp.feed(&r).is_err());
        assert!(resp.feed(b"more").is_err());
        assert!(resp.finish().is_err());
    }

    #[test]
    fn protocol_errors() {
        let ev = |d: &str| {
            format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {d}\n\n")
        };
        let cases: Vec<(String, Error)> = vec![
            ("HTTP/2 200\r\n\r\n".into(), Error::Protocol("status line")),
            (
                "HTTP/1.1 20 OK\r\n\r\n".into(),
                Error::Protocol("status line"),
            ),
            (
                "HTTP/1.1 2000 OK\r\n\r\n".into(),
                Error::Protocol("status line"),
            ),
            (
                "HTTP/1.1 100 Continue\r\n\r\n".into(),
                Error::Protocol("interim status"),
            ),
            (
                "HTTP/1.1 200 OK\r\nbad header\r\n\r\n".into(),
                Error::Protocol("header"),
            ),
            (
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\r\n".into(),
                Error::Protocol("content-type"),
            ),
            (
                "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip\r\n\r\n".into(),
                Error::Protocol("transfer-encoding"),
            ),
            (
                "HTTP/1.1 400 x\r\ncontent-length: 1\r\ncontent-length: 2\r\n\r\n".into(),
                Error::Protocol("content-length"),
            ),
            (
                "HTTP/1.1 400 x\r\ncontent-length: -1\r\n\r\n".into(),
                Error::Protocol("content-length"),
            ),
            (ev("{not json}"), Error::Protocol("event json")),
            (ev("{\"no\":1}"), Error::Protocol("event type")),
            (
                ev(r#"{"type":"content_block_delta","delta":{"type":"text_delta"}}"#),
                Error::Protocol("text_delta"),
            ),
            (
                ev(r#"{"type":"x","s":"\ud800"}"#),
                Error::Protocol("event json"),
            ),
            (
                ev(r#"{"type":"x","s":"\udc00"}"#),
                Error::Protocol("event json"),
            ),
            (
                ev("{\"type\":\"x\",\"s\":\"\t\"}"),
                Error::Protocol("event json"),
            ),
            (ev(r#"{"type":"x"} x"#), Error::Protocol("event json")),
            (ev(r#"{"type":"x","n":01}"#), Error::Protocol("event json")),
            (ev(r#"{"type":"x","n":1.}"#), Error::Protocol("event json")),
            (
                format!("{}zz\r\n", core::str::from_utf8(stream_head()).unwrap()),
                Error::Protocol("chunk size"),
            ),
            (
                format!(
                    "{}123456789\r\n",
                    core::str::from_utf8(stream_head()).unwrap()
                ),
                Error::Protocol("chunk size"),
            ),
            (
                format!(
                    "{}1\r\naXY\r\n",
                    core::str::from_utf8(stream_head()).unwrap()
                ),
                Error::Protocol("chunk end"),
            ),
        ];
        for (bytes, want) in cases {
            assert_eq!(run(bytes.as_bytes(), 3, false).2, Some(want), "{bytes:?}");
        }
        let deep = format!("{}{}", "[".repeat(40), "]".repeat(40));
        assert!(json::parse(deep.as_bytes()).is_none());
        let ok = format!("{}{}", "[".repeat(20), "]".repeat(20));
        assert!(json::parse(ok.as_bytes()).is_some());
    }

    #[test]
    fn bounds() {
        let head = format!("HTTP/1.1 200 OK\r\nx: {}\r\n\r\n", "a".repeat(HEAD_MAX));
        assert_eq!(run(head.as_bytes(), 4096, false).2, Some(Error::TooLarge));
        assert_eq!(
            run(&vec![b'a'; HEAD_MAX + 100], 1000, false).2,
            Some(Error::TooLarge)
        );
        let line = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: {}",
            "a".repeat(LINE_MAX)
        );
        assert_eq!(
            run(line.as_bytes(), 1 << 16, false).2,
            Some(Error::TooLarge)
        );
        // An error body past its bound still reports its status.
        let err = format!("HTTP/1.1 502 x\r\n\r\n{}", "a".repeat(ERROR_MAX + 5000));
        assert_eq!(
            run(err.as_bytes(), 1 << 12, true).2,
            Some(Error::Refused {
                status: 502,
                kind: String::new(),
                message: String::new()
            })
        );
        // Many small values in one event.
        let many = format!("{{\"type\":\"x\",\"a\":[{}0]}}", "0,".repeat(5000));
        assert!(json::parse(many.as_bytes()).is_none());
        let few = format!("{{\"type\":\"x\",\"a\":[{}0]}}", "0,".repeat(4000));
        assert!(json::parse(few.as_bytes()).is_some());
        let chunk_line = format!(
            "{}{}",
            core::str::from_utf8(stream_head()).unwrap(),
            "1".repeat(2000)
        );
        assert_eq!(
            run(chunk_line.as_bytes(), 100, false).2,
            Some(Error::TooLarge)
        );
    }

    #[test]
    fn stop_reasons() {
        assert_eq!(finished("end_turn"), Ok(()));
        assert_eq!(finished("stop_sequence"), Ok(()));
        for r in ["max_tokens", "refusal", "pause_turn", "tool_use", ""] {
            assert_eq!(finished(r), Err(Error::Stopped(r.into())), "{r}");
        }
        // A refusal streams like any reply; only its stop reason tells it apart.
        let events = sse(&[
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"@tool li"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
            r#"{"type":"message_stop"}"#,
        ]);
        let r = [stream_head(), &chunked(events.as_bytes(), 8)].concat();
        let (text, end, err) = run(&r, 5, true);
        assert_eq!((text.as_str(), err), ("@tool li", None));
        assert_eq!(
            finished(&end.unwrap()),
            Err(Error::Stopped("max_tokens".into()))
        );
    }

    #[test]
    fn bytes_after_the_end_are_ignored() {
        let mut bytes = good_response(50);
        bytes.extend_from_slice(b"garbage that is not a chunk");
        assert_eq!(
            run(&bytes, 7, true),
            (GOOD_TEXT.to_string(), Some("end_turn".to_string()), None)
        );
    }

    /// Mutated and random responses never panic, and any error is final.
    #[test]
    fn mutation() {
        let base = good_response(9);
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for i in 0..4000 {
            let mut b = if i % 4 == 0 {
                (0..(rnd() % 600) as usize).map(|_| rnd() as u8).collect()
            } else {
                base.clone()
            };
            for _ in 0..1 + rnd() % 6 {
                if b.is_empty() {
                    break;
                }
                let at = (rnd() % b.len() as u64) as usize;
                match rnd() % 4 {
                    0 => b[at] = rnd() as u8,
                    1 => b[at] = b"\r\n\":{}[]\\0123456789abcdef"[(rnd() % 24) as usize],
                    2 => drop(b.remove(at)),
                    _ => b.insert(at, rnd() as u8),
                }
            }
            let step = 1 + (rnd() % 40) as usize;
            let mut r = Response::new();
            let mut failed = None;
            for part in b.chunks(step) {
                if let Err(e) = r.feed(part) {
                    failed = Some(e);
                    break;
                }
            }
            let fin = r.finish();
            if let Some(e) = failed {
                assert_eq!(fin, Err(e));
            }
            while r.next().is_some() {}
        }
    }
}
