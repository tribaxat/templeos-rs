use crate::{
    Result,
    oauth::{self, field, form, json},
    tos::*,
    turn,
    wire::{Bytes, Endpoint, Reply},
};
use alloc::{format, vec};
use core::{cell::Cell, net::Ipv4Addr};
use desktop::{
    look::Look,
    ui::{Canvas, Rect},
};
use tls::rustls::{self, pki_types::CertificateDer};

const LIVE: bool = cfg!(siwc_live);
const CLOCK: &str = "Clock unavailable";
const CANCEL: &str = "Sign-in cancelled";
const TOKEN: &str = "/api/accounts/oauth/token";
const REVOKE: &str = "/api/accounts/oauth/revoke";

fn now() -> Result<u64> {
    clock_time().filter(|&n| n >= tls::FLOOR).ok_or(CLOCK)
}

pub struct Check {
    window: u64,
    end: u64,
    stopped: Cell<bool>,
}
impl Check {
    fn new(window: u64, secs: u64) -> Result<Self> {
        Ok(Self {
            window,
            end: now()?.saturating_add(secs),
            stopped: Cell::new(false),
        })
    }
}
impl crate::wire::Check for Check {
    fn ok(&self) -> Result<()> {
        if self.window != 0 {
            while let Some(e) = window_event(self.window).map_err(|_| CANCEL)? {
                if matches!(e, [EV_KEY, 27, ..] | [EV_CLOSE, ..]) {
                    self.stopped.set(true);
                }
            }
        }
        if self.stopped.get() {
            return Err(CANCEL);
        }
        if now()? >= self.end {
            return Err("Attempt expired");
        }
        Ok(())
    }
}

const W: usize = 552;
const H: usize = 338;
const INK: u32 = 0x182F43;
const MUTED: u32 = 0x425B70;
const BLUE: u32 = 0x155BA3;
const OK: u32 = 0x006952;
struct Panel {
    h: u64,
    look: Look,
}
impl Panel {
    fn new() -> Result<Self> {
        let h = window_create(W as u64, H as u64).map_err(|_| "No window")?;
        window_title(h, b"Eve Agent  /  Sign in with ChatGPT");
        Ok(Self {
            h,
            look: Look::new(
                include_bytes!("../../fonts/Sans.TTF"),
                include_bytes!("../../fonts/Mono.TTF"),
            ),
        })
    }

    fn draw(&mut self, step: usize, note: &str) -> Result<()> {
        let mut px = vec![0xf6f9fc; W * H];
        let mut c = Canvas::new(&mut px, W)
            .ok_or("No canvas")?
            .styled(&mut self.look, 1);
        c.fill(Rect::new(0, 0, W as i64, 4), BLUE);
        c.text(24, 21, b"EVE    /    AGENT ACCOUNTS", 36, INK);
        let badge: &[u8] = if LIVE {
            b"Live  /  One reply"
        } else {
            b"Offline simulation"
        };
        c.round(
            Rect::new(388, 15, 140, 28),
            8,
            if LIVE { 0xffead0 } else { 0xddebf9 },
        );
        c.text(458 - c.width(badge) / 2, 21, badge, 18, INK);
        c.text(
            24,
            61,
            if LIVE {
                b"Use your ChatGPT plan for one sign-in test."
            } else {
                b"Try the sign-in flow with a synthetic ChatGPT account."
            },
            63,
            INK,
        );
        c.text(
            24,
            83,
            b"Only a fixed test prompt is sent. No files, tools or API keys.",
            65,
            MUTED,
        );
        c.round(Rect::new(24, 115, 504, 112), 10, 0xe6eef6);
        for (i, label) in [
            "Browser approval",
            "Identity and plan access",
            "Streamed test reply",
            "Sign out and clear session",
        ]
        .iter()
        .enumerate()
        {
            let y = 125 + 25 * (i as i64);
            let (mark, col) = if i < step {
                ("OK", OK)
            } else if i == step {
                ("->", BLUE)
            } else {
                ("--", MUTED)
            };
            c.mono(40, y, mark.as_bytes(), 3, col);
            c.text(72, y, label.as_bytes(), 36, col);
            let detail = match i {
                0 if step > 0 => "Returned",
                1 if step > 1 => "Verified",
                2 if step > 2 => "EVE_OK",
                3 if step > 3 => "Revoked",
                _ => "",
            };
            c.text(
                504 - c.width(detail.as_bytes()),
                y,
                detail.as_bytes(),
                16,
                col,
            );
        }
        if step == 0 && note.is_empty() {
            let label = b"Continue with ChatGPT";
            c.round(Rect::new(24, 245, 242, 38), 9, INK);
            c.text(145 - c.width(label) / 2, 256, label, 29, 0xffffff);
            c.text(
                283,
                256,
                b"Enter to continue   /   Esc to cancel",
                32,
                MUTED,
            );
        } else {
            c.text(
                24,
                257,
                note.as_bytes(),
                63,
                if step == 4 { OK } else { BLUE },
            );
        }
        c.text(
            24,
            302,
            if LIVE {
                b"Manage usage at chatgpt.com/settings/usage"
            } else {
                b"Local test only. No OpenAI account or usage required."
            },
            65,
            MUTED,
        );
        if window_draw(self.h, 0, 0, W as u32, &px) < 0 {
            return Err("Display failed");
        }
        Ok(())
    }

    fn begin(&mut self) -> Result<()> {
        self.draw(0, "")?;
        debug(b"screen");
        debug(b"siwc ready");
        let end = now()? + 80;
        loop {
            if now()? >= end {
                return Err("Attempt expired");
            }
            match window_event(self.h).map_err(|_| CANCEL)? {
                Some([EV_KEY, 10 | 32, 0, _]) => return Ok(()),
                Some([EV_POINTER, x, y, 1])
                    if (24..266).contains(&x) && (245..283).contains(&y) =>
                {
                    return Ok(());
                }
                Some([EV_KEY, 27, ..] | [EV_CLOSE, ..]) => return Err(CANCEL),
                Some(_) => {}
                None => {
                    // This standalone network fixture has no Session idle
                    // path. Stay runnable for ring-3 ticks that pump PS/2.
                    yield_now();
                }
            }
        }
    }
}

struct Services {
    callback: Endpoint,
    auth: Endpoint,
    api: Endpoint,
}

fn service_config() -> Result<Services> {
    let ca = include_bytes!(env!("EVE_SIWC_CA"));
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(&ca[..]))
        .map_err(|_| "Invalid companion certificate")?;
    let local = tls::config(roots, clock_time).map_err(|_| "Local TLS failed")?;
    let config = if LIVE {
        tls::config(tls::mozilla_roots(), clock_time).map_err(|_| "Public TLS failed")?
    } else {
        local.clone()
    };
    let ip = |s: &str| {
        s.parse::<Ipv4Addr>()
            .map(|ip| ip.octets())
            .map_err(|_| "Address unavailable")
    };
    let local_ip = if LIVE { [10, 0, 2, 2] } else { [10, 0, 2, 4] };
    let port = env!("EVE_SIWC_PORT")
        .parse()
        .map_err(|_| "Invalid callback port")?;
    Ok(Services {
        callback: Endpoint {
            host: "callback.eve.test",
            ip: local_ip,
            port,
            config: local,
        },
        auth: Endpoint {
            host: if LIVE {
                "auth.openai.com"
            } else {
                "auth.eve.test"
            },
            ip: ip(env!("EVE_SIWC_AUTH"))?,
            port: if LIVE { 443 } else { port },
            config: config.clone(),
        },
        api: Endpoint {
            host: if LIVE {
                "api.openai.com"
            } else {
                "api.eve.test"
            },
            ip: ip(env!("EVE_SIWC_API"))?,
            port: if LIVE { 443 } else { port },
            config,
        },
    })
}

fn success(reply: Reply) -> Result<Bytes> {
    if reply.status != 200 {
        debug(format!("siwc HTTP {}", reply.status).as_bytes());
        return Err("Provider refused the request");
    }
    Ok(reply.body)
}

fn keys(s: &Services, h: u64) -> Result<oauth::Json> {
    let metadata = success(s.auth.request(
        "/.well-known/openid-configuration",
        b"",
        None,
        &Check::new(h, 35)?,
    )?)?;
    let doc = json(&metadata.0)?;
    for (name, suffix) in [
        ("issuer", ""),
        ("authorization_endpoint", "/api/accounts/authorize"),
        ("token_endpoint", TOKEN),
        ("jwks_uri", "/.well-known/jwks.json"),
        ("revocation_endpoint", REVOKE),
    ] {
        if field(&doc.0, name)? != format!("{}{suffix}", oauth::ISSUER) {
            return Err("Untrusted discovery document");
        }
    }
    debug(b"siwc issuer verified");
    let jwks =
        success(
            s.auth
                .request("/.well-known/jwks.json", b"", None, &Check::new(h, 35)?)?,
        )?;
    let keys = json(&jwks.0)?;
    let Some(klib::model::json::Value::Arr(set)) = keys.0.get("keys") else {
        return Err("Invalid key set");
    };
    if set.is_empty() {
        return Err("Empty key set");
    }
    debug(b"siwc key set received");
    Ok(keys)
}

const UNCERTAIN: &str = "Signed out locally. Check revocation in ChatGPT settings.";

fn revoke(s: &Services, window: u64, client: &str, refresh: &Bytes) -> Result<()> {
    let data = form(&[
        ("client_id", client),
        ("token_type_hint", "refresh_token"),
        ("token", refresh.text()?),
    ]);
    for attempt in 0..2 {
        if attempt > 0 {
            // Wait on a valid handle. Window events must not skip the backoff.
            let until = now()?.saturating_add(2);
            while now()? < until {
                match wait_timeout(&[window], 1000) {
                    1 => break,
                    0 => {
                        let _ = window_event(window);
                    }
                    _ => return Err(UNCERTAIN),
                }
            }
        }
        match s.auth.request(REVOKE, &data.0, None, &Check::new(0, 35)?) {
            Ok(r) if r.status == 200 && r.body.0.is_empty() => return Ok(()),
            Ok(r) if r.status < 500 => break,
            _ => {}
        }
    }
    Err(UNCERTAIN)
}

fn exchange_code(s: &Services, exchange: Bytes) -> Result<(oauth::Json, Bytes)> {
    let grant = success(
        s.auth
            .request(TOKEN, &exchange.0, None, &Check::new(0, 45)?)?,
    )?;
    let token = json(&grant.0)?;
    let refresh = oauth::token(&token.0, "refresh_token")?;
    Ok((token, refresh))
}

fn session(p: &mut Panel, s: &Services, keys: oauth::Json) -> Result<()> {
    use crate::wire::Check as _;
    p.begin()?;
    p.draw(0, "Approve in the browser on this PC. Esc cancels.")?;
    let port = env!("EVE_SIWC_REDIRECT")
        .parse()
        .map_err(|_| "Invalid browser port")?;
    let pending = oauth::Attempt::new(port)?;
    let body = pending.start(env!("EVE_SIWC_ID"), None)?;
    // Bind the helper to the running VM's public authorization request.
    let mut hash = tls::sha256();
    hash.update(&body.0);
    let fingerprint = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<alloc::string::String>();
    debug(format!("siwc fingerprint {fingerprint}").as_bytes());
    let waiting = Check::new(p.h, if LIVE { 600 } else { 45 })?;
    debug(b"siwc waiting");
    let response = s.callback.request("/start", &body.0, None, &waiting);
    waiting.ok()?;
    let callback = json(&success(response?)?.0)?;
    let (client, nonce, exchange) = pending.exchange(&callback.0, None)?;
    drop(callback);
    debug(b"siwc callback matched");
    p.draw(1, "Verifying the signed identity and plan permission...")?;
    waiting.ok()?;
    // Browser approval has now been consumed. Keep a separate, bounded
    // post-approval deadline while the guest makes successive TLS connections.
    let authorized = Check::new(p.h, 115)?;
    let (token, mut refresh) = exchange_code(s, exchange).map_err(|_| {
        // The issuer may have accepted the code before a transport failure.
        // Do not retry or claim revocation without the renewable credential.
        debug(b"siwc exchange unconfirmed");
        debug(b"siwc local session cleared");
        debug(b"siwc revocation unconfirmed");
        UNCERTAIN
    })?;
    let outcome = (|| {
        authorized.ok()?;
        oauth::identity(
            field(&token.0, "id_token").map_err(|_| "No identity token")?,
            &keys.0,
            &client,
            nonce.text()?,
            now()?,
            &s.auth.config,
        )?;
        debug(b"siwc identity verified");
        let mut access = oauth::plan(&token.0)?;
        debug(b"siwc plan authorized");
        // Exercise rotating refresh without forcing an early refresh on a live account.
        if !LIVE {
            let data = form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &client),
                ("refresh_token", refresh.text()?),
                ("resource", oauth::RESOURCE),
            ]);
            let next =
                json(&success(s.auth.request(TOKEN, &data.0, None, &Check::new(0, 35)?)?)?.0)?;
            refresh = oauth::token(&next.0, "refresh_token")?;
            access = oauth::plan(&next.0)?;
            debug(b"siwc synthetic refresh rotated");
        }
        authorized.ok()?;
        p.draw(
            2,
            if LIVE {
                "Using ChatGPT plan for one test reply. Esc stops."
            } else {
                "Using synthetic plan access for one local reply."
            },
        )?;
        let check = Check::new(p.h, 75)?;
        let request = turn::request();
        debug(b"siwc dispatch once");
        let reply = s
            .api
            .request("/v1/responses", request.as_bytes(), Some(&access), &check)?;
        let mime = match reply.media {
            crate::wire::Media::Events => "event-stream",
            crate::wire::Media::Missing => "absent",
            crate::wire::Media::Other => "other",
        };
        debug(format!("Responses HTTP {} media {mime}", reply.status).as_bytes());
        turn::completed(&reply)?;
        check.ok()?;
        debug(b"siwc completed EVE_OK");
        let _ = p.draw(3, "Removing this session from the provider...");
        Ok(())
    })();
    drop(token);
    let revoked = revoke(s, p.h, &client, &refresh);
    drop(refresh);
    debug(b"siwc local session cleared");
    if revoked.is_ok() {
        debug(b"siwc revocation confirmed");
    } else {
        debug(b"siwc revocation unconfirmed");
    }
    revoked.map_err(|_| UNCERTAIN)?;
    outcome
}

fn run_once(p: &mut Panel) -> Result<()> {
    let s = service_config()?;
    p.draw(0, "Checking HTTPS and the provider's public keys...")?;
    let keys = keys(&s, p.h)?;
    if cfg!(siwc_probe) {
        // No account and no model request. Verify the second TLS origin as well.
        let reply = s
            .api
            .request("/v1/models", b"", None, &Check::new(p.h, 40)?)?;
        debug(format!("siwc catalog without credentials HTTP {}", reply.status).as_bytes());
        if reply.status != 401 {
            return Err("Unexpected unauthenticated catalog status");
        }
        return Ok(());
    }
    session(p, &s, keys)?;
    p.draw(4, "Test complete. You are signed out.")?;
    Ok(())
}

pub fn run() -> u32 {
    let Ok(mut p) = Panel::new() else {
        debug(b"siwc window failed");
        return 1;
    };
    debug(b"siwc start");
    let result = run_once(&mut p);
    if let Err(reason) = result {
        let _ = p.draw(0, reason);
        debug(format!("siwc stopped {reason}").as_bytes());
    }
    debug(b"screen");
    debug(b"siwc finished");
    let until = clock_time().unwrap_or_default().saturating_add(5);
    while clock_time().is_some_and(|t| t < until) {
        if let Ok(Some([EV_KEY, ..] | [EV_CLOSE, ..])) = window_event(p.h) {
            break;
        }
        tos_wait(p.h);
    }
    close(p.h);
    u32::from(result.is_err())
}

fn tos_wait(h: u64) {
    wait_timeout(&[h], 100);
}
