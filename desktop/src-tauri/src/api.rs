//! Client for the OpenHiNotes routes an API key may call:
//! `GET /api/api-keys/current`, `POST /api/transcriptions/oneshot` (and its
//! `/correct`), and `POST /api/transcriptions/queue` for a key that may add
//! recordings to the account.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const USER_AGENT: &str = concat!("OpenHiNotes-Dictation/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDENTITY_TIMEOUT: Duration = Duration::from_secs(20);
/// The server transcribes before it answers, so this covers upload + transcription
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(300);
/// The server gives its LLM 30 seconds to check a text
pub const CORRECT_TIMEOUT: Duration = Duration::from_secs(35);
/// An hour of meeting is some 60 MB: this is for a slow line, the server
/// answers as soon as it has the file
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The scope a key needs to add a recording to its owner's account
pub const SCOPE_RECORD: &str = "record";

/// What a key is and whose it is (`GET /api/api-keys/current`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Identity {
    pub name: String,
    pub prefix: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
    pub user_email: String,
    #[serde(default)]
    pub user_display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub language: Option<String>,
}

/// A recording the server took and put in its transcription queue.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Queued {
    pub id: String,
}

/// A dictated text after the server restored the user's vocabulary in it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Corrected {
    pub text: String,
    #[serde(default)]
    pub replacements: Vec<Replacement>,
    /// Why nothing was looked for: "no_vocabulary"
    #[serde(default)]
    pub reason: Option<String>,
}

/// Words of the text and the vocabulary term that took their place.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// No server URL or no key yet
    NotConfigured(String),
    /// The server could not be reached (DNS, TLS, connection refused or cut)
    Network(String),
    /// The server was reached but did not answer in time
    Timeout(String),
    /// 401: unknown, revoked or expired key
    Unauthorized(String),
    /// 403: keys turned off, missing scope, inactive user
    Forbidden(String),
    /// Any other HTTP error
    Server { status: u16, detail: String },
    /// A 200 whose body is not what this app expects (wrong URL?)
    Unexpected(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NotConfigured(m)
            | ApiError::Network(m)
            | ApiError::Timeout(m)
            | ApiError::Unexpected(m) => f.write_str(m),
            ApiError::Unauthorized(detail) => {
                write!(f, "The server refused the API key ({detail})")
            }
            ApiError::Forbidden(detail) => f.write_str(detail),
            ApiError::Server { status, detail } => write!(f, "Server error {status}: {detail}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// Turn what the user typed into the base URL of the instance.
///
/// Accepts "notes.example", "https://notes.example/" and
/// "https://notes.example/api": all become "https://notes.example".
pub fn normalize_base_url(input: &str) -> Result<String, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("Enter the address of your OpenHiNotes server".into());
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let url = reqwest::Url::parse(&with_scheme).map_err(|e| format!("Not a valid address: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("The address must start with https:// or http://".into());
    }
    let host = url.host_str().ok_or("The address has no host name")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Do not put a user name or password in the address".into());
    }
    let mut base = format!("{}://{}", url.scheme(), host);
    if let Some(port) = url.port() {
        base.push_str(&format!(":{port}"));
    }
    let mut path = url.path().trim_end_matches('/').to_string();
    if path.ends_with("/api") {
        path.truncate(path.len() - "/api".len());
    }
    base.push_str(&path);
    Ok(base)
}

/// True when the key would travel unencrypted to another machine.
pub fn is_cleartext_remote(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    !matches!(
        url.host_str(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]")
    )
}

#[derive(Clone)]
pub struct ApiClient {
    base: String,
    key: String,
    http: reqwest::Client,
}

impl ApiClient {
    pub fn new(server_url: &str, key: &str) -> Result<Self, ApiError> {
        let base = normalize_base_url(server_url).map_err(ApiError::NotConfigured)?;
        let key = key.trim();
        if key.is_empty() {
            return Err(ApiError::NotConfigured(
                "No API key yet: create one in OpenHiNotes, Settings, API keys".into(),
            ));
        }
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| ApiError::Network(format!("Could not set up the HTTP client: {e}")))?;
        Ok(Self {
            base,
            key: key.to_string(),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    /// Check the key and learn who it belongs to.
    pub async fn identity(&self) -> Result<Identity, ApiError> {
        let response = self
            .http
            .get(format!("{}/api/api-keys/current", self.base))
            .bearer_auth(&self.key)
            .timeout(IDENTITY_TIMEOUT)
            .send()
            .await
            .map_err(|e| self.network_error(e))?;
        let response = check(response).await?;
        response
            .json::<Identity>()
            .await
            .map_err(|_| self.not_openhinotes())
    }

    /// Send one recording (a WAV file in memory) and get its text back.
    /// `language` empty = let the server detect it.
    pub async fn transcribe(&self, wav: Vec<u8>, language: &str) -> Result<Transcript, ApiError> {
        let file = reqwest::multipart::Part::bytes(wav)
            .file_name("dictation.wav")
            .mime_str("audio/wav")
            .map_err(|e| ApiError::Unexpected(e.to_string()))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", file)
            .text("diarize", "false")
            // Only the text is used: skip word alignment on the server
            .text("align", "false");
        if !language.is_empty() {
            form = form.text("language", language.to_string());
        }
        let response = self
            .http
            .post(format!("{}/api/transcriptions/oneshot", self.base))
            .bearer_auth(&self.key)
            .multipart(form)
            .timeout(TRANSCRIBE_TIMEOUT)
            .send()
            .await
            .map_err(|e| self.network_error(e))?;
        let response = check(response).await?;
        let body = response
            .json::<OneshotBody>()
            .await
            .map_err(|_| self.not_openhinotes())?;
        Ok(body.into_transcript())
    }

    /// Have the server's LLM restore the user's vocabulary in `text`. The
    /// server only ever puts vocabulary terms in place of words of the text.
    pub async fn correct(&self, text: &str, timeout: Duration) -> Result<Corrected, ApiError> {
        let response = self
            .http
            .post(format!("{}/api/transcriptions/oneshot/correct", self.base))
            .bearer_auth(&self.key)
            .json(&serde_json::json!({ "text": text }))
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| self.network_error(e))?;
        let response = check(response).await.map_err(|error| match error {
            // An OpenHiNotes from before this route
            ApiError::Server { status: 404, .. } | ApiError::Server { status: 405, .. } => {
                ApiError::Unexpected(
                    "this server cannot correct dictations yet (update OpenHiNotes)".into(),
                )
            }
            other => other,
        })?;
        response
            .json::<Corrected>()
            .await
            .map_err(|_| self.not_openhinotes())
    }

    /// Add a recording to the account of the key's owner: the server
    /// transcribes it in the background and keeps the transcript, like a
    /// recording pulled from a HiDock. The file is read as it is sent, not
    /// loaded in memory. `language` empty = let the server detect it.
    pub async fn queue_recording(
        &self,
        path: &Path,
        language: &str,
        keep_audio: bool,
    ) -> Result<Queued, ApiError> {
        let unreadable = |e: std::io::Error| {
            ApiError::Unexpected(format!("Could not read {}: {e}", path.display()))
        };
        let file = reqwest::multipart::Part::file(path)
            .await
            .map_err(unreadable)?
            .mime_str("audio/flac")
            .map_err(|e| ApiError::Unexpected(e.to_string()))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", file)
            .text("source_kind", "desktop")
            .text("keep_audio", if keep_audio { "true" } else { "false" });
        if !language.is_empty() {
            form = form.text("language", language.to_string());
        }
        let response = self
            .http
            .post(format!("{}/api/transcriptions/queue", self.base))
            .bearer_auth(&self.key)
            .multipart(form)
            .timeout(UPLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|e| self.network_error(e))?;
        let response = check(response).await.map_err(|error| match error {
            // The server's own words ("API keys are not accepted on this
            // endpoint", "... does not have the 'record' scope") do not say
            // what to do about it
            ApiError::Forbidden(detail)
                if detail.contains("not accepted") || detail.contains(SCOPE_RECORD) =>
            {
                ApiError::Forbidden(
                    "This API key may not add recordings to your account. Create one that \
                     allows it in OpenHiNotes (Settings, API keys), on a server that has \
                     the meeting recorder."
                        .into(),
                )
            }
            other => other,
        })?;
        response
            .json::<Queued>()
            .await
            .map_err(|_| self.not_openhinotes())
    }

    fn network_error(&self, e: reqwest::Error) -> ApiError {
        let host = reqwest::Url::parse(&self.base)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| self.base.clone());
        if e.is_timeout() {
            ApiError::Timeout(format!("{host} did not answer in time"))
        } else if e.is_connect() {
            ApiError::Network(format!("Could not connect to {host}: {}", root_cause(&e)))
        } else {
            ApiError::Network(format!("Request to {host} failed: {}", root_cause(&e)))
        }
    }

    fn not_openhinotes(&self) -> ApiError {
        ApiError::Unexpected(format!(
            "{} did not answer like an OpenHiNotes server: check the address",
            self.base
        ))
    }
}

/// The innermost error is the useful one ("certificate has expired",
/// "No such host is known"); reqwest's own message only says "error sending request".
fn root_cause(e: &dyn std::error::Error) -> String {
    let mut current = e;
    while let Some(next) = current.source() {
        current = next;
    }
    current.to_string()
}

#[derive(Deserialize)]
struct OneshotBody {
    #[serde(default)]
    text: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    segments: Vec<Segment>,
}

#[derive(Deserialize)]
struct Segment {
    #[serde(default)]
    text: String,
}

impl OneshotBody {
    fn into_transcript(self) -> Transcript {
        let text = if self.text.trim().is_empty() {
            self.segments
                .iter()
                .map(|s| s.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            self.text
        };
        Transcript {
            text,
            language: self.language,
        }
    }
}

/// Pass a 2xx through, turn anything else into an [`ApiError`] carrying the
/// server's own `detail` message.
async fn check(response: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    let detail = error_detail(&body)
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
    Err(match status.as_u16() {
        401 => ApiError::Unauthorized(detail),
        403 => ApiError::Forbidden(detail),
        404 => ApiError::Server {
            status: 404,
            detail: "this server has no API key support (update OpenHiNotes, or check the address)"
                .into(),
        },
        code => ApiError::Server {
            status: code,
            detail,
        },
    })
}

/// FastAPI answers `{"detail": "..."}`; validation errors carry a list instead.
fn error_detail(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    match value.get("detail")? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(items) => items.first()?.get("msg")?.as_str().map(str::to_string),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_is_normalized() {
        for (typed, expected) in [
            ("notes.example", "https://notes.example"),
            ("  https://notes.example/  ", "https://notes.example"),
            ("https://notes.example/api", "https://notes.example"),
            ("https://notes.example/api/", "https://notes.example"),
            (
                "https://notes.example:8443/hinotes/api",
                "https://notes.example:8443/hinotes",
            ),
            ("http://localhost:5173", "http://localhost:5173"),
            ("HTTPS://Notes.Example", "https://notes.example"),
        ] {
            assert_eq!(
                normalize_base_url(typed).as_deref(),
                Ok(expected),
                "{typed}"
            );
        }
    }

    #[test]
    fn bad_addresses_are_refused() {
        for typed in [
            "",
            "   ",
            "ftp://notes.example",
            "https://user:pw@notes.example",
            "https://",
        ] {
            assert!(normalize_base_url(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn cleartext_is_flagged_except_on_this_machine() {
        assert!(is_cleartext_remote("http://192.168.1.20:8000"));
        assert!(is_cleartext_remote("http://notes.example"));
        assert!(!is_cleartext_remote("https://notes.example"));
        assert!(!is_cleartext_remote("http://localhost:5173"));
        assert!(!is_cleartext_remote("http://127.0.0.1:8000"));
    }

    #[test]
    fn a_client_needs_a_server_and_a_key() {
        assert!(matches!(
            ApiClient::new("", "ohn_x"),
            Err(ApiError::NotConfigured(_))
        ));
        assert!(matches!(
            ApiClient::new("https://notes.example", "  "),
            Err(ApiError::NotConfigured(_))
        ));
        let client = ApiClient::new("notes.example/api", " ohn_x ").unwrap();
        assert_eq!(client.base_url(), "https://notes.example");
        assert_eq!(client.key, "ohn_x");
    }

    #[test]
    fn server_messages_are_extracted() {
        assert_eq!(
            error_detail(r#"{"detail":"API key expired"}"#).as_deref(),
            Some("API key expired")
        );
        assert_eq!(
            error_detail(r#"{"detail":[{"loc":["body","file"],"msg":"Field required"}]}"#)
                .as_deref(),
            Some("Field required")
        );
        assert_eq!(error_detail("<html>Bad gateway</html>"), None);
    }

    #[test]
    fn a_correction_is_read_with_or_without_its_details() {
        let full: Corrected = serde_json::from_str(
            r#"{"text": "Je relance VoxHub.", "changed": true, "reason": null, "model": "m", "seconds": 0.4,
                "replacements": [{"from": "vox up", "to": "VoxHub"}]}"#,
        )
        .unwrap();
        assert_eq!(full.text, "Je relance VoxHub.");
        assert_eq!(full.replacements.len(), 1);
        assert_eq!(full.replacements[0].to, "VoxHub");
        let bare: Corrected =
            serde_json::from_str(r#"{"text": "ok", "reason": "no_vocabulary"}"#).unwrap();
        assert!(bare.replacements.is_empty());
        assert_eq!(bare.reason.as_deref(), Some("no_vocabulary"));
    }

    #[test]
    fn text_falls_back_to_the_segments() {
        let body: OneshotBody = serde_json::from_str(
            r#"{"text":"  ","segments":[{"text":" Bonjour "},{"text":""},{"text":"à tous."}]}"#,
        )
        .unwrap();
        assert_eq!(body.into_transcript().text, "Bonjour à tous.");
        let body: OneshotBody =
            serde_json::from_str(r#"{"text":"Hello.","language":"en","duration":1.5}"#).unwrap();
        assert_eq!(
            body.into_transcript(),
            Transcript {
                text: "Hello.".into(),
                language: Some("en".into())
            }
        );
    }
}
