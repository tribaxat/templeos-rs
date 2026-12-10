//! The real-service smoke test of the AD14 model adapter (#56, docs/AD14-Model.md): one
//! streamed request to Anthropic's Messages API through `klib::model` and this crate's TLS
//! client, trusting Mozilla's roots, on the host. It is ignored by default because it needs the
//! network and a credential, which it reads at run time and never writes anywhere:
//!
//!   TOS_MODEL_KEY_FILE=<a file outside the repository> cargo test -p tls --test model_live -- --ignored
//!
//! `ANTHROPIC_API_KEY` is read when `TOS_MODEL_KEY_FILE` is unset. Every line it prints passes
//! through `Credential::redact`. The guest runs the same adapter source against the fixture
//! server (`tools/scripts/test_ad14_model.py`).
extern crate alloc;

#[path = "../../klib/src/model.rs"]
#[allow(dead_code)]
mod model;

use model::{Credential, Error, Event, Message, Request, Role, anthropic};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Tcp(TcpStream);

impl tls::Transport for Tcp {
    fn send(&mut self, data: &[u8]) -> Result<(), tls::Error> {
        self.0.write_all(data).map_err(|_| tls::Error::Io)
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, tls::Error> {
        self.0.read(buf).map_err(|_| tls::Error::Io)
    }
}

fn clock() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// The credential from `TOS_MODEL_KEY_FILE` (refused inside this repository) or
/// `ANTHROPIC_API_KEY`.
fn credential() -> Credential {
    let bytes = match std::env::var_os("TOS_MODEL_KEY_FILE") {
        Some(path) => {
            let path =
                std::fs::canonicalize(&path).expect("TOS_MODEL_KEY_FILE does not name a file");
            let repo = std::fs::canonicalize(concat!(env!("CARGO_MANIFEST_DIR"), "/..")).unwrap();
            assert!(
                !path.starts_with(&repo),
                "the credential file must lie outside the repository"
            );
            std::fs::read(&path).expect("cannot read TOS_MODEL_KEY_FILE")
        }
        None => std::env::var("ANTHROPIC_API_KEY")
            .expect("set TOS_MODEL_KEY_FILE or ANTHROPIC_API_KEY")
            .into_bytes(),
    };
    let mut bytes = bytes;
    let key = Credential::new(&bytes);
    model::wipe(&mut bytes);
    key.unwrap_or_else(|_| panic!("the credential is not printable ASCII"))
}

#[test]
#[ignore = "needs the network and a credential; see the file's header"]
fn real_service_streams_a_reply() {
    let key = credential();
    let msgs = [Message {
        role: Role::User,
        text: "Reply with the single word: pong",
    }];
    let req = Request {
        model: "claude-opus-5-5",
        system: None,
        messages: &msgs,
        max_tokens: 1024,
    };
    let mut bytes = anthropic::request(&req, anthropic::HOST, &key).unwrap();
    let tcp = TcpStream::connect((anthropic::HOST, 443)).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(120)))
        .unwrap();
    let cfg = tls::config(tls::mozilla_roots(), clock).expect("tls config");
    let mut c = tls::Client::connect(cfg, anthropic::HOST, Tcp(tcp)).expect("handshake");
    c.write(&bytes).expect("send");
    model::wipe(&mut bytes); // it holds the key's header line
    let mut resp = anthropic::Response::new();
    let (mut text, mut end) = (String::new(), None);
    let result = loop {
        let r = match c.read() {
            Ok(Some(part)) => resp.feed(&part),
            Ok(None) => resp.finish(),
            Err(tls::Error::Truncated) => Err(Error::Disconnected),
            Err(e) => Err(Error::Transport(format!("{e:?}"))),
        };
        while let Some(ev) = resp.next() {
            match ev {
                Event::Text(t) => text.push_str(&t),
                Event::End(s) => end = Some(s),
            }
        }
        if r.is_err() || resp.done() {
            break r;
        }
    };
    println!(
        "status {} stop {end:?} text {:?}",
        resp.status(),
        key.redact(&text)
    );
    if let Err(e) = &result {
        panic!("{}", key.redact(&format!("{e:?}")));
    }
    assert_eq!(resp.status(), 200);
    assert_eq!(end.as_deref(), Some("end_turn"));
    assert!(
        text.to_ascii_lowercase().contains("pong"),
        "{}",
        key.redact(&text)
    );
}
