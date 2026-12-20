//! Public-client OAuth, with one guest-owned verifier for one authorization.
//! Only the documented issuer can attest to identity. No Codex session import.
use super::{Result, wire::Bytes};
use crate::model::{
    json::{self, Value},
    wipe,
};
use alloc::{format, string::String, vec::Vec};
use core::mem;
use tls::rustls::{ClientConfig, SignatureScheme};

pub const ISSUER: &str = if super::LIVE {
    "https://auth.openai.com"
} else {
    "https://auth.eve.test"
};
pub const RESOURCE: &str = if super::LIVE {
    "https://api.openai.com/v1"
} else {
    "https://api.eve.test/v1"
};
pub const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const DENIED: &str = "Plan usage was not approved";
const INVALID: &str = "Invalid authorization result";
const ID: &str = "Identity could not be verified";
const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn encode(data: &[u8]) -> Vec<u8> {
    let mut bits = 0;
    let mut buffer = 0u16;
    let mut out = Vec::with_capacity((data.len() * 8).div_ceil(6));
    for &b in data {
        buffer = (buffer << 8) | u16::from(b);
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            out.push(ABC[usize::from(buffer >> bits & 63)]);
        }
    }
    if bits > 0 {
        out.push(ABC[usize::from((buffer << (6 - bits)) & 63)]);
    }
    out
}

fn decode(text: &str) -> Result<Bytes> {
    let mut out = Bytes(Vec::with_capacity(text.len()));
    let (mut bits, mut buffer) = (0, 0u16);
    for b in text.bytes() {
        let n = ABC.iter().position(|&c| c == b).ok_or(ID)?;
        buffer = (buffer << 6) | u16::try_from(n).map_err(|_| ID)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.0
                .push(u8::try_from(buffer >> bits & 255).map_err(|_| ID)?);
        }
    }
    if bits >= 6 || buffer & ((1 << bits) - 1) != 0 {
        return Err(ID);
    }
    Ok(out)
}

fn random() -> Result<Bytes> {
    let mut random = [0; 32];
    tls::random(&mut random).map_err(|_| "Secure randomness unavailable")?;
    let bytes = Bytes(encode(&random));
    wipe(&mut random);
    Ok(bytes)
}

fn challenge(key: &[u8]) -> Bytes {
    let mut hash = tls::sha256();
    hash.update(key);
    Bytes(encode(hash.finish().as_ref()))
}

pub fn form(fields: &[(&str, &str)]) -> Bytes {
    let mut data = Bytes(Vec::with_capacity(
        fields.iter().map(|(k, v)| k.len() + 2 + 3 * v.len()).sum(),
    ));
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for (k, v) in fields {
        if !data.0.is_empty() {
            data.0.push(b'&');
        }
        data.0.extend_from_slice(k.as_bytes());
        data.0.push(b'=');
        for b in v.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                data.0.push(b);
            } else {
                data.0.extend_from_slice(&[
                    b'%',
                    HEX[usize::from(b >> 4)],
                    HEX[usize::from(b & 15)],
                ]);
            }
        }
    }
    data
}

fn erase(v: &mut Value) {
    match v {
        Value::Str(s) => wipe(&mut mem::take(s).into_bytes()),
        Value::Arr(a) => a.iter_mut().for_each(erase),
        Value::Obj(m) => m.iter_mut().for_each(|(_, v)| erase(v)),
        _ => {}
    }
}

/// Reject ambiguous JSON fields before using any OAuth or event values.
pub struct Json(pub Value);
impl Drop for Json {
    fn drop(&mut self) {
        erase(&mut self.0);
    }
}

pub fn json(raw: &[u8]) -> Result<Json> {
    fn unique(v: &mut Value) -> bool {
        match v {
            Value::Obj(m) => {
                m.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                !m.windows(2).any(|p| p[0].0 == p[1].0) && m.iter_mut().all(|(_, v)| unique(v))
            }
            Value::Arr(a) => a.iter_mut().all(unique),
            _ => true,
        }
    }
    let mut result = Json(json::parse(raw).ok_or("Malformed JSON")?);
    if !unique(&mut result.0) {
        return Err("Duplicate JSON field");
    }
    Ok(result)
}

pub fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::str)
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)
}

pub fn number(v: &Value, key: &str) -> Result<u64> {
    let Some(Value::Num(s)) = v.get(key) else {
        return Err(INVALID);
    };
    s.parse().map_err(|_| INVALID)
}

pub struct Attempt {
    state: Bytes,
    nonce: Bytes,
    verifier: Bytes,
    redirect: String,
}

impl Attempt {
    pub fn new(port: u16) -> Result<Self> {
        Ok(Self {
            state: random()?,
            nonce: random()?,
            verifier: random()?,
            redirect: format!("http://127.0.0.1:{port}/auth/callback"),
        })
    }

    pub fn start(&self, host: &str, registered: Option<&str>) -> Result<Bytes> {
        let challenge = challenge(&self.verifier.0);
        let mut fields = alloc::vec![
            ("client_id", registered.unwrap_or("dynamic_agent_client")),
            ("ext_agent_host_id", host),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect),
            ("resource", RESOURCE),
            ("scope", SCOPES),
            ("state", self.state.text()?),
            ("nonce", self.nonce.text()?),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.text()?),
        ];
        if registered.is_none() {
            fields.push(("agent_name_hint", "TempleOS Eve"));
        }
        Ok(form(&fields))
    }

    // Consume the pending attempt, including on denial. A late callback cannot activate it.
    pub fn exchange(
        self,
        callback: &Value,
        registered: Option<&str>,
    ) -> Result<(String, Bytes, Bytes)> {
        if field(callback, "state")? != self.state.text()? {
            return Err("Unmatched browser response");
        }
        if callback.get("error").is_some() {
            return Err("Sign-in declined");
        }
        let client = match (callback.get("client_id"), registered) {
            (None, Some(id)) => id,
            (Some(Value::Str(id)), saved) if saved.is_none_or(|s| s == id) => id.as_str(),
            _ => return Err("Registration mismatch"),
        };
        let code = field(callback, "code")?;
        if client.is_empty()
            || client == "dynamic_agent_client"
            || client.len() > 256
            || code.len() > 4096
            || !client
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            return Err(INVALID);
        }
        let body = form(&[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("code_verifier", self.verifier.text()?),
            ("redirect_uri", &self.redirect),
            ("resource", RESOURCE),
        ]);
        Ok((client.into(), self.nonce, body))
    }
}

// Convert the JWK's unsigned public integers to the PKCS#1 DER representation
// accepted by the existing D17 RSA verifier. Never implement RSA here.
fn public_key(jwk: &Value) -> Result<Vec<u8>> {
    if field(jwk, "kty")? != "RSA"
        || field(jwk, "e")? != "AQAB"
        || (jwk.get("alg").is_some() && field(jwk, "alg")? != "RS256")
        || (jwk.get("use").is_some() && field(jwk, "use")? != "sig")
    {
        return Err(ID);
    }
    let n = decode(field(jwk, "n")?)?;
    let len = u16::try_from(n.0.len()).map_err(|_| ID)?;
    if !matches!(len, 256 | 384 | 512) || n.0[0] < 128 {
        return Err(ID);
    }
    let mut der = Vec::from([0x30, 0x82]);
    der.extend_from_slice(&(len + 10).to_be_bytes());
    der.extend_from_slice(&[0x02, 0x82]);
    der.extend_from_slice(&(len + 1).to_be_bytes());
    der.push(0);
    der.extend_from_slice(&n.0);
    der.extend_from_slice(&[2, 3, 1, 0, 1]);
    Ok(der)
}

pub fn identity(
    jwt: &str,
    keys: &Value,
    client: &str,
    nonce: &str,
    now: u64,
    tls: &ClientConfig,
) -> Result<Bytes> {
    let (signed, sig) = jwt.rsplit_once('.').ok_or(ID)?;
    let (header, payload) = signed.split_once('.').ok_or(ID)?;
    let header = json(&decode(header)?.0)?;
    if field(&header.0, "alg").map_err(|_| "Missing signing algorithm")? != "RS256"
        || header.0.get("crit").is_some()
    {
        return Err(ID);
    }
    let kid = field(&header.0, "kid").map_err(|_| "Missing signing key ID")?;
    let Some(Value::Arr(set)) = keys.get("keys") else {
        return Err(ID);
    };
    let mut matches = set.iter().filter(|k| field(k, "kid") == Ok(kid));
    let der = public_key(matches.next().ok_or("Unrecognized signing key")?)
        .map_err(|_| "Unsupported signing key")?;
    if matches.next().is_some() {
        return Err(ID);
    }
    let sig = decode(sig)?;
    let algs = tls.crypto_provider().signature_verification_algorithms;
    if !algs
        .mapping
        .iter()
        .filter(|(scheme, _)| *scheme == SignatureScheme::RSA_PKCS1_SHA256)
        .flat_map(|(_, a)| a.iter())
        .any(|a| a.verify_signature(&der, signed.as_bytes(), &sig.0).is_ok())
    {
        return Err("ID signature rejected");
    }
    let claims = json(&decode(payload)?.0)?;
    validate_claims(&claims.0, client, nonce, now)?;
    Ok(Bytes(field(&claims.0, "sub")?.as_bytes().to_vec()))
}

// OpenID Connect Core 3.1.3.7. A list must contain this issued client.
// With several audiences also require the authorized party to match.
fn validate_claims(c: &Value, client: &str, nonce: &str, now: u64) -> Result<()> {
    if field(c, "iss") != Ok(ISSUER) {
        return Err("Unexpected ID token issuer");
    }
    let multiple = match c.get("aud") {
        Some(Value::Str(s)) if s == client => false,
        Some(Value::Arr(a))
            if a.iter().all(|x| x.str().is_some_and(|s| !s.is_empty()))
                && a.iter().any(|x| x.str() == Some(client)) =>
        {
            a.len() > 1
        }
        _ => return Err("ID token audience mismatch"),
    };
    if (multiple || c.get("azp").is_some()) && field(c, "azp") != Ok(client) {
        return Err("ID token authorized party mismatch");
    }
    if field(c, "nonce") != Ok(nonce) {
        return Err("ID token nonce mismatch");
    }
    if number(c, "exp").map_err(|_| "Invalid expiry time")? <= now {
        return Err("Expired identity");
    }
    if number(c, "iat").map_err(|_| "Invalid issue time")? > now.saturating_add(5)
        || (c.get("nbf").is_some()
            && number(c, "nbf").map_err(|_| "Invalid activation time")? > now.saturating_add(5))
    {
        return Err("Identity is not yet valid");
    }
    if field(c, "sub").map_err(|_| "Missing subject")?.len() > 256 {
        return Err("Invalid subject");
    }
    Ok(())
}

pub fn token(set: &Value, key: &str) -> Result<Bytes> {
    let s = field(set, key)?;
    if s.len() > 32 * 1024 || !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(INVALID);
    }
    Ok(Bytes(s.as_bytes().to_vec()))
}

pub fn plan(set: &Value) -> Result<Bytes> {
    let scopes = field(set, "scope").map_err(|_| DENIED)?;
    if !["chatgpt.tokens.use.direct", "resource.invoke"]
        .iter()
        .all(|wanted| scopes.split_ascii_whitespace().any(|s| s == *wanted))
    {
        return Err(DENIED);
    }
    if !field(set, "token_type")?.eq_ignore_ascii_case("bearer") || number(set, "expires_in")? == 0
    {
        return Err(INVALID);
    }
    token(set, "access_token")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_rfc7636() {
        let result = challenge(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            result.text().unwrap(),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(
            form(&[("v", "a b%+/=")]).text().unwrap(),
            "v=a%20b%25%2B%2F%3D"
        );
        for raw in ["=", "a", "aa+", "a/", "ab"] {
            assert!(decode(raw).is_err());
        }
    }
    #[test]
    fn no_verifier_or_credentials_in_browser() {
        let a = Attempt::new(1455).unwrap();
        let raw = a
            .start("urn:uuid:00000000-0000-4000-8000-000000000000", None)
            .unwrap();
        let text = raw.text().unwrap();
        assert!(text.contains("client_id=dynamic_agent_client"));
        assert!(text.contains("code_challenge_method=S256"));
        assert!(text.contains("chatgpt.tokens.use.direct"));
        assert!(!text.contains(a.verifier.text().unwrap()));
        assert!(!text.contains("token="));
    }

    #[test]
    fn rejects_unsigned_and_untrusted_tokens() {
        let cfg = tls::config(tls::mozilla_roots(), || Some(tls::FLOOR + 1)).unwrap();
        let keys = json(br#"{"keys":[]}"#).unwrap();
        let unsigned = String::from_utf8(encode(br#"{"alg":"none","kid":"unknown"}"#)).unwrap();
        assert!(
            identity(
                &format!("{unsigned}.e30."),
                &keys.0,
                "c",
                "n",
                tls::FLOOR,
                &cfg
            )
            .is_err()
        );
        let header = String::from_utf8(encode(br#"{"alg":"RS256","kid":"unknown"}"#)).unwrap();
        assert!(
            identity(
                &format!("{header}.e30.AA"),
                &keys.0,
                "c",
                "n",
                tls::FLOOR,
                &cfg
            )
            .is_err()
        );
    }

    #[test]
    fn cancel_replay_denial_and_redirect() {
        let first = Attempt::new(3867).unwrap();
        let second = Attempt::new(3867).unwrap();
        let state = first.state.text().unwrap();
        let raw = format!(r#"{{"state":"{state}","code":"ok","client_id":"oaiapp_example"}}"#);
        let data = json(raw.as_bytes()).unwrap();
        assert!(second.exchange(&data.0, None).is_err());
        let form = first.exchange(&data.0, None).unwrap().2;
        assert!(
            form.text()
                .unwrap()
                .contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A3867%2Fauth%2Fcallback")
        );
        for fields in [
            r#""error":"access_denied","client_id":"x","code":"x""#,
            r#""code":"x""#,
            r#""code":"x","client_id":"dynamic_agent_client""#,
        ] {
            let a = Attempt::new(3867).unwrap();
            let raw = format!(r#"{{"state":"{}",{fields}}}"#, a.state.text().unwrap());
            assert!(a.exchange(&json(raw.as_bytes()).unwrap().0, None).is_err());
        }
        assert!(json(br#"{"state":"a","state":"b"}"#).is_err());
    }
    #[test]
    fn audience_forms_and_authorized_party() {
        for (claims, valid) in [
            (r#""aud":"app""#, true),
            (r#""aud":["app"]"#, true),
            (r#""aud":["other","app"],"azp":"app""#, true),
            (r#""aud":["app","other"]"#, false),
            (r#""aud":["other"],"azp":"app""#, false),
            (r#""aud":"app","azp":"other""#, false),
            (r#""aud":[] "#, false),
            (r#""aud":[4,"app"],"azp":"app""#, false),
        ] {
            let raw = format!(
                r#"{{"iss":"{ISSUER}","nonce":"n","exp":110,"iat":99,"sub":"x",{claims}}}"#
            );
            let v = json(raw.as_bytes()).unwrap();
            assert_eq!(validate_claims(&v.0, "app", "n", 100).is_ok(), valid);
            assert!(validate_claims(&v.0, "app", "wrong", 100).is_err());
            assert!(validate_claims(&v.0, "app", "n", 110).is_err());
        }
    }

    #[test]
    fn reauthorization_never_rebinds_a_registration() {
        for other in [
            "",
            r#","client_id":"another""#,
            r#","client_id":"known""#,
            r#","client_id":null"#,
        ] {
            let a = Attempt::new(47824).unwrap();
            let request = a
                .start(
                    "urn:uuid:00000000-0000-4000-8000-000000000000",
                    Some("known"),
                )
                .unwrap();
            assert!(request.text().unwrap().contains("client_id=known"));
            assert!(!request.text().unwrap().contains("agent_name_hint"));
            let raw = format!(
                r#"{{"state":"{}","code":"x"{other}}}"#,
                a.state.text().unwrap()
            );
            let ok = a
                .exchange(&json(raw.as_bytes()).unwrap().0, Some("known"))
                .is_ok();
            assert_eq!(ok, other.is_empty() || other.ends_with("\"known\""));
        }
    }

    #[test]
    fn identity_is_not_consent() {
        for scope in [
            "openid",
            "chatgpt.tokens.use.directX resource.invoke",
            "chatgpt.tokens.use.direct",
        ] {
            let raw = format!(
                r#"{{"scope":"{scope}","token_type":"Bearer","expires_in":100,"access_token":"unused"}}"#
            );
            assert_eq!(plan(&json(raw.as_bytes()).unwrap().0).err(), Some(DENIED));
        }
        assert!(
            token(
                &json(br#"{"access_token":"a\r\ninjected"}"#).unwrap().0,
                "access_token"
            )
            .is_err()
        );
    }
}
