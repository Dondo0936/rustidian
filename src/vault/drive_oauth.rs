use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

/// Service URL used with GPUI's native cross-platform OS Keychain API
/// (`cx.read_credentials`, `cx.write_credentials`, `cx.delete_credentials`).
pub const KEYCHAIN_SERVICE_URL: &str = "https://oauth2.googleapis.com/rustidian";

/// Default account/username label stored alongside tokens in the OS Keychain.
pub const KEYCHAIN_ACCOUNT_NAME: &str = "google-drive";

/// Google OAuth 2.0 authorization endpoint.
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

/// Google OAuth 2.0 token exchange & refresh endpoint.
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// Google OAuth 2.0 userinfo endpoint (for signed-in account email badge).
pub const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";

/// Google Cloud Console URL where users can create a Desktop OAuth Client ID.
pub const GOOGLE_CLOUD_CONSOLE_CREDENTIALS_URL: &str =
    "https://console.cloud.google.com/apis/credentials";

/// Environment variable fallback for OAuth Desktop Client ID.
pub const ENV_GOOGLE_CLIENT_ID: &str = "RUSTIDIAN_GOOGLE_CLIENT_ID";

/// Environment variable fallback for OAuth Desktop Client Secret (optional for PKCE).
pub const ENV_GOOGLE_CLIENT_SECRET: &str = "RUSTIDIAN_GOOGLE_CLIENT_SECRET";

/// Safety margin (seconds) before token expiry when a token is treated as needing refresh.
pub const TOKEN_EXPIRY_SKEW_SECS: i64 = 60;

/// Default maximum time to wait for the browser loopback callback during sign-in.
pub const DEFAULT_OAUTH_TIMEOUT: Duration = Duration::from_secs(300);

/// Polling interval for the non-blocking loopback `TcpListener` so cancellation is instant.
const LOOPBACK_POLL_INTERVAL: Duration = Duration::from_millis(40);

/// Maximum size of the HTTP request received on the loopback callback socket.
const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;

/// Google Drive OAuth scope selection explaining Google verification tradeoffs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DriveScope {
    /// `https://www.googleapis.com/auth/drive.file` + `userinfo.email`.
    /// Recommended: non-restricted scope (no CASA audit required); manages the Rustidian folder.
    #[default]
    AppFiles,
    /// `https://www.googleapis.com/auth/drive` + `userinfo.email`.
    /// Restricted scope: browse and sync any existing folder in Google Drive.
    FullDrive,
}

impl DriveScope {
    /// Space-delimited Google OAuth 2.0 scope string passed to the authorization endpoint.
    pub const fn as_oauth_scope_string(self) -> &'static str {
        match self {
            DriveScope::AppFiles => {
                "https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/userinfo.email"
            }
            DriveScope::FullDrive => {
                "https://www.googleapis.com/auth/drive https://www.googleapis.com/auth/userinfo.email"
            }
        }
    }

    /// Compact identifier for UI badges and segmented controls.
    pub const fn scope_tag(self) -> &'static str {
        match self {
            DriveScope::AppFiles => "drive.file",
            DriveScope::FullDrive => "drive",
        }
    }

    /// Short title suitable for segmented controls and buttons.
    pub const fn short_label(self) -> &'static str {
        match self {
            DriveScope::AppFiles => "App Folder (drive.file)",
            DriveScope::FullDrive => "Full Drive (drive)",
        }
    }

    /// Full human-readable label for settings UI.
    pub const fn label(self) -> &'static str {
        match self {
            DriveScope::AppFiles => "Rustidian Folder Only (drive.file)",
            DriveScope::FullDrive => "Full Google Drive (drive)",
        }
    }

    /// Human explanation of capabilities and Google verification tradeoffs.
    pub const fn description(self) -> &'static str {
        match self {
            DriveScope::AppFiles => {
                "Recommended — no Google CASA security audit required. Rustidian creates and syncs its own dedicated \"Rustidian\" folder in your Drive."
            }
            DriveScope::FullDrive => {
                "Browse and sync any existing folder in your Google Drive. Uses Google's restricted full-Drive scope (best with your own Desktop OAuth Client ID; public distribution requires a CASA audit)."
            }
        }
    }

    /// Returns `true` if a space-delimited granted OAuth scope string satisfies this scope.
    pub fn matches_granted_scope(self, granted_scope: &str) -> bool {
        let mut has_full = false;
        let mut has_app_files = false;
        for token in granted_scope.split_whitespace() {
            if token == "https://www.googleapis.com/auth/drive" {
                has_full = true;
            } else if token == "https://www.googleapis.com/auth/drive.file" {
                has_app_files = true;
            }
        }
        match self {
            DriveScope::AppFiles => has_app_files || has_full,
            DriveScope::FullDrive => has_full,
        }
    }
}

impl fmt::Display for DriveScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Non-token Google OAuth configuration persisted in the OS config directory (`oauth-config.json`).
///
/// Access and refresh tokens are NEVER persisted in this struct or on disk; they live exclusively
/// in the native OS Keychain via GPUI's credentials API (`KEYCHAIN_SERVICE_URL`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthConfig {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub scope: DriveScope,
    #[serde(default)]
    pub synced_folder_id: Option<String>,
    #[serde(default)]
    pub synced_folder_name: Option<String>,
}

impl OAuthConfig {
    /// Returns the OS-appropriate config path for `oauth-config.json`:
    /// - macOS: `~/Library/Application Support/rustidian/oauth-config.json`
    /// - Windows: `%APPDATA%\rustidian\oauth-config.json`
    /// - Fallback: `$XDG_CONFIG_HOME/rustidian/oauth-config.json` or `~/.config/rustidian/oauth-config.json`
    pub fn config_file_path() -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = home_dir() {
                return Some(
                    home.join("Library")
                        .join("Application Support")
                        .join("rustidian")
                        .join("oauth-config.json"),
                );
            }
        }

        #[cfg(target_os = "windows")]
        {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                if !appdata.is_empty() {
                    return Some(
                        PathBuf::from(appdata)
                            .join("rustidian")
                            .join("oauth-config.json"),
                    );
                }
            }
            if let Some(home) = home_dir() {
                return Some(
                    home.join("AppData")
                        .join("Roaming")
                        .join("rustidian")
                        .join("oauth-config.json"),
                );
            }
        }

        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return Some(
                    PathBuf::from(xdg)
                        .join("rustidian")
                        .join("oauth-config.json"),
                );
            }
        }

        home_dir().map(|home| {
            home.join(".config")
                .join("rustidian")
                .join("oauth-config.json")
        })
    }

    /// Loads `oauth-config.json` from the OS config directory and applies environment variable
    /// fallbacks (`RUSTIDIAN_GOOGLE_CLIENT_ID` / `RUSTIDIAN_GOOGLE_CLIENT_SECRET`) when
    /// `client_id` is empty.
    pub fn load() -> Self {
        Self::config_file_path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
            .with_env_fallback()
    }

    /// Loads `OAuthConfig` directly from an explicit JSON file path without reading environment
    /// variables (deterministic for tests).
    pub fn load_from(file_path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(file_path) else {
            return Self::default();
        };
        let mut parsed: Self = serde_json::from_str(&raw).unwrap_or_default();
        parsed.normalize();
        parsed
    }

    /// Applies environment variable fallback (`RUSTIDIAN_GOOGLE_CLIENT_ID` and optionally
    /// `RUSTIDIAN_GOOGLE_CLIENT_SECRET`) when `self.client_id` is empty.
    pub fn with_env_fallback(self) -> Self {
        let env_id = std::env::var(ENV_GOOGLE_CLIENT_ID).ok();
        let env_secret = std::env::var(ENV_GOOGLE_CLIENT_SECRET).ok();
        self.with_env_values(env_id.as_deref(), env_secret.as_deref())
    }

    /// Deterministic helper for applying explicit env fallback values when `client_id` is empty.
    pub fn with_env_values(
        mut self,
        env_client_id: Option<&str>,
        env_client_secret: Option<&str>,
    ) -> Self {
        self.normalize();
        if self.client_id.is_empty() {
            if let Some(id) = env_client_id.map(str::trim).filter(|s| !s.is_empty()) {
                self.client_id = id.to_string();
                if self.client_secret.is_none() {
                    self.client_secret = env_client_secret
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                }
            }
        }
        self
    }

    /// Returns the effective OAuth Client ID (configured value, else `RUSTIDIAN_GOOGLE_CLIENT_ID`).
    pub fn effective_client_id(&self) -> Option<String> {
        let trimmed = self.client_id.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        std::env::var(ENV_GOOGLE_CLIENT_ID)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    }

    /// Returns the effective OAuth Client Secret, if configured or supplied via environment
    /// fallback when `client_id` is empty or matches `RUSTIDIAN_GOOGLE_CLIENT_ID`.
    pub fn effective_client_secret(&self) -> Option<String> {
        if let Some(secret) = self
            .client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(secret.to_string());
        }
        let env_id = std::env::var(ENV_GOOGLE_CLIENT_ID)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let id_uses_env = self.client_id.trim().is_empty()
            || env_id
                .as_deref()
                .map(|id| id == self.client_id.trim())
                .unwrap_or(false);
        if id_uses_env {
            std::env::var(ENV_GOOGLE_CLIENT_SECRET)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        } else {
            None
        }
    }

    /// Returns `true` when an effective Client ID is available to start sign-in.
    pub fn has_client_id(&self) -> bool {
        self.effective_client_id().is_some()
    }

    /// Persists `oauth-config.json` to the platform OS config directory (never writes tokens).
    pub fn save(&self) -> Result<()> {
        let path = Self::config_file_path().ok_or_else(|| {
            anyhow!("Could not determine OS config directory for oauth-config.json")
        })?;
        self.save_to(&path)
    }

    /// Persists `OAuthConfig` atomically to an explicit JSON file path (never writes tokens).
    pub fn save_to(&self, file_path: &Path) -> Result<()> {
        let mut normalized = self.clone();
        normalized.normalize();

        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create config directory {}", parent.display())
            })?;
        }

        let json = serde_json::to_string_pretty(&normalized)?;
        let tmp_path = file_path.with_extension("json.tmp");
        if fs::write(&tmp_path, &json).is_ok() {
            restrict_owner_only_permissions(&tmp_path);
            if fs::rename(&tmp_path, file_path).is_ok() {
                restrict_owner_only_permissions(file_path);
                return Ok(());
            }
            let _ = fs::remove_file(&tmp_path);
        }

        fs::write(file_path, json)
            .with_context(|| format!("Failed to write {}", file_path.display()))?;
        restrict_owner_only_permissions(file_path);
        Ok(())
    }

    fn normalize(&mut self) {
        self.client_id = self.client_id.trim().to_string();
        self.client_secret = self
            .client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.synced_folder_id = self
            .synced_folder_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.synced_folder_name = self
            .synced_folder_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
    }
}

/// OAuth 2.0 bearer credentials stored exclusively in the OS Keychain (never in `oauth-config.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub expires_at_unix: i64,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub email: Option<String>,
}

impl OAuthTokens {
    /// Serializes tokens into UTF-8 JSON bytes for `cx.write_credentials(KEYCHAIN_SERVICE_URL, ...)`.
    pub fn to_keychain_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self).context("Failed to serialize OAuth tokens for Keychain")
    }

    /// Deserializes tokens read back from `cx.read_credentials(KEYCHAIN_SERVICE_URL)`.
    pub fn from_keychain_bytes(bytes: &[u8]) -> Result<Self> {
        let tokens: Self = serde_json::from_slice(bytes)
            .context("Failed to deserialize OAuth tokens from Keychain")?;
        if tokens.access_token.trim().is_empty() {
            bail!("Keychain OAuth token payload has an empty access_token");
        }
        Ok(tokens)
    }

    /// Returns `true` if the access token is already expired or within the 60-second safety skew.
    pub fn is_expired_or_soon(&self, now_unix: i64) -> bool {
        now_unix.saturating_add(TOKEN_EXPIRY_SKEW_SECS) >= self.expires_at_unix
    }

    /// Convenience check against current wall-clock UTC time.
    pub fn is_expired_now(&self) -> bool {
        self.is_expired_or_soon(Utc::now().timestamp())
    }

    /// Returns `true` if a non-empty refresh token is present.
    pub fn can_refresh(&self) -> bool {
        self.refresh_token
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }
}

/// RFC 7636 PKCE (`S256`) verifier, challenge, and CSRF `state` nonce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PkceChallenge {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl PkceChallenge {
    /// Generates a cryptographically random PKCE verifier (256 bits -> 43 Base64URL chars),
    /// its `S256` challenge, and a random 192-bit CSRF `state` token.
    pub fn generate() -> Self {
        let mut rng = rand::rng();
        let mut verifier_bytes = [0u8; 32];
        rng.fill_bytes(&mut verifier_bytes);
        let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);

        let mut state_bytes = [0u8; 24];
        rng.fill_bytes(&mut state_bytes);
        let state = URL_SAFE_NO_PAD.encode(state_bytes);

        let challenge = Self::challenge_for_verifier(&verifier);
        Self {
            verifier,
            challenge,
            state,
        }
    }

    /// Computes the RFC 7636 `S256` code challenge (`BASE64URL-ENCODE(SHA256(ASCII(verifier)))`).
    pub fn challenge_for_verifier(verifier: &str) -> String {
        let digest = Sha256::digest(verifier.as_bytes());
        URL_SAFE_NO_PAD.encode(digest)
    }
}

/// Injectable OAuth HTTP endpoints (defaults to Google's production endpoints; overridable
/// to point at a local `TcpListener` mock server in automated tests).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthEndpoints {
    pub auth_url: String,
    pub token_url: String,
    pub userinfo_url: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self::google()
    }
}

impl OAuthEndpoints {
    /// Google's production OAuth 2.0 endpoints.
    pub fn google() -> Self {
        Self {
            auth_url: GOOGLE_AUTH_URL.to_string(),
            token_url: GOOGLE_TOKEN_URL.to_string(),
            userinfo_url: GOOGLE_USERINFO_URL.to_string(),
        }
    }

    /// Custom endpoints (for local HTTP mock tests).
    pub fn custom(
        auth_url: impl Into<String>,
        token_url: impl Into<String>,
        userinfo_url: impl Into<String>,
    ) -> Self {
        Self {
            auth_url: auth_url.into(),
            token_url: token_url.into(),
            userinfo_url: userinfo_url.into(),
        }
    }
}

/// Active one-shot localhost loopback OAuth session bound to `127.0.0.1:0`.
pub struct LoopbackAuthSession {
    pub auth_url: String,
    pub redirect_uri: String,
    pub pkce: PkceChallenge,
    listener: TcpListener,
}

impl fmt::Debug for LoopbackAuthSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopbackAuthSession")
            .field("redirect_uri", &self.redirect_uri)
            .field("local_addr", &self.listener.local_addr().ok())
            .finish()
    }
}

impl LoopbackAuthSession {
    /// Returns the ephemeral `127.0.0.1:<port>` address bound by this loopback listener.
    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.listener
            .local_addr()
            .context("Failed to read loopback listener local address")
    }

    /// Waits for Google's browser redirect to `GET /callback?code=...&state=...`.
    ///
    /// Polls the non-blocking `TcpListener` every 40ms so `cancel` aborts nearly instantaneously.
    /// Non-callback browser probes (e.g. `/favicon.ico`) receive `404 Not Found` and do not
    /// prematurely terminate the wait. Validates exact CSRF `state` equality and serves a clean
    /// HTML confirmation page before returning the authorization code.
    pub fn wait_for_callback(self, cancel: Arc<AtomicBool>, timeout: Duration) -> Result<String> {
        let deadline = Instant::now() + timeout;

        loop {
            if cancel.load(Ordering::Relaxed) {
                bail!("Google sign-in cancelled");
            }
            if Instant::now() >= deadline {
                bail!(
                    "Google sign-in timed out after {}s waiting for browser callback",
                    timeout.as_secs()
                );
            }

            match self.listener.accept() {
                Ok((mut stream, _addr)) => {
                    if let Some(outcome) = handle_callback_connection(&mut stream, &self.pkce.state)
                    {
                        return outcome;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(LOOPBACK_POLL_INTERVAL);
                }
                Err(err) => {
                    return Err(err).context("Loopback OAuth listener failed to accept connection");
                }
            }
        }
    }
}

/// Starts a one-shot loopback OAuth 2.0 PKCE session bound to `127.0.0.1:0` using Google's
/// authorization endpoint.
pub fn start_loopback_session(client_id: &str, scope: DriveScope) -> Result<LoopbackAuthSession> {
    start_loopback_session_with_auth_url(GOOGLE_AUTH_URL, client_id, scope)
}

/// Starts a one-shot loopback OAuth 2.0 PKCE session with an explicit authorization base URL.
pub fn start_loopback_session_with_auth_url(
    auth_base_url: &str,
    client_id: &str,
    scope: DriveScope,
) -> Result<LoopbackAuthSession> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        bail!("Google OAuth Client ID is required to start sign-in");
    }

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .context("Failed to bind localhost loopback callback port")?;
    listener
        .set_nonblocking(true)
        .context("Failed to configure non-blocking loopback listener")?;

    let port = listener
        .local_addr()
        .context("Failed to determine bound loopback port")?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let pkce = PkceChallenge::generate();

    let mut url =
        Url::parse(auth_base_url).with_context(|| format!("Invalid OAuth auth URL: {auth_base_url}"))?;
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", scope.as_oauth_scope_string())
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &pkce.state)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent select_account");

    Ok(LoopbackAuthSession {
        auth_url: url.into(),
        redirect_uri,
        pkce,
        listener,
    })
}

/// Builds a `ureq::Agent` configured with `rustls` + `ring` (`CryptoProvider`) and WebPKI roots,
/// avoiding `aws-lc-sys` / `cmake` while supporting full TLS 1.2/1.3 HTTPS connections.
pub fn build_http_agent(timeout: Duration) -> ureq::Agent {
    static RING_PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    #[allow(deprecated)]
    let crypto = RING_PROVIDER
        .get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
        .clone();

    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(crypto)
        .build();

    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .user_agent(concat!("Rustidian/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// Exchanges a loopback authorization `code` + PKCE `code_verifier` for OAuth access & refresh tokens.
pub fn exchange_code(
    endpoints: &OAuthEndpoints,
    client_id: &str,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<OAuthTokens> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        bail!("Google OAuth Client ID is empty");
    }
    if code.trim().is_empty() {
        bail!("OAuth authorization code is empty");
    }

    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", code.trim()),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
    ];
    if let Some(secret) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }

    let agent = build_http_agent(Duration::from_secs(30));
    let mut response = agent
        .post(&endpoints.token_url)
        .send_form(form)
        .context("Failed to contact Google OAuth token endpoint")?;

    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .context("Failed to read OAuth token exchange response body")?;

    if !(200..300).contains(&status) {
        bail!(
            "OAuth token exchange failed (HTTP {status}): {}",
            extract_oauth_error_detail(&body)
        );
    }

    let parsed: TokenEndpointResponse = serde_json::from_str(&body)
        .context("Failed to parse OAuth token exchange JSON response")?;
    if parsed.access_token.trim().is_empty() {
        bail!("OAuth token response did not include an access_token");
    }

    let now = Utc::now().timestamp();
    let expires_in = parsed.expires_in.unwrap_or(3600).max(0);
    Ok(OAuthTokens {
        access_token: parsed.access_token,
        refresh_token: parsed
            .refresh_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        expires_at_unix: now.saturating_add(expires_in),
        scope: parsed.scope.unwrap_or_default(),
        email: None,
    })
}

/// Refreshes an expired access token using a stored OAuth `refresh_token`.
///
/// Preserves the existing `refresh_token` when Google omits it from the refresh response.
pub fn refresh_access_token(
    endpoints: &OAuthEndpoints,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<OAuthTokens> {
    let client_id = client_id.trim();
    let refresh_token = refresh_token.trim();
    if client_id.is_empty() {
        bail!("Google OAuth Client ID is empty");
    }
    if refresh_token.is_empty() {
        bail!("OAuth refresh token is empty");
    }

    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
    ];
    if let Some(secret) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }

    let agent = build_http_agent(Duration::from_secs(30));
    let mut response = agent
        .post(&endpoints.token_url)
        .send_form(form)
        .context("Failed to contact Google OAuth token refresh endpoint")?;

    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .context("Failed to read OAuth token refresh response body")?;

    if !(200..300).contains(&status) {
        bail!(
            "OAuth token refresh failed (HTTP {status}): {}",
            extract_oauth_error_detail(&body)
        );
    }

    let parsed: TokenEndpointResponse = serde_json::from_str(&body)
        .context("Failed to parse OAuth token refresh JSON response")?;
    if parsed.access_token.trim().is_empty() {
        bail!("OAuth refresh response did not include an access_token");
    }

    let now = Utc::now().timestamp();
    let expires_in = parsed.expires_in.unwrap_or(3600).max(0);
    let preserved_refresh = parsed
        .refresh_token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| Some(refresh_token.to_string()));

    Ok(OAuthTokens {
        access_token: parsed.access_token,
        refresh_token: preserved_refresh,
        expires_at_unix: now.saturating_add(expires_in),
        scope: parsed.scope.unwrap_or_default(),
        email: None,
    })
}

/// Fetches the signed-in Google account email address from the OAuth userinfo endpoint.
pub fn fetch_account_email(
    endpoints: &OAuthEndpoints,
    access_token: &str,
) -> Result<Option<String>> {
    if access_token.trim().is_empty() {
        bail!("Access token is empty");
    }

    let agent = build_http_agent(Duration::from_secs(20));
    let mut response = agent
        .get(&endpoints.userinfo_url)
        .header("Authorization", format!("Bearer {}", access_token.trim()))
        .call()
        .context("Failed to contact Google userinfo endpoint")?;

    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .context("Failed to read Google userinfo response body")?;

    if !(200..300).contains(&status) {
        bail!(
            "Failed to fetch Google account email (HTTP {status}): {}",
            extract_oauth_error_detail(&body)
        );
    }

    let parsed: UserInfoResponse =
        serde_json::from_str(&body).context("Failed to parse Google userinfo JSON response")?;
    Ok(parsed
        .email
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

/// Ensures `tokens` has a valid non-expiring access token, transparently refreshing if needed.
///
/// Returns `(tokens, refreshed)` where `refreshed == true` signals the caller to persist the
/// updated tokens back into GPUI's native OS Keychain via `cx.write_credentials(...)`.
pub fn ensure_valid_token(
    endpoints: &OAuthEndpoints,
    config: &OAuthConfig,
    tokens: &OAuthTokens,
) -> Result<(OAuthTokens, bool)> {
    let now = Utc::now().timestamp();
    if !tokens.is_expired_or_soon(now) {
        return Ok((tokens.clone(), false));
    }

    let refresh_token = tokens
        .refresh_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow!("Google access token expired and no refresh token is stored — please sign in again")
        })?;

    let client_id = config
        .effective_client_id()
        .ok_or_else(|| anyhow!("Google OAuth Client ID is not configured"))?;
    let client_secret = config.effective_client_secret();

    let mut refreshed = refresh_access_token(
        endpoints,
        &client_id,
        client_secret.as_deref(),
        refresh_token,
    )?;

    if refreshed.scope.trim().is_empty() {
        refreshed.scope = tokens.scope.clone();
    }
    if refreshed.email.is_none() {
        refreshed.email = tokens.email.clone();
    }

    Ok((refreshed, true))
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    email: Option<String>,
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

fn extract_oauth_error_detail(body: &str) -> String {
    if let Ok(err) = serde_json::from_str::<OAuthErrorBody>(body) {
        match (err.error, err.error_description) {
            (Some(code), Some(desc)) if !desc.trim().is_empty() => {
                return format!("{code}: {}", desc.trim());
            }
            (Some(code), _) if !code.trim().is_empty() => return code,
            (_, Some(desc)) if !desc.trim().is_empty() => return desc,
            _ => {}
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty error response".to_string()
    } else if trimmed.chars().count() > 240 {
        format!("{}...", trimmed.chars().take(237).collect::<String>())
    } else {
        trimmed.to_string()
    }
}

/// Processes one incoming HTTP connection on the loopback listener.
/// Returns `None` for non-callback paths (like `/favicon.ico`) so the listener continues waiting.
fn handle_callback_connection(
    stream: &mut TcpStream,
    expected_state: &str,
) -> Option<Result<String>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let request = match read_http_request_head(stream) {
        Ok(req) if !req.is_empty() => req,
        _ => return None,
    };

    let request_line = request.lines().next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if method != "GET" || target.is_empty() {
        let _ = write_http_response(
            stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "Method Not Allowed",
        );
        return None;
    }

    let parsed = match Url::parse(&format!("http://127.0.0.1{target}")) {
        Ok(u) => u,
        Err(_) => {
            let _ = write_http_response(
                stream,
                "400 Bad Request",
                "text/plain; charset=utf-8",
                "Invalid callback request",
            );
            return None;
        }
    };

    if parsed.path() != "/callback" {
        let _ = write_http_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "Not Found",
        );
        return None;
    }

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    let mut error_description: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => error_description = Some(v.into_owned()),
            _ => {}
        }
    }

    if let Some(err_code) = error {
        let detail = error_description
            .as_deref()
            .filter(|d| !d.trim().is_empty())
            .map(|d| format!("{err_code}: {d}"))
            .unwrap_or_else(|| err_code.clone());
        let html = render_callback_html(
            "Sign-in cancelled",
            "Google sign-in did not complete — you can close this tab and retry in Rustidian.",
            false,
        );
        let _ = write_http_response(stream, "400 Bad Request", "text/html; charset=utf-8", &html);
        return Some(Err(anyhow!("Google OAuth error: {detail}")));
    }

    match state.as_deref() {
        Some(actual) if constant_time_eq(actual.as_bytes(), expected_state.as_bytes()) => {}
        _ => {
            let html = render_callback_html(
                "Security check failed",
                "OAuth state verification failed. Please close this tab and try signing in again from Rustidian.",
                false,
            );
            let _ =
                write_http_response(stream, "400 Bad Request", "text/html; charset=utf-8", &html);
            return Some(Err(anyhow!(
                "OAuth callback state mismatch (possible CSRF); please retry sign-in"
            )));
        }
    }

    let Some(auth_code) = code.filter(|c| !c.trim().is_empty()) else {
        let html = render_callback_html(
            "Missing authorization code",
            "Google did not return an authorization code. Please close this tab and try again.",
            false,
        );
        let _ = write_http_response(stream, "400 Bad Request", "text/html; charset=utf-8", &html);
        return Some(Err(anyhow!(
            "OAuth callback did not contain an authorization code"
        )));
    };

    let html = render_callback_html(
        "Connected to Rustidian",
        "Connected to Rustidian — you can close this tab.",
        true,
    );
    let _ = write_http_response(stream, "200 OK", "text/html; charset=utf-8", &html);
    Some(Ok(auth_code))
}

fn read_http_request_head(stream: &mut TcpStream) -> Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];

    while buf.len() < MAX_CALLBACK_REQUEST_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = MAX_CALLBACK_REQUEST_BYTES - buf.len();
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n")
                    || buf.windows(2).any(|w| w == b"\n\n")
                {
                    break;
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(err.into()),
        }
    }

    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\
         \r\n\
         {body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}

fn render_callback_html(title: &str, message: &str, ok: bool) -> String {
    let accent = if ok { "#17723a" } else { "#b3122a" };
    let badge = if ok { "CONNECTED" } else { "ERROR" };
    format!(
        "<!doctype html>\
<html lang=\"en\">\
<head>\
<meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{title} — Rustidian</title>\
<style>\
body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#f7f8f9;color:#151515;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;}}\
.sheet{{width:min(440px,90vw);background:#ffffff;border:1px solid rgba(0,0,0,0.12);padding:28px 32px;}}\
.badge{{display:inline-block;font-size:11px;font-weight:600;letter-spacing:0.06em;color:{accent};border:1px solid {accent};padding:2px 8px;margin-bottom:14px;}}\
h1{{margin:0 0 8px;font-size:18px;font-weight:600;}}\
p{{margin:0;font-size:14px;line-height:1.55;color:#53575d;}}\
</style>\
</head>\
<body>\
<main class=\"sheet\">\
<div class=\"badge\">{badge}</div>\
<h1>{title}</h1>\
<p>{message}</p>\
</main>\
</body>\
</html>"
    )
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(unix)]
fn restrict_owner_only_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_owner_only_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    fn temp_test_dir(prefix: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rustidian_drive_oauth_test_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test temp dir");
        dir
    }

    #[test]
    fn pkce_rfc7636_known_test_vector() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(PkceChallenge::challenge_for_verifier(verifier), expected);

        let generated = PkceChallenge::generate();
        assert_eq!(generated.verifier.len(), 43);
        assert!(!generated.verifier.contains('='));
        assert!(!generated.verifier.contains('+'));
        assert!(!generated.verifier.contains('/'));
        assert_eq!(generated.state.len(), 32);
        assert_eq!(
            PkceChallenge::challenge_for_verifier(&generated.verifier),
            generated.challenge
        );
    }

    #[test]
    fn oauth_tokens_keychain_roundtrip_and_expiry_skew() {
        let tokens = OAuthTokens {
            access_token: "ya29.test-access-token".to_string(),
            refresh_token: Some("1//test-refresh-token".to_string()),
            expires_at_unix: 1_800_000_000,
            scope: DriveScope::AppFiles.as_oauth_scope_string().to_string(),
            email: Some("alice@example.com".to_string()),
        };

        let bytes = tokens.to_keychain_bytes().expect("serialize tokens");
        let restored = OAuthTokens::from_keychain_bytes(&bytes).expect("deserialize tokens");
        assert_eq!(restored, tokens);
        assert!(restored.can_refresh());

        // 60-second skew check
        assert!(!restored.is_expired_or_soon(1_800_000_000 - 61));
        assert!(restored.is_expired_or_soon(1_800_000_000 - 60));
        assert!(restored.is_expired_or_soon(1_800_000_000 - 5));
        assert!(restored.is_expired_or_soon(1_800_000_000 + 10));
    }

    #[test]
    fn oauth_config_persistence_env_fallback_and_no_tokens_on_disk() {
        let dir = temp_test_dir("config");
        let path = dir.join("oauth-config.json");

        let cfg = OAuthConfig {
            client_id: "12345.apps.googleusercontent.com".to_string(),
            client_secret: Some("desktop-secret".to_string()),
            scope: DriveScope::FullDrive,
            synced_folder_id: Some("folder_abc".to_string()),
            synced_folder_name: Some("Rustidian".to_string()),
        };
        cfg.save_to(&path).expect("save config");

        let raw = fs::read_to_string(&path).expect("read raw json");
        assert!(!raw.contains("access_token"));
        assert!(!raw.contains("refresh_token"));

        let loaded = OAuthConfig::load_from(&path);
        assert_eq!(loaded, cfg);

        // Env fallback fills empty client_id + client_secret, never overrides non-empty client_id
        let empty = OAuthConfig::default().with_env_values(Some("env-client-id"), Some("env-sec"));
        assert_eq!(empty.client_id, "env-client-id");
        assert_eq!(empty.client_secret.as_deref(), Some("env-sec"));

        let explicit = OAuthConfig {
            client_id: "explicit-id".to_string(),
            ..Default::default()
        }
        .with_env_values(Some("env-client-id"), Some("env-sec"));
        assert_eq!(explicit.client_id, "explicit-id");
        assert_eq!(explicit.client_secret, None);

        // Scope helpers
        assert!(DriveScope::AppFiles.as_oauth_scope_string().contains("drive.file"));
        assert!(DriveScope::AppFiles.as_oauth_scope_string().contains("userinfo.email"));
        assert!(DriveScope::FullDrive.as_oauth_scope_string().contains("/auth/drive "));
        assert!(DriveScope::AppFiles.description().contains("CASA"));
        assert!(DriveScope::AppFiles.matches_granted_scope(DriveScope::AppFiles.as_oauth_scope_string()));
        assert!(!DriveScope::FullDrive.matches_granted_scope(DriveScope::AppFiles.as_oauth_scope_string()));
        assert!(DriveScope::FullDrive.matches_granted_scope(DriveScope::FullDrive.as_oauth_scope_string()));

        let _ = fs::remove_dir_all(&dir);
    }

    fn raw_http_get(addr: SocketAddr, path_and_query: &str) -> String {
        let mut stream = TcpStream::connect(addr).expect("connect loopback");
        let req = format!(
            "GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).expect("write request");
        stream.flush().expect("flush request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        resp
    }

    #[test]
    fn loopback_valid_callback_and_favicon_ignored() {
        let session =
            start_loopback_session("test-client-id.apps.googleusercontent.com", DriveScope::AppFiles)
                .expect("start loopback session");
        let addr = session.local_addr().expect("local addr");
        let state = session.pkce.state.clone();

        // Verify generated auth_url includes PKCE S256 and loopback redirect_uri
        let parsed_auth = Url::parse(&session.auth_url).expect("parse auth url");
        let params: HashMap<String, String> = parsed_auth
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(params.get("code_challenge_method").map(String::as_str), Some("S256"));
        assert_eq!(
            params.get("code_challenge").map(String::as_str),
            Some(session.pkce.challenge.as_str())
        );
        assert_eq!(params.get("state").map(String::as_str), Some(state.as_str()));
        assert_eq!(
            params.get("redirect_uri").map(String::as_str),
            Some(session.redirect_uri.as_str())
        );

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_clone = cancel.clone();
        let handle = thread::spawn(move || {
            session.wait_for_callback(cancel_clone, Duration::from_secs(5))
        });

        // Browser often requests /favicon.ico first — server should return 404 and stay alive
        let fav_resp = raw_http_get(addr, "/favicon.ico");
        assert!(fav_resp.starts_with("HTTP/1.1 404"));

        // Send valid OAuth callback
        let cb_resp = raw_http_get(addr, &format!("/callback?code=4%2Fvalid_code_99&state={state}"));
        assert!(cb_resp.starts_with("HTTP/1.1 200 OK"));
        assert!(cb_resp.contains("Connected to Rustidian"));

        let code = handle
            .join()
            .expect("join callback thread")
            .expect("callback should succeed");
        assert_eq!(code, "4/valid_code_99");
    }

    #[test]
    fn loopback_csrf_state_mismatch_rejected() {
        let session =
            start_loopback_session("test-client-id", DriveScope::AppFiles).expect("start session");
        let addr = session.local_addr().expect("local addr");
        let cancel = Arc::new(AtomicBool::new(false));
        let handle = thread::spawn(move || session.wait_for_callback(cancel, Duration::from_secs(5)));

        let resp = raw_http_get(addr, "/callback?code=evil_code&state=wrong_state_value");
        assert!(resp.starts_with("HTTP/1.1 400"));

        let err = handle
            .join()
            .expect("join thread")
            .expect_err("CSRF mismatch must fail");
        assert!(
            err.to_string().to_lowercase().contains("state"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn loopback_error_access_denied() {
        let session =
            start_loopback_session("test-client-id", DriveScope::AppFiles).expect("start session");
        let addr = session.local_addr().expect("local addr");
        let cancel = Arc::new(AtomicBool::new(false));
        let handle = thread::spawn(move || session.wait_for_callback(cancel, Duration::from_secs(5)));

        let resp = raw_http_get(
            addr,
            "/callback?error=access_denied&error_description=User+denied+consent",
        );
        assert!(resp.starts_with("HTTP/1.1 400"));

        let err = handle
            .join()
            .expect("join thread")
            .expect_err("access_denied must fail");
        assert!(
            err.to_string().contains("access_denied"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn loopback_immediate_cancellation() {
        let session =
            start_loopback_session("test-client-id", DriveScope::AppFiles).expect("start session");
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_trigger = cancel.clone();

        let started = Instant::now();
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(60));
            cancel_trigger.store(true, Ordering::Relaxed);
        });

        let err = session
            .wait_for_callback(cancel, Duration::from_secs(10))
            .expect_err("cancelled session must error");
        trigger.join().expect("join trigger");

        assert!(
            started.elapsed() < Duration::from_millis(800),
            "cancellation took too long: {:?}",
            started.elapsed()
        );
        assert!(
            err.to_string().to_lowercase().contains("cancel"),
            "unexpected error: {err}"
        );
    }

    struct MockHttpRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: String,
    }

    fn read_mock_request(stream: &mut TcpStream) -> Option<MockHttpRequest> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut raw = Vec::new();
        let mut buf = [0u8; 2048];
        let mut header_end = None;
        let mut content_length = 0usize;

        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let head_str = String::from_utf8_lossy(&raw[..pos]);
                            for line in head_str.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        content_length = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if raw.len() >= end + content_length {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }

        let end = header_end?;
        let head = String::from_utf8_lossy(&raw[..end - 4]);
        let mut lines = head.lines();
        let req_line = lines.next()?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next()?.to_string();
        let path = parts.next()?.to_string();

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }

        let body_end = (end + content_length).min(raw.len());
        let body = String::from_utf8_lossy(&raw[end..body_end]).into_owned();
        Some(MockHttpRequest {
            method,
            path,
            headers,
            body,
        })
    }

    #[test]
    fn mock_http_token_exchange_refresh_userinfo_and_ensure_valid() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock oauth server");
        let addr = listener.local_addr().expect("mock addr");
        listener.set_nonblocking(true).expect("nonblocking");

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let seen_requests: Arc<Mutex<Vec<(String, String, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let seen_srv = seen_requests.clone();

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let Some(req) = read_mock_request(&mut stream) else {
                            continue;
                        };
                        seen_srv.lock().unwrap().push((
                            req.method.clone(),
                            req.path.clone(),
                            req.body.clone(),
                        ));

                        let (status, json) = match (req.method.as_str(), req.path.as_str()) {
                            ("POST", "/token") => {
                                let form: HashMap<String, String> =
                                    url::form_urlencoded::parse(req.body.as_bytes())
                                        .into_owned()
                                        .collect();
                                match form.get("grant_type").map(String::as_str) {
                                    Some("authorization_code") => {
                                        assert_eq!(form.get("code").map(String::as_str), Some("code_abc"));
                                        assert_eq!(
                                            form.get("code_verifier").map(String::as_str),
                                            Some("verifier_xyz")
                                        );
                                        assert_eq!(
                                            form.get("client_id").map(String::as_str),
                                            Some("cid_123")
                                        );
                                        assert_eq!(
                                            form.get("client_secret").map(String::as_str),
                                            Some("csec_456")
                                        );
                                        (
                                            "200 OK",
                                            r#"{"access_token":"access_1","refresh_token":"refresh_1","expires_in":3600,"scope":"https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/userinfo.email"}"#,
                                        )
                                    }
                                    Some("refresh_token") => {
                                        assert_eq!(
                                            form.get("refresh_token").map(String::as_str),
                                            Some("refresh_1")
                                        );
                                        // Google commonly omits refresh_token on refresh responses
                                        (
                                            "200 OK",
                                            r#"{"access_token":"access_refreshed","expires_in":3600}"#,
                                        )
                                    }
                                    _ => (
                                        "400 Bad Request",
                                        r#"{"error":"unsupported_grant_type"}"#,
                                    ),
                                }
                            }
                            ("GET", "/userinfo") => {
                                let auth = req.headers.get("authorization").map(String::as_str);
                                if auth == Some("Bearer access_1") {
                                    ("200 OK", r#"{"email":"writer@rustidian.dev"}"#)
                                } else {
                                    ("401 Unauthorized", r#"{"error":"invalid_token"}"#)
                                }
                            }
                            _ => ("404 Not Found", r#"{"error":"not_found"}"#),
                        };

                        let _ = write_http_response(
                            &mut stream,
                            status,
                            "application/json",
                            json,
                        );
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let base = format!("http://{addr}");
        let endpoints = OAuthEndpoints::custom(
            format!("{base}/auth"),
            format!("{base}/token"),
            format!("{base}/userinfo"),
        );

        // 1. Exchange code
        let mut tokens = exchange_code(
            &endpoints,
            "cid_123",
            Some("csec_456"),
            "code_abc",
            "http://127.0.0.1:9999/callback",
            "verifier_xyz",
        )
        .expect("exchange_code succeeds");
        assert_eq!(tokens.access_token, "access_1");
        assert_eq!(tokens.refresh_token.as_deref(), Some("refresh_1"));
        assert!(!tokens.is_expired_now());

        // 2. Fetch email
        let email = fetch_account_email(&endpoints, &tokens.access_token)
            .expect("fetch_account_email succeeds");
        assert_eq!(email.as_deref(), Some("writer@rustidian.dev"));
        tokens.email = email;

        // 3. ensure_valid_token when fresh -> no refresh call
        let config = OAuthConfig {
            client_id: "cid_123".to_string(),
            client_secret: Some("csec_456".to_string()),
            scope: DriveScope::AppFiles,
            ..Default::default()
        };
        let (unchanged, did_refresh) =
            ensure_valid_token(&endpoints, &config, &tokens).expect("fresh ensure_valid_token");
        assert!(!did_refresh);
        assert_eq!(unchanged.access_token, "access_1");

        // 4. ensure_valid_token when within 60s expiry skew -> refreshes & preserves refresh_token + email + scope
        let expiring = OAuthTokens {
            expires_at_unix: Utc::now().timestamp() + 30,
            ..tokens.clone()
        };
        let (refreshed, did_refresh) =
            ensure_valid_token(&endpoints, &config, &expiring).expect("refresh ensure_valid_token");
        assert!(did_refresh);
        assert_eq!(refreshed.access_token, "access_refreshed");
        assert_eq!(refreshed.refresh_token.as_deref(), Some("refresh_1"));
        assert_eq!(refreshed.email.as_deref(), Some("writer@rustidian.dev"));
        assert_eq!(refreshed.scope, tokens.scope);
        assert!(!refreshed.is_expired_now());

        stop.store(true, Ordering::Relaxed);
        server.join().expect("join mock oauth server");

        // Verify exactly 3 HTTP requests were made (exchange, userinfo, refresh — none for fresh check)
        assert_eq!(seen_requests.lock().unwrap().len(), 3);
    }
}
