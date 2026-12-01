//! Password authentication (Argon2id), HTTP-only session cookies, per-IP
//! login rate limiting, and Origin/CSRF validation for `aerotab-web`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::{Algorithm, Argon2, Params, Version};
use axum::http::{header, HeaderMap, Method};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const SESSION_COOKIE_NAME: &str = "aerotab_session";
const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_FAILS_PER_WINDOW: u32 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCredential {
    version: u32,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    salt_b64: String,
    hash_b64: String,
}

#[derive(Debug, Clone)]
struct FailBucket {
    window_start: Instant,
    failures: u32,
}

/// Result of authenticating a password login attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginOutcome {
    RateLimited,
    InvalidCredentials,
}

pub struct AuthManager {
    credential: Mutex<StoredCredential>,
    sessions: Mutex<HashMap<[u8; 32], Instant>>,
    rate_limits: Mutex<HashMap<IpAddr, FailBucket>>,
    tls_enabled: bool,
}

impl AuthManager {
    /// Load `web-auth.json` from `data_dir` or create it cleanly.
    /// When `password_override` is provided, updates the stored credential hash.
    /// Returns `(manager, optional_generated_password_for_initial_banner)`.
    pub fn init(
        data_dir: &Path,
        password_override: Option<&str>,
        tls_enabled: bool,
    ) -> anyhow::Result<(Self, Option<String>)> {
        std::fs::create_dir_all(data_dir)?;
        let auth_path = data_dir.join("web-auth.json");
        let (credential, generated) = match password_override {
            Some(pw) if !pw.is_empty() => {
                let cred = hash_password(pw)?;
                write_auth_file(&auth_path, &cred)?;
                (cred, None)
            }
            Some(_) => anyhow::bail!("--password cannot be empty"),
            None if auth_path.exists() => (read_auth_file(&auth_path)?, None),
            None => {
                let mut raw = [0u8; 18];
                rand::thread_rng().fill_bytes(&mut raw);
                let pw = URL_SAFE_NO_PAD.encode(raw);
                let cred = hash_password(&pw)?;
                write_auth_file(&auth_path, &cred)?;
                (cred, Some(pw))
            }
        };

        Ok((
            Self {
                credential: Mutex::new(credential),
                sessions: Mutex::new(HashMap::new()),
                rate_limits: Mutex::new(HashMap::new()),
                tls_enabled,
            },
            generated,
        ))
    }

    pub fn login(&self, client_ip: IpAddr, password: &str) -> Result<String, LoginOutcome> {
        let now = Instant::now();
        {
            let mut limits = self.rate_limits.lock().unwrap();
            limits.retain(|_, b| now.duration_since(b.window_start) < RATE_WINDOW);
            if let Some(bucket) = limits.get(&client_ip) {
                if bucket.failures >= MAX_FAILS_PER_WINDOW {
                    return Err(LoginOutcome::RateLimited);
                }
            }
        }

        let cred = self.credential.lock().unwrap().clone();
        if !verify_password(&cred, password) {
            let mut limits = self.rate_limits.lock().unwrap();
            let entry = limits.entry(client_ip).or_insert(FailBucket {
                window_start: now,
                failures: 0,
            });
            if now.duration_since(entry.window_start) >= RATE_WINDOW {
                entry.window_start = now;
                entry.failures = 0;
            }
            entry.failures += 1;
            return Err(LoginOutcome::InvalidCredentials);
        }

        self.rate_limits.lock().unwrap().remove(&client_ip);

        let mut raw_token = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw_token);
        let token = URL_SAFE_NO_PAD.encode(raw_token);
        let digest = token_digest(&token);
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, exp| *exp > now);
        sessions.insert(digest, now + SESSION_TTL);
        Ok(token)
    }

    pub fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        let Some(token) = extract_session_token(headers) else {
            return false;
        };
        let digest = token_digest(&token);
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap();
        match sessions.get(&digest).copied() {
            Some(exp) if exp > now => true,
            Some(_) => {
                sessions.remove(&digest);
                false
            }
            None => false,
        }
    }

    pub fn logout(&self, headers: &HeaderMap) {
        if let Some(token) = extract_session_token(headers) {
            self.sessions.lock().unwrap().remove(&token_digest(&token));
        }
    }

    pub fn set_cookie_header(&self, token: &str) -> String {
        let secure = if self.tls_enabled { "; Secure" } else { "" };
        format!(
            "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{}",
            SESSION_TTL.as_secs(),
            secure
        )
    }

    pub fn clear_cookie_header(&self) -> String {
        let secure = if self.tls_enabled { "; Secure" } else { "" };
        format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{secure}")
    }
}

/// Rejects cross-origin browser state-changing requests and WebSocket upgrades (`Origin` / `Sec-Fetch-Site`).
pub fn check_same_origin(method: &Method, headers: &HeaderMap) -> bool {
    let is_ws_upgrade = headers.contains_key(header::UPGRADE);
    if !is_ws_upgrade && matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return true;
    }
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        if !matches!(site, "same-origin" | "none") {
            return false;
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let origin_auth = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or("");
        if !origin_auth.eq_ignore_ascii_case(host) {
            return false;
        }
    }
    true
}

pub fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some((name, value)) = part.split_once('=') {
            if name.trim() == SESSION_COOKIE_NAME && !value.trim().is_empty() {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

fn token_digest(token: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().into()
}

fn hash_password(password: &str) -> anyhow::Result<StoredCredential> {
    let m_cost = 19_456;
    let t_cost = 2;
    let p_cost = 1;
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut out = [0u8; 32];
    let params = Params::new(m_cost, t_cost, p_cost, Some(out.len()))
        .map_err(|e| anyhow::anyhow!("argon2 params: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    argon2
        .hash_password_into(password.as_bytes(), &salt, &mut out)
        .map_err(|e| anyhow::anyhow!("argon2 hash: {e}"))?;
    Ok(StoredCredential {
        version: 1,
        m_cost,
        t_cost,
        p_cost,
        salt_b64: STANDARD.encode(salt),
        hash_b64: STANDARD.encode(out),
    })
}

fn verify_password(cred: &StoredCredential, password: &str) -> bool {
    let Ok(salt) = STANDARD.decode(&cred.salt_b64) else {
        return false;
    };
    let Ok(expected) = STANDARD.decode(&cred.hash_b64) else {
        return false;
    };
    let Ok(params) = Params::new(cred.m_cost, cred.t_cost, cred.p_cost, Some(expected.len()))
    else {
        return false;
    };
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut actual = vec![0u8; expected.len()];
    if argon2
        .hash_password_into(password.as_bytes(), &salt, &mut actual)
        .is_err()
    {
        return false;
    }
    actual.ct_eq(&expected).into()
}

fn read_auth_file(path: &Path) -> anyhow::Result<StoredCredential> {
    let text = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&text)?)
}

fn write_auth_file(path: &Path, cred: &StoredCredential) -> anyhow::Result<()> {
    let body = serde_json::to_vec_pretty(cred)?;
    let tmp = temp_sibling(path);
    #[cfg(unix)]
    let mut opts = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut o = std::fs::OpenOptions::new();
        o.mode(0o600);
        o
    };
    #[cfg(not(unix))]
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);

    use std::io::Write;
    let mut f = opts.open(&tmp)?;
    f.write_all(&body)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn temp_sibling(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("web-auth.json");
    path.with_file_name(format!(".{name}.tmp.{}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn login_cookie_logout_and_rate_limit_work() {
        let dir = std::env::temp_dir().join(format!("aerotab-web-auth-{}", uuid::Uuid::new_v4()));
        let (mgr, gen) = AuthManager::init(&dir, Some("secret-pass"), true).unwrap();
        assert!(gen.is_none());

        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let token = mgr.login(ip, "secret-pass").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            format!("{SESSION_COOKIE_NAME}={token}").parse().unwrap(),
        );
        assert!(mgr.is_authenticated(&headers));
        assert!(mgr.set_cookie_header(&token).contains("; Secure"));

        mgr.logout(&headers);
        assert!(!mgr.is_authenticated(&headers));

        for _ in 0..MAX_FAILS_PER_WINDOW {
            assert_eq!(
                mgr.login(ip, "wrong").unwrap_err(),
                LoginOutcome::InvalidCredentials
            );
        }
        assert_eq!(
            mgr.login(ip, "secret-pass").unwrap_err(),
            LoginOutcome::RateLimited
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_origin_checks_origin_and_sec_fetch_site() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "localhost:7443".parse().unwrap());
        headers.insert(header::ORIGIN, "https://localhost:7443".parse().unwrap());
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(check_same_origin(&Method::POST, &headers));

        headers.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!check_same_origin(&Method::POST, &headers));

        headers.insert(header::ORIGIN, "https://localhost:7443".parse().unwrap());
        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!check_same_origin(&Method::POST, &headers));
    }
}
