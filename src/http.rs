use crate::auth::Auth;
use reqwest::{blocking::Client, redirect::Policy, StatusCode};
use serde_json::Value;
use std::{io::Read, time::Duration};

pub enum Failure {
    Large,
    Other(String),
}
impl From<&str> for Failure {
    fn from(s: &str) -> Self {
        Self::Other(s.into())
    }
}
pub struct Api {
    client: Client,
    origin: String,
    auth: Auth,
}
impl Api {
    pub fn new(lark: bool) -> Result<Self, String> {
        Self::connect(lark, None)
    }
    pub fn base(lark: bool, scope: &'static str) -> Result<Self, String> {
        Self::connect(lark, Some(scope))
    }
    fn connect(lark: bool, base: Option<&str>) -> Result<Self, String> {
        #[cfg(not(feature = "fixtures"))]
        let (origin, auth) = (
            if lark {
                "https://open.larksuite.com"
            } else {
                "https://open.feishu.cn"
            }
            .to_owned(),
            Auth::load(lark, base)?,
        );
        #[cfg(feature = "fixtures")]
        let (origin, auth) = {
            let port = std::env::var("LARK_FIXTURE_PORT")
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or("fixture port missing")?;
            let origin = format!("http://127.0.0.1:{port}");
            let auth = Auth::fixture(lark, &origin, base);
            (origin, auth)
        };
        let client = Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .redirect(Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| {
                if base.is_some() {
                    "cannot initialize Base client"
                } else {
                    "cannot initialize Sheets client"
                }
            })?;
        Ok(Self {
            client,
            origin,
            auth,
        })
    }
    // Never route a mutation through the GET refresh/retry loop.
    pub fn put_once(&self, path: &str, body: Vec<u8>) -> Result<Value, String> {
        self.auth.check_write_scope()?;
        self.send_once(reqwest::Method::PUT, path, body, 65536)
    }
    pub fn base_post(
        lark: bool,
        scope: &'static str,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Value, String> {
        Self::base(lark, scope)?.send_once(reqwest::Method::POST, path, body, 12 * 1024 * 1024)
    }
    fn send_once(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Vec<u8>,
        limit: usize,
    ) -> Result<Value, String> {
        let token = self.auth.token(&self.client)?;
        let unknown = "write unconfirmed; inspect the destination before retrying";
        let res = self
            .client
            .request(method, format!("{}{path}", self.origin))
            .bearer_auth(token.as_str())
            .header("content-type", "application/json; charset=utf-8")
            .body(body)
            .send()
            .map_err(|_| unknown)?;
        if !res.status().is_success() {
            return Err(format!("{unknown} (HTTP {})", res.status().as_u16()));
        }
        let mut bytes = Vec::new();
        res.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unknown)?;
        if bytes.len() > limit {
            return Err(unknown.into());
        }
        let mut reply: Value = serde_json::from_slice(&bytes).map_err(|_| unknown)?;
        let code = reply["code"].as_i64().ok_or(unknown)?;
        if code != 0 {
            return Err(format!("{unknown} (API code {code})"));
        }
        reply
            .get_mut("data")
            .map(Value::take)
            .ok_or_else(|| unknown.into())
    }
    // Only the trusted host selects the media object. Never follow record URLs.
    pub fn attachment(lark: bool, file: &str, size: i64) -> Result<Vec<u8>, String> {
        if !crate::base::valid_id(file) || !(0..=16_777_216).contains(&size) {
            return Err("invalid attachment token or size (0-16777216)".into());
        }
        let key = if lark {
            "LARK_BASE_ATTACHMENT_TOKEN"
        } else {
            "FEISHU_BASE_ATTACHMENT_TOKEN"
        };
        if std::env::var(key).as_deref() != Ok(file) {
            return Err("attachment not enabled for this site and token".into());
        }
        let api = Self::base(lark, "docs:document.media:download")?;
        let url = format!("{}/open-apis/drive/v1/medias/{file}/download", api.origin);
        for attempt in 0..2 {
            let token = api.auth.token(&api.client)?;
            let response = api
                .client
                .get(&url)
                .bearer_auth(token.as_str())
                .send()
                .map_err(|_| "attachment transport failure")?;
            if response.status() == StatusCode::UNAUTHORIZED
                && attempt == 0
                && api.auth.reject(&token)
            {
                continue;
            }
            if response.status() != StatusCode::OK {
                return Err(format!("attachment HTTP {}", response.status().as_u16()));
            }
            if !response
                .headers()
                .get("content-disposition")
                .is_some_and(|v| !v.is_empty())
                || response.headers().contains_key("content-range")
                || response.headers().contains_key("content-encoding")
            {
                return Err("invalid attachment response headers".into());
            }
            let size = size as u64;
            if response.content_length().is_some_and(|n| n != size) {
                return Err("attachment size mismatch".into());
            }
            let mut bytes = Vec::new();
            response
                .take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "attachment read failure")?;
            if bytes.len() as u64 != size {
                return Err("attachment size mismatch".into());
            }
            return Ok(bytes);
        }
        Err("attachment authentication failure".into())
    }
    pub fn get(&self, path: &str) -> Result<Value, Failure> {
        self.read(path, None)
    }
    // Only records/search may replay a read-only POST. Mutations stay in send_once.
    pub fn search(&self, path: &str, body: &[u8]) -> Result<Value, Failure> {
        if !path
            .split('?')
            .next()
            .is_some_and(|p| p.ends_with("/records/search"))
        {
            return Err("invalid search path".into());
        }
        self.read(path, Some(body))
    }
    fn read(&self, path: &str, search: Option<&[u8]>) -> Result<Value, Failure> {
        const MAX: u64 = 12 * 1024 * 1024;
        let mut refreshed = false;
        let mut attempt = 0;
        loop {
            let token = self.auth.token(&self.client).map_err(Failure::Other)?;
            let url = format!("{}{path}", self.origin);
            let req = match search {
                None => self.client.get(url),
                Some(body) => self
                    .client
                    .post(url)
                    .header("content-type", "application/json; charset=utf-8")
                    .body(body.to_vec()),
            };
            let res = req
                .bearer_auth(token.as_str())
                .send()
                .map_err(|_| "Sheets transport failure")?;
            match res.status() {
                StatusCode::TOO_MANY_REQUESTS if attempt < 2 => {
                    let delay = res
                        .headers()
                        .get("retry-after")
                        .and_then(|s| s.to_str().ok()?.parse::<u64>().ok())
                        .unwrap_or(1 << attempt);
                    if delay > 10 {
                        return Err("Sheets retry delay exceeds 10 seconds".into());
                    }
                    attempt += 1;
                    std::thread::sleep(Duration::from_secs(delay));
                    continue;
                }
                StatusCode::PAYLOAD_TOO_LARGE => return Err(Failure::Large),
                StatusCode::UNAUTHORIZED if self.auth.reject(&token) && !refreshed => {
                    refreshed = true;
                    continue;
                }
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    return Err(
                        "Sheets access denied: verify token, scope and document sharing".into(),
                    )
                }
                status if !status.is_success() && status != StatusCode::BAD_REQUEST => {
                    return Err(Failure::Other(format!("Sheets HTTP {}", status.as_u16())))
                }
                _ => {}
            }
            let bad_request = res.status() == StatusCode::BAD_REQUEST;
            let mut bytes = Vec::new();
            res.take(MAX + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "incomplete Sheets response")?;
            if bytes.len() as u64 > MAX {
                return Err(Failure::Large);
            }
            let mut json: Value =
                serde_json::from_slice(&bytes).map_err(|_| "malformed Sheets JSON")?;
            let code = json["code"].as_i64().ok_or("missing Sheets status")?;
            if code == 99991663 && self.auth.reject(&token) && !refreshed {
                refreshed = true;
                continue;
            }
            if bad_request && code == 0 {
                return Err("Sheets HTTP 400".into());
            }
            if code != 0 {
                return Err(Failure::Other(format!("Sheets API code {code}")));
            }
            if !json["data"].is_object() {
                return Err("missing Sheets data".into());
            }
            return Ok(json["data"].take());
        }
    }
}
