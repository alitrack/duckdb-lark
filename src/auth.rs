//! Bounded caches per resource and site in the trusted host. No background threads.
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const READ: &str = "sheets:spreadsheet:readonly";
const FULL: &str = "sheets:spreadsheet";
#[derive(PartialEq, Eq)]
pub(crate) struct App {
    id: String,
    secret: String,
    scope: String,
    endpoint: String,
}
pub(crate) enum Auth {
    Fixed(Arc<String>),
    Managed(Arc<App>, bool),
}
struct Entry {
    app: Arc<App>,
    token: Arc<String>,
    until: Instant,
}
static CACHE: [Mutex<Option<Entry>>; 20] = [const { Mutex::new(None) }; 20];
fn slot(app: &App, lark: bool) -> &'static Mutex<Option<Entry>> {
    let resource = match app.scope.as_str() {
        "base:table:read" => 1,
        "base:field:read" => 2,
        "base:view:read" => 3,
        "base:record:read" => 4,
        "base:record:create" => 5,
        "base:record:update" => 6,
        "docs:document.media:download" => 7,
        "wiki:wiki:readonly" => 8,
        "docx:document:readonly" => 9,
        _ => 0,
    };
    &CACHE[2 * resource + lark as usize]
}

#[cfg(any(not(feature = "fixtures"), test))]
fn select(
    lark: bool,
    base: Option<&str>,
    get: impl Fn(&str) -> Option<String>,
) -> Result<Auth, String> {
    let prefix = if lark { "LARK" } else { "FEISHU" };
    let field = |name: &str| get(&format!("{prefix}_{name}")).filter(|v| !v.trim().is_empty());
    if let Some(token) = field("ACCESS_TOKEN") {
        return Ok(Auth::Fixed(Arc::new(token)));
    }
    let (Some(id), Some(secret)) = (field("APP_ID"), field("APP_SECRET")) else {
        return Err(format!("set {prefix}_ACCESS_TOKEN or both {prefix}_APP_ID and {prefix}_APP_SECRET in the trusted host environment"));
    };
    let scope = if let Some(scope) = base {
        scope.to_owned()
    } else {
        let scope = field("SHEETS_SCOPE").unwrap_or_else(|| READ.to_owned());
        if !matches!(scope.as_str(), READ | FULL) {
            return Err(format!("invalid {prefix}_SHEETS_SCOPE"));
        }
        scope
    };
    let endpoint = if lark {
        "https://accounts.larksuite.com/oauth/v3/token"
    } else {
        "https://accounts.feishu.cn/oauth/v3/token"
    }
    .to_owned();
    Ok(Auth::Managed(
        Arc::new(App {
            id,
            secret,
            scope,
            endpoint,
        }),
        lark,
    ))
}
impl Auth {
    #[cfg(not(feature = "fixtures"))]
    pub fn load(lark: bool, base: Option<&str>) -> Result<Self, String> {
        select(lark, base, |k| std::env::var(k).ok())
    }
    #[cfg(feature = "fixtures")]
    pub fn fixture(lark: bool, origin: &str, base: Option<&str>) -> Self {
        if std::env::var("LARK_FIXTURE_OAUTH").as_deref() == Ok("yes") {
            Self::Managed(
                Arc::new(App {
                    id: "fixture-id".into(),
                    secret: "fixture-secret".into(),
                    scope: if let Some(scope) = base {
                        scope
                    } else if std::env::var("LARK_FIXTURE_WRITE_SCOPE").as_deref() == Ok("yes") {
                        FULL
                    } else {
                        READ
                    }
                    .into(),
                    endpoint: format!("{origin}/oauth/v3/token"),
                }),
                lark,
            )
        } else {
            Self::Fixed(Arc::new(
                if lark {
                    "fixture-lark"
                } else {
                    "fixture-feishu"
                }
                .into(),
            ))
        }
    }
    pub fn check_write_scope(&self) -> Result<(), String> {
        if matches!(self,Self::Managed(app,_) if app.scope!=FULL) {
            return Err("write requires sheets:spreadsheet scope".into());
        }
        Ok(())
    }
    pub fn token(&self, client: &Client) -> Result<Arc<String>, String> {
        match self {
            Self::Fixed(t) => Ok(t.clone()),
            Self::Managed(app, lark) => {
                let mut slot = slot(app, *lark)
                    .lock()
                    .map_err(|_| "OAuth cache unavailable")?;
                if let Some(e) = slot
                    .as_ref()
                    .filter(|e| e.app == *app && Instant::now() < e.until)
                {
                    return Ok(e.token.clone());
                }
                *slot = None;
                let entry = exchange(client, app)?;
                let token = entry.token.clone();
                *slot = Some(entry);
                Ok(token)
            }
        }
    }
    // Late failures must not evict a newer token from another scan.
    pub fn reject(&self, used: &Arc<String>) -> bool {
        let Self::Managed(app, lark) = self else {
            return false;
        };
        if let Ok(mut slot) = slot(app, *lark).lock() {
            if slot.as_ref().is_some_and(|e| Arc::ptr_eq(used, &e.token)) {
                *slot = None;
            }
        }
        true
    }
}
fn exchange(client: &Client, app: &Arc<App>) -> Result<Entry, String> {
    let start = Instant::now();
    let res = client
        .post(&app.endpoint)
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", &app.id),
            ("client_secret", &app.secret),
            ("scope", &app.scope),
        ])
        .send()
        .map_err(|_| "OAuth transport failure")?;
    if !res.status().is_success() {
        return Err(format!(
            "OAuth HTTP {}: verify app and scope",
            res.status().as_u16()
        ));
    }
    const MAX: u64 = 65536;
    let mut bytes = Vec::new();
    res.take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "incomplete OAuth response")?;
    if bytes.len() as u64 > MAX {
        return Err("oversized OAuth response".into());
    }
    let j: Value = serde_json::from_slice(&bytes).map_err(|_| "malformed OAuth response")?;
    let (token, until) = parse(&j, &app.scope, start)?;
    if Instant::now() >= until {
        return Err("OAuth token already expired".into());
    }
    Ok(Entry {
        app: app.clone(),
        token: Arc::new(token),
        until,
    })
}
fn parse(j: &Value, scope: &str, start: Instant) -> Result<(String, Instant), String> {
    let code = j["code"].as_i64().ok_or("missing OAuth status")?;
    if code != 0 {
        return Err(format!("OAuth code {code}: verify app and scope"));
    }
    if j["token_type"].as_str() != Some("Bearer") || j["scope"].as_str() != Some(scope) {
        return Err("unexpected OAuth token type or scope".into());
    }
    let token = j["access_token"]
        .as_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("invalid OAuth token")?;
    let ttl = j["expires_in"]
        .as_u64()
        .filter(|&t| t > 0)
        .ok_or("invalid OAuth lifetime")?;
    let until = start
        .checked_add(Duration::from_secs(ttl - (ttl / 10).min(60)))
        .ok_or("OAuth lifetime overflow")?;
    Ok((token.to_owned(), until))
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn base_scope_isolation() {
        let mut slots = std::collections::HashSet::new();
        for lark in [false, true] {
            for scope in [
                "base:table:read",
                "base:field:read",
                "base:view:read",
                "base:record:read",
                "docs:document.media:download",
                "wiki:wiki:readonly",
                "docx:document:readonly",
            ] {
                let auth = select(lark, Some(scope), |k| match k.split_once('_')?.1 {
                    "APP_ID" | "APP_SECRET" => Some("fixture".to_owned()),
                    "SHEETS_SCOPE" => Some(FULL.to_owned()),
                    _ => None,
                })
                .unwrap();
                assert!(auth.check_write_scope().is_err());
                let Auth::Managed(app, site) = auth else {
                    panic!()
                };
                assert_eq!(app.scope, scope);
                assert!(slots.insert(std::ptr::from_ref(slot(&app, site))));
            }
        }
        assert_eq!(slots.len(), 14);
    }
    #[test]
    fn stale_failure_keeps_new_token() {
        let auth = select(false, None, |k| {
            matches!(k, "FEISHU_APP_ID" | "FEISHU_APP_SECRET").then(|| "test".into())
        })
        .unwrap();
        let Auth::Managed(app, _) = &auth else {
            panic!()
        };
        let current = Arc::new("reissued".to_string());
        *CACHE[0].lock().unwrap() = Some(Entry {
            app: app.clone(),
            token: current.clone(),
            until: Instant::now() + Duration::from_secs(60),
        });
        let stale = Arc::new("reissued".to_string());
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let a = Auth::Managed(app.clone(), false);
                let s = stale.clone();
                std::thread::spawn(move || a.reject(&s))
            })
            .collect();
        for job in workers {
            assert!(job.join().unwrap());
        }
        assert!(Arc::ptr_eq(
            &CACHE[0].lock().unwrap().as_ref().unwrap().token,
            &current
        ));
        assert!(auth.reject(&current));
        assert!(CACHE[0].lock().unwrap().is_none());
        assert!(!Auth::Fixed(stale).reject(&current));
    }
    #[test]
    fn precedence_and_sites() {
        let get = |k: &str| match k {
            "FEISHU_ACCESS_TOKEN" => Some("fixed".into()),
            "FEISHU_APP_ID" | "FEISHU_APP_SECRET" => Some("test".into()),
            _ => None,
        };
        assert!(matches!(select(false, None, get), Ok(Auth::Fixed(_))));
        assert!(select(true, None, get).is_err());
        assert!(select(false, None, |k| (k == "FEISHU_APP_ID").then(|| "id".into())).is_err());
    }
    #[test]
    fn scopes() {
        for (scope, ok) in [(READ, true), (FULL, true), ("drive:drive", false)] {
            let selected = select(false, None, |k| match k {
                "FEISHU_SHEETS_SCOPE" => Some(scope.into()),
                "FEISHU_APP_ID" | "FEISHU_APP_SECRET" => Some("test".into()),
                _ => None,
            });
            assert_eq!(selected.is_ok(), ok);
        }
    }
    #[test]
    fn deadlines() {
        let start = Instant::now();
        let mut j = json!({"code":0,"token_type":"Bearer","scope":READ,"access_token":"synthetic","expires_in":7200});
        for (ttl, expected) in [(7200, 7140), (90, 81), (1, 1)] {
            j["expires_in"] = json!(ttl);
            assert_eq!(
                parse(&j, READ, start).unwrap().1 - start,
                Duration::from_secs(expected)
            );
        }
        for (k, v) in [
            ("expires_in", json!(0)),
            ("code", json!(1)),
            ("scope", json!(FULL)),
            ("access_token", json!("\n")),
            ("token_type", json!(null)),
        ] {
            let mut bad = j.clone();
            bad[k] = v;
            assert!(parse(&bad, READ, start).is_err());
        }
    }
}
