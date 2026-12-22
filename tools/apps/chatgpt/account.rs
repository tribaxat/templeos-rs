//! Public registration metadata. No access, refresh or ID token is serialized.
//! One independently identified ChatGPT registration per numbered slot.
use alloc::{format, string::String};
use core::fmt::Write as _;

pub const MAX: usize = 4;
pub const CODE: usize = 32;
/// The user's choice for the ChatGPT plan (D40), always sent with its effort.
pub const DEFAULT_MODEL: &str = "gpt-6.3-astra";
pub const EFFORT: &str = "medium";
pub const PORT: u16 = 47823;
pub const REDIRECT: u16 = 47824;
const FILE: &[u8] = b"ChatGPT.ID";
const BAD: &str = "Invalid ChatGPT.ID. Restore the account record.";
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Default, PartialEq)]
pub struct Accounts {
    pub host: String,
    pub pin: Option<[u8; 16]>,
    slots: [Option<(String, String)>; MAX],
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 * bytes.len());
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn decode(code: &[u8]) -> Option<[u8; 16]> {
    if code.len() != CODE || !code.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; 16];
    for (dst, pair) in out.iter_mut().zip(code.chunks_exact(2)) {
        *dst = u8::from_str_radix(core::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

pub fn digest(parts: &[&[u8]]) -> String {
    let mut h = tls::sha256();
    for bytes in parts {
        h.update(bytes);
    }
    hex(h.finish().as_ref())
}

fn uuid(mut id: [u8; 16]) -> String {
    id[6] = (id[6] & 15) | 0x40;
    id[8] = (id[8] & 63) | 0x80;
    let h = hex(&id);
    format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

impl Accounts {
    fn parse(data: &[u8]) -> Result<Self> {
        let mut lines = core::str::from_utf8(data).map_err(|_| BAD)?.lines();
        if lines.next() != Some("eve-chatgpt 1") {
            return Err(BAD);
        }
        let host = lines.next().ok_or(BAD)?;
        let compact = host.strip_prefix("urn:uuid:").ok_or(BAD)?.replace('-', "");
        if uuid(decode(compact.as_bytes()).ok_or(BAD)?) != host {
            return Err(BAD);
        }
        let pin = match lines.next() {
            Some("-") => None,
            Some(p) => Some(decode(p.as_bytes()).ok_or(BAD)?),
            None => return Err(BAD),
        };
        let mut result = Self {
            host: host.into(),
            pin,
            ..Self::default()
        };
        for line in lines {
            let mut items = line.split(' ');
            let (Some(num), Some(client), Some(tag), None) =
                (items.next(), items.next(), items.next(), items.next())
            else {
                return Err(BAD);
            };
            let slot = num.parse::<usize>().map_err(|_| BAD)?;
            if slot >= MAX
                || result.slots[slot].is_some()
                || client.is_empty()
                || client.len() > 256
                || client == "dynamic_agent_client"
                || !client
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                || result.slots.iter().flatten().any(|(c, _)| c == client)
                || tag.len() != 64
                || !tag.as_bytes().iter().all(u8::is_ascii_hexdigit)
            {
                return Err(BAD);
            }
            result.slots[slot] = Some((client.into(), tag.into()));
        }
        Ok(result)
    }

    fn encode(&self) -> String {
        let pin = self.pin.map(|p| hex(&p)).unwrap_or_else(|| "-".into());
        let mut out = format!("eve-chatgpt 1\n{}\n{pin}\n", self.host);
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some((id, tag)) = slot {
                let _ = writeln!(out, "{i} {id} {tag}");
            }
        }
        out
    }

    pub fn label(&self, i: usize) -> &str {
        self.slots
            .get(i)
            .and_then(Option::as_ref)
            .map_or("New account", |(_, tag)| &tag[..8])
    }

    pub fn client(&self, i: usize) -> Option<&str> {
        self.slots.get(i)?.as_ref().map(|(id, _)| id.as_str())
    }

    pub fn version(&self) -> String {
        digest(&[self.encode().as_bytes()])
    }

    pub fn bind(&mut self, slot: usize, client: &str, sub: &[u8], pin: [u8; 16]) -> Result<()> {
        let tag = digest(&[self.host.as_bytes(), b"\0", client.as_bytes(), b"\0", sub]);
        if self.slots.iter().enumerate().any(|(i, stored)| {
            stored
                .as_ref()
                .is_some_and(|(id, _)| i != slot && id == client)
        }) {
            return Err("Registration already belongs to another slot");
        }
        let target = self.slots.get_mut(slot).ok_or(BAD)?;
        if let Some((existing, identity)) = target {
            if existing != client || *identity != tag {
                return Err("Account mismatch. Choose a different slot.");
            }
        } else {
            *target = Some((client.into(), tag));
        }
        self.pin = Some(pin);
        Ok(())
    }

    #[cfg(not(test))]
    pub fn load() -> Result<Self> {
        use crate::tos;
        match tos::read_file(FILE, 2048) {
            Ok(data) => Self::parse(&data),
            Err(tos::E_NOENT) => Ok(Self::default()),
            Err(_) => Err("Cannot read ChatGPT.ID"),
        }
    }

    #[cfg(not(test))]
    pub fn ensure_host(&mut self) -> Result<()> {
        if self.host.is_empty() {
            let mut id = [0; 16];
            tls::random(&mut id).map_err(|_| "Secure randomness unavailable")?;
            let old = self.version();
            self.host = uuid(id);
            self.save(&old)?;
        }
        Ok(())
    }

    #[cfg(not(test))]
    pub fn save(&self, previous: &str) -> Result<()> {
        if self.host.is_empty() || Self::load()?.version() != previous {
            return Err("Account list changed. Reopen accounts.");
        }
        let record = self.encode();
        if crate::tos::files_write(&[(FILE, record.as_bytes())]) != 1 {
            return Err("Could not save account. Reopen after reboot.");
        }
        Ok(())
    }

    #[cfg(not(test))]
    pub fn forget(&mut self, index: usize) -> Result<()> {
        let version = self.version();
        let mut next = Self::parse(self.encode().as_bytes())?;
        next.slots.get_mut(index).ok_or(BAD)?.take();
        next.save(&version)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn records_bind_subject_and_client_not_email() {
        let mut a = Accounts {
            host: uuid([7; 16]),
            ..Default::default()
        };
        let origin = a.version();
        assert!(a.bind(0, "client_a", b"subject-one", [1; 16]).is_ok());
        assert!(a.bind(1, "client_b", b"subject-one", [1; 16]).is_ok());
        let record = a.encode();
        assert!(!record.contains("subject-one"));
        assert!(a == Accounts::parse(record.as_bytes()).unwrap());
        assert_ne!(origin, a.version());
        assert_ne!(a.label(0), a.label(1));
        assert!(a.bind(0, "client_a", b"subject-two", [2; 16]).is_err());
        assert!(a.bind(2, "client_a", b"subject-one", [2; 16]).is_err());
        assert!(a.bind(0, "other", b"subject-one", [2; 16]).is_err());
        assert_eq!(record, a.encode());
        assert!(a.bind(0, "client_a", b"subject-one", [1; 16]).is_ok());
        for wrong in [
            record.replace("client_b", "client_a"),
            record.replace("1 client", "0 client"),
            record.replace("client_a", "dynamic_agent_client"),
            record.replace("urn:uuid:", "x"),
            record.replace("client_a", "invalid name"),
            record.replace("1 client", "4 client"),
        ] {
            assert!(Accounts::parse(wrong.as_bytes()).is_err());
        }
    }
}
