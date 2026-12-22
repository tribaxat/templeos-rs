//! ChatGPT plan access (D34). The panel only selects a registration. Agent
//! owns the PKCE verifier, exchanges the authorization code and holds both
//! credentials. Only a signed, consented login can create a Session.
#[allow(
    dead_code,
    reason = "The panel also consumes the shared account format"
)]
mod account;
mod oauth;
mod response;
mod wire;

use super::{Input, model_name_ok, now, say};
use crate::{
    agent::{Msg, Work},
    model, tos,
};
use account::Accounts;
#[cfg(ad24_plan_build)]
pub(super) use account::DEFAULT_MODEL;
pub(super) use account::digest;
use alloc::{format, string::String};
use core::{
    cell::{Cell, RefCell},
    net::Ipv4Addr,
};
use oauth::{field, form, json, number};
use tls::rustls;
use wire::{Bytes, Check, Endpoint, Reply};

type Result<T> = core::result::Result<T, &'static str>;
pub const LIVE: bool = !cfg!(any(agent_test_root, session_test_ca, siwc_fixture));
#[cfg(ad24_routes)]
const _: () = assert!(LIVE != cfg!(ad24_build_fixture));
#[cfg(ad24_routes)]
pub(super) fn lifecycle(event: &str) {
    tos::debug(format!("ad24 {} {event}", env!("AD24_ATTEMPT")).as_bytes());
}
const TOKEN: &str = "/api/accounts/oauth/token";
const REVOKE: &str = "/api/accounts/oauth/revoke";
const CANCEL: &str = "Sign-in cancelled";
pub const UNKNOWN: &str = "Sign-out unconfirmed. Disconnect in ChatGPT settings.";
#[cfg(ad24_plan_session)]
pub(super) use response::EXHAUSTED;
/// The refresh request may have rotated the grant, or its reply was unusable.
#[cfg(ad24_plan_session)]
pub(super) const RENEWAL: &str = "ChatGPT session refresh failed";
const INVALID: &str = "Invalid ChatGPT account";
const FIXTURE_IP: [u8; 4] = [10, 0, 2, 4];
const FIXTURE_PORT: u16 = 8244;

// FC | generation (LE) | slot | 16-byte public certificate pin |
// 64-byte registration snapshot digest | model. Never an API key.
pub struct Login {
    pub generation: u64,
    slot: usize,
    pin: [u8; 16],
    version: String,
    model: String,
}

impl Login {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 91 || bytes[0] != 0xfc || !model_name_ok(&bytes[90..]) {
            return None;
        }
        let generation = u64::from_le_bytes(bytes[1..9].try_into().ok()?);
        let slot = usize::from(bytes[9]);
        if generation == 0
            || slot >= account::MAX
            || !bytes[26..90].iter().all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        Some(Self {
            generation,
            slot,
            pin: bytes[10..26].try_into().ok()?,
            version: super::text(&bytes[26..90]).into(),
            model: super::text(&bytes[90..]).into(),
        })
    }
}

struct Deadline<'a> {
    at: u64,
    input: RefCell<Option<&'a mut Input>>,
    stopped: Cell<bool>,
}

impl<'a> Deadline<'a> {
    fn new(input: &'a mut Input, secs: u64) -> Self {
        Self {
            at: input.session_end.min(now().saturating_add(secs)),
            input: RefCell::new(Some(input)),
            stopped: Cell::new(false),
        }
    }
    // A token already in flight may rotate the only revocable grant.
    // Finish reading it, then check for cancellation before any use.
    fn cleanup() -> Self {
        Self {
            at: now().saturating_add(45),
            input: RefCell::new(None),
            stopped: Cell::new(false),
        }
    }
}

impl Check for Deadline<'_> {
    fn ok(&self) -> Result<()> {
        if self.stopped.get() || self.input.borrow_mut().as_mut().is_some_and(|i| i.cancel()) {
            self.stopped.set(true);
            return Err(CANCEL);
        }
        if now() >= self.at {
            return Err("ChatGPT deadline passed");
        }
        Ok(())
    }
}

fn good(r: Reply) -> Result<oauth::Json> {
    if r.status != 200 {
        return Err("Sign-in refused. Try again from the account page.");
    }
    json(&r.body.0)
}

fn address(data: &model::json::Value, name: &str) -> Result<[u8; 4]> {
    // Only the dedicated Author build uses the isolated host's fixed TCP
    // forwards. Callback address hints cannot select its network peer.
    if cfg!(ad24_routes) {
        return match name {
            "auth_ip" => Ok([10, 0, 2, 5]),
            "api_ip" => Ok([10, 0, 2, 6]),
            _ => Err("Unknown plan endpoint"),
        };
    }
    if !LIVE {
        return Ok(FIXTURE_IP);
    }
    let ip = field(data, name)?
        .parse::<Ipv4Addr>()
        .map_err(|_| "Provider DNS failed")?;
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_private()
        || ip.is_link_local()
    {
        return Err("Provider DNS failed");
    }
    Ok(ip.octets())
}

// Only the selected public audience can receive a live bearer. The helper's
// rooted certificate never authenticates either OpenAI hostname.
struct Services {
    auth: Endpoint,
    api: Endpoint,
}

impl Services {
    fn from_callback(
        callback: &model::json::Value,
        local: alloc::sync::Arc<rustls::ClientConfig>,
    ) -> Result<Self> {
        let config = if LIVE {
            tls::config(tls::mozilla_roots(), tos::clock_time)
                .map_err(|_| "Check clock and entropy")?
        } else {
            local
        };
        let port = if LIVE || cfg!(ad24_routes) { 443 } else { FIXTURE_PORT };
        Ok(Self {
            auth: Endpoint {
                host: if LIVE {
                    "auth.openai.com"
                } else {
                    "auth.eve.test"
                },
                ip: address(callback, "auth_ip")?,
                port,
                config: config.clone(),
            },
            api: Endpoint {
                host: if LIVE {
                    model::openai::HOST
                } else {
                    "api.eve.test"
                },
                ip: address(callback, "api_ip")?,
                port,
                config,
            },
        })
    }

    fn discovery(&self, check: &dyn Check) -> Result<()> {
        let doc =
            good(
                self.auth
                    .request("/.well-known/openid-configuration", b"", None, check)?,
            )?;
        for (key, suffix) in [
            ("issuer", ""),
            ("authorization_endpoint", "/api/accounts/authorize"),
            ("token_endpoint", TOKEN),
            ("jwks_uri", "/.well-known/jwks.json"),
            ("revocation_endpoint", REVOKE),
        ] {
            if field(&doc.0, key)? != format!("{}{suffix}", oauth::ISSUER) {
                return Err("Unexpected issuer configuration");
            }
        }
        Ok(())
    }

    fn grant(&self, body: Bytes) -> Result<(oauth::Json, Bytes)> {
        let reply = self
            .auth
            .request(TOKEN, &body.0, None, &Deadline::cleanup())
            .map_err(|_| UNKNOWN)?;
        let token = good(reply).map_err(|_| UNKNOWN)?;
        let refresh = oauth::token(&token.0, "refresh_token").map_err(|_| UNKNOWN)?;
        Ok((token, refresh))
    }
}

pub struct Revocation {
    auth: Endpoint,
    client: String,
    refresh: Bytes,
    // A cut response can lose the issuer's replacement token. A successful
    // revoke of the old one cannot confirm revocation of its replacement.
    rotation_pending: bool,
}
impl Revocation {
    pub fn finish(self, handle: u64) -> Result<()> {
        #[cfg(ad24_routes)]
        lifecycle("cleanup");
        let result = self.revoke(handle);
        #[cfg(ad24_routes)]
        lifecycle(if result.is_ok() { "revoked" } else { "unconfirmed" });
        result
    }

    fn revoke(self, handle: u64) -> Result<()> {
        let revoke = form(&[
            ("client_id", &self.client),
            ("token_type_hint", "refresh_token"),
            ("token", self.refresh.text()?),
        ]);
        for attempt in 0..2 {
            if attempt > 0 {
                // Do not consume any commands while backing off.
                if tos::wait_timeout(&[handle], 1000) != 1 {
                    return Err(UNKNOWN);
                }
            }
            match self
                .auth
                .request(REVOKE, &revoke.0, None, &Deadline::cleanup())
            {
                Ok(r) if r.status == 200 && r.body.0.is_empty() && !self.rotation_pending => {
                    return Ok(());
                }
                Ok(r) if r.status < 500 => break,
                _ => {}
            }
        }
        Err(UNKNOWN)
    }
}

pub struct Session {
    api: Endpoint,
    access: Bytes,
    renew: Revocation,
    expires: u64,
    pub label: String,
    pub model: String,
    pub invalid: bool,
    // One 401 forces a refresh. A second in a row ends the session.
    #[cfg(ad24_plan_session)]
    denied: bool,
    #[cfg(siwc_smoke)]
    sent: u8,
}

pub fn sign_in(req: Login, input: &mut Input) -> Result<Session> {
    #[cfg(ad24_routes)]
    {
        use core::sync::atomic::{AtomicBool, Ordering};
        static USED: AtomicBool = AtomicBool::new(false);
        if USED.swap(true, Ordering::Relaxed) {
            return Err("Attempt ended");
        }
        lifecycle("start");
    }
    let result = login(req, input);
    #[cfg(ad24_routes)]
    lifecycle(if result.is_ok() { "ready" } else { "failed" });
    result
}

fn login(req: Login, input: &mut Input) -> Result<Session> {
    if cfg!(any(agent_test_root, session_test_ca)) {
        return Err("No sign-in in provider fixtures");
    }
    let mut accounts = Accounts::load()?;
    if accounts.version() != req.version {
        return Err("Account list changed. Reopen accounts.");
    }
    accounts.ensure_host()?;
    let previous = accounts.version();
    let registered = accounts.client(req.slot);
    let attempt = oauth::Attempt::new(account::REDIRECT)?;
    let body = attempt.start(&accounts.host, registered)?;
    let tag = digest(&[&body.0]);
    #[cfg(siwc_smoke)]
    tos::debug(format!("siwc fingerprint {tag}").as_bytes());
    let h = input.h;
    let check = Deadline::new(input, 600);
    check.ok()?;
    say(&format!(
        "native chatgpt {} browser {}",
        req.generation,
        &tag[..8]
    ));
    let (ip, port) = if cfg!(ad24_routes) {
        ([10, 0, 2, 4], account::PORT)
    } else if LIVE {
        ([10, 0, 2, 2], account::PORT)
    } else {
        (FIXTURE_IP, FIXTURE_PORT)
    };
    let result = wire::callback(ip, port, &req.pin, &body, &check);
    check.ok()?;
    let (reply, local) = result?;
    let cb = good(reply)?;
    let (client, nonce, exchange) = attempt.exchange(&cb.0, registered)?;
    let services = Services::from_callback(&cb.0, local)?;
    drop(cb);
    say(&format!("native chatgpt {} checking", req.generation));
    let check = Deadline::new(check.input.into_inner().ok_or(CANCEL)?, 180);
    check.ok()?;
    #[cfg(ad24_routes)]
    lifecycle("discovery");
    services.discovery(&check)?;
    check.ok()?;
    let issued = now();
    #[cfg(ad24_routes)]
    lifecycle("grant");
    let (token, refresh) = services.grant(exchange)?;
    let renew = Revocation {
        auth: services.auth,
        client,
        refresh,
        rotation_pending: false,
    };
    let verified = (|| {
        check.ok()?;
        #[cfg(ad24_routes)]
        lifecycle("keys");
        let keys = good(
            renew
                .auth
                .request("/.well-known/jwks.json", b"", None, &check)?,
        )?;
        let sub = oauth::identity(
            field(&token.0, "id_token")?,
            &keys.0,
            &renew.client,
            nonce.text()?,
            now(),
            &renew.auth.config,
        )?;
        let access = oauth::plan(&token.0)?;
        let expires = issued.saturating_add(number(&token.0, "expires_in")?);
        if now() >= expires {
            return Err("Expired access. Sign in again.");
        }
        check.ok()?;
        accounts.bind(req.slot, &renew.client, &sub.0, req.pin)?;
        if accounts.version() != previous {
            accounts.save(&previous)?;
            #[cfg(ad24_routes)]
            lifecycle("registered");
        }
        check.ok()?;
        Ok((access, expires))
    })();
    drop(token);
    let (access, expires) = match verified {
        Ok(x) => x,
        Err(reason) => {
            renew.finish(h)?;
            return Err(reason);
        }
    };
    Ok(Session {
        api: services.api,
        access,
        renew,
        expires,
        invalid: false,
        #[cfg(ad24_plan_session)]
        denied: false,
        label: format!("{}-{}", req.slot + 1, accounts.label(req.slot)),
        model: req.model,
        #[cfg(siwc_smoke)]
        sent: 0,
    })
}

impl Session {
    pub fn retire(self) -> Revocation {
        self.renew
    }

    fn refresh(&mut self) -> Result<()> {
        // The project deadline is normally shorter than a ChatGPT access
        // token. For shorter grants only one thread owns and rotates the pair.
        let form = form(&[
            ("client_id", &self.renew.client),
            ("grant_type", "refresh_token"),
            ("refresh_token", self.renew.refresh.text()?),
            ("resource", oauth::RESOURCE),
        ]);
        let issued = now();
        self.renew.rotation_pending = true;
        let reply = self
            .renew
            .auth
            .request(TOKEN, &form.0, None, &Deadline::cleanup());
        // These end before the form is sent, so the old grant is still current.
        #[cfg(ad24_plan_session)]
        if matches!(
            reply,
            Err("TCP unavailable" | "Certificate rejected" | "TLS connection failed")
        ) {
            self.renew.rotation_pending = false;
        }
        let token = good(reply?)?;
        self.renew.refresh = oauth::token(&token.0, "refresh_token")?;
        self.renew.rotation_pending = false;
        self.access = oauth::plan(&token.0)?;
        self.expires = issued.saturating_add(number(&token.0, "expires_in")?);
        if self.expires <= now() {
            return Err(INVALID);
        }
        Ok(())
    }

    fn request(
        &mut self,
        work: &Work,
        system: &str,
        check: &Deadline<'_>,
    ) -> Result<(String, Option<String>)> {
        if cfg!(ad24_routes) && !cfg!(ad24_plan_build) {
            return Err("AD24 sign-in only");
        }
        #[cfg(all(ad24_plan_build, not(ad24_plan_session)))]
        {
            use core::sync::atomic::{AtomicBool, Ordering};
            static SENT: AtomicBool = AtomicBool::new(false);
            if SENT.swap(true, Ordering::Relaxed) || self.expires <= check.at {
                return Err("AD24 request unavailable");
            }
        }
        check.ok()?;
        #[cfg(siwc_smoke)]
        if self.sent >= 2 {
            return Err("Live test turn bound reached");
        }
        if self.expires <= check.at {
            self.invalid = true;
            #[cfg(ad24_plan_session)]
            {
                lifecycle("renew");
                if let Err(reason) = self.refresh() {
                    // Retry only what never reached the token endpoint.
                    if matches!(
                        reason,
                        "TCP unavailable" | "Certificate rejected" | "TLS connection failed"
                    ) {
                        self.invalid = false;
                        return Err(reason);
                    }
                    return Err(RENEWAL);
                }
                lifecycle("renewed");
            }
            #[cfg(not(ad24_plan_session))]
            self.refresh()?;
            self.invalid = false;
        }
        check.ok()?;
        // Another model from the account page can lack this effort setting.
        let effort = (self.model == account::DEFAULT_MODEL).then_some(account::EFFORT);
        let body = response::request(&self.model, effort, work, system)?;
        check.ok()?;
        #[cfg(siwc_smoke)]
        {
            self.sent += 1;
        }
        #[cfg(ad24_plan_build)]
        lifecycle("source");
        let reply =
            self.api
                .request("/v1/responses", body.as_bytes(), Some(&self.access), check)?;
        if matches!(reply.status, 401 | 403) {
            self.invalid = true;
        }
        #[cfg(ad24_plan_session)]
        {
            let denied = reply.status == 401;
            if denied && !self.denied {
                self.invalid = false;
                self.expires = 0;
            }
            self.denied = denied;
        }
        let (text, id) = response::completed(&reply, true)?;
        if id.as_ref().is_some_and(|call| {
            work.msgs
                .iter()
                .any(|m| matches!(m,Msg::Responses{id,..} if call==id))
        }) {
            return Err("Repeated workspace call");
        }
        for token in [&self.access, &self.renew.refresh] {
            let s = token.text()?;
            if text.contains(s) || id.as_ref().is_some_and(|v| v.contains(s)) {
                return Err("Credential in response");
            }
        }
        #[cfg(siwc_smoke)]
        if id.is_some()
            && (self.sent != 1
                || !matches!(crate::agent::responses_parts(&text), Some((_, "list"))))
        {
            return Err("The live check only allows one list");
        }
        check.ok()?;
        Ok((text, id))
    }

    pub fn exchange(
        &mut self,
        work: &Work,
        system: &str,
        input: &mut Input,
        secs: u64,
    ) -> core::result::Result<(String, Option<String>), model::Error> {
        let check = Deadline::new(input, secs);
        let r = self.request(work, system, &check);
        if check.stopped.get() {
            return Err(model::Error::Cancelled);
        }
        r.map_err(model::Error::Protocol)
    }
}
