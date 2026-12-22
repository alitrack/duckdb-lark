//! Exercise the fixture build with synthetic app credentials only.
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::Duration,
};
fn case(mode: &str, expected: &[&str], failure: Option<&str>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fixture = env::current_dir()
        .unwrap()
        .join("build/fixtures/lark.duckdb_extension")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");
    let query = match mode {
        "search" => {
            r#"select record_id from search_feishu_base('https://team.feishu.cn/base/cn','tbl','{"field_names":["label"]}');"#
        }
        "base" | "base-renew" | "base-scope" => {
            "select name from feishu_base_tables('https://team.feishu.cn/base/cn');"
        }
        "base-auto" => {
            "select label from read_lark_base_auto('https://team.larksuite.com/base/en','tbl');"
        }
        "base-views" => {
            "select view_name from lark_base_views('https://team.larksuite.com/base/en','tbl');"
        }
        _ => "select title from feishu_sheets('https://team.feishu.cn/sheets/cn');",
    };
    let second = if mode == "sites" {
        "select title from lark_sheets('https://team.larksuite.com/sheets/en');"
    } else {
        query
    };
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    for prefix in ["FEISHU", "LARK"] {
        for suffix in ["APP_ID", "APP_SECRET", "ACCESS_TOKEN"] {
            child.env_remove(format!("{prefix}_{suffix}"));
        }
    }
    child
        .env("LARK_FIXTURE_PORT", port.to_string())
        .env_remove("LARK_FIXTURE_WRITE_SCOPE")
        .env("LARK_FIXTURE_OAUTH", "yes")
        .args([
            "-unsigned",
            "-batch",
            "-list",
            "-noheader",
            "-c",
            &format!("LOAD '{fixture}'; {query}{second}"),
        ]);
    let join = thread::spawn(move || child.output().unwrap());
    listener.set_nonblocking(true).unwrap();
    let mut events = Vec::new();
    let mut issued = 0;
    let started = std::time::Instant::now();
    while !join.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "OAuth test timed out"
        );
        let Ok((mut sock, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut input = BufReader::new(&sock);
        let lines: Vec<_> = input
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .take_while(|l| !l.is_empty())
            .collect();
        let mut status = "200 OK";
        let body = if lines[0].starts_with("POST /oauth/v3/token ") {
            events.push("POST");
            issued += 1;
            let n = lines
                .iter()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse::<usize>()
                        .ok()
                })
                .unwrap();
            let mut bytes = vec![0; n];
            input.read_exact(&mut bytes).unwrap();
            let form = String::from_utf8(bytes).unwrap();
            let scope = match mode {
                "base" | "base-renew" | "base-scope" => "base:table:read",
                "base-views" => "base:view:read",
                "base-auto" if issued == 1 => "base:field:read",
                "base-auto" | "search" => "base:record:read",
                _ => "sheets:spreadsheet:readonly",
            };
            let encoded = format!("scope={}", scope.replace(':', "%3A"));
            for field in [
                "grant_type=client_credentials",
                "client_id=fixture-id",
                "client_secret=fixture-secret",
                &encoded,
            ] {
                assert!(form.split('&').any(|s| s == field), "missing {field}");
            }
            let ttl = if mode == "expiry" && issued == 1 {
                1
            } else {
                3600
            };
            let scope = if mode == "base-scope" {
                "sheets:spreadsheet:readonly"
            } else {
                scope
            };
            if mode == "invalid" {
                r#"{"code":20068,"msg":"private-marker"}"#.into()
            } else {
                format!(
                    r#"{{"code":0,"access_token":"synthetic-{issued}","expires_in":{ttl},"token_type":"Bearer","scope":"{scope}"}}"#
                )
            }
        } else if mode == "search" {
            assert_eq!(lines[0],"POST /open-apis/bitable/v1/apps/cn/tables/tbl/records/search?page_size=100 HTTP/1.1");
            let mut bytes = [0; br#"{"field_names":["label"]}"#.len()];
            input.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, br#"{"field_names":["label"]}"#);
            assert!(lines
                .iter()
                .any(|l| l.ends_with(&format!("Bearer synthetic-{issued}"))));
            if issued == 1 {
                status = "401 Unauthorized"
            } else if events.len() == 3 {
                status = "429 Too Many Requests\r\nRetry-After: 0"
            }
            events.push("SEARCH");
            r#"{"code":0,"data":{"items":[{"record_id":"OK","fields":{"label":"OK"}}],"has_more":false}}"#.to_owned()
        } else if mode.starts_with("base") {
            let (path, token, item) = match mode {
                "base-auto" if events.iter().filter(|&&e| e == "GET").count() % 2 == 0 => (
                    "en/tables/tbl/fields",
                    1,
                    r#"{"field_id":"fld","field_name":"label","type":1}"#,
                ),
                "base-auto" => (
                    "en/tables/tbl/records",
                    2,
                    r#"{"record_id":"rec","fields":{"label":"OK"}}"#,
                ),
                "base-views" => (
                    "en/tables/tbl/views",
                    1,
                    r#"{"view_id":"vew","view_name":"OK","view_type":"grid"}"#,
                ),
                _ => ("cn/tables", issued, r#"{"table_id":"tbl","name":"OK"}"#),
            };
            assert!(lines[0].starts_with(&format!(
                "GET /open-apis/bitable/v1/apps/{path}?page_size=100 "
            )));
            assert!(lines.iter().any(
                |l| l.eq_ignore_ascii_case(&format!("authorization: Bearer synthetic-{token}"))
            ));
            events.push("GET");
            if mode == "base-renew" && issued == 1 {
                status = "401 Unauthorized";
            }
            format!(r#"{{"code":0,"data":{{"has_more":false,"items":[{item}]}}}}"#)
        } else {
            let doc = if mode == "sites" && !events.is_empty() && events.contains(&"GET") {
                "en"
            } else {
                "cn"
            };
            assert!(lines[0].starts_with(&format!(
                "GET /open-apis/sheets/v3/spreadsheets/{doc}/sheets/query "
            )));
            events.push("GET");
            assert!(lines.iter().any(|l| l
                .split_once(": ")
                .is_some_and(|(k, v)| k.eq_ignore_ascii_case("authorization")
                    && v == format!("Bearer synthetic-{issued}"))));
            if mode == "expiry" && issued == 1 {
                thread::sleep(Duration::from_millis(1100));
            }
            if mode == "forbidden" {
                status = "403 Forbidden";
            } else if mode == "denied" || (mode == "renew" && issued == 1) {
                status = "401 Unauthorized";
            }
            if mode == "code" && issued == 1 {
                status = "400 Bad Request";
                r#"{"code":99991663}"#.to_owned()
            } else if mode == "scope" {
                status = "400 Bad Request";
                r#"{"code":99991672}"#.to_owned()
            } else {
                r#"{"code":0,"data":{"sheets":[{"sheet_id":"tab","title":"OK"}]}}"#.to_owned()
            }
        };
        write!(
            sock,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    let out = join.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(events, expected, "{mode}");
    assert_eq!(out.status.success(), failure.is_none());
    if let Some(s) = failure {
        assert!(err.contains(s), "{err}");
    } else {
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .collect::<Vec<_>>(),
            ["OK", "OK"]
        );
    }
    for marker in ["fixture-secret", "synthetic-", "private-marker"] {
        assert!(!err.contains(marker));
    }
    println!("PASS OAuth {mode} {events:?}");
}
fn main() {
    case(
        "search",
        &["POST", "SEARCH", "POST", "SEARCH", "SEARCH", "SEARCH"],
        None,
    );
    case("base", &["POST", "GET", "GET"], None);
    case("base-views", &["POST", "GET", "GET"], None);
    case(
        "base-auto",
        &["POST", "GET", "POST", "GET", "GET", "GET"],
        None,
    );
    case("base-renew", &["POST", "GET", "POST", "GET", "GET"], None);
    case(
        "base-scope",
        &["POST"],
        Some("unexpected OAuth token type or scope"),
    );
    case("sites", &["POST", "GET", "POST", "GET"], None);
    case("code", &["POST", "GET", "POST", "GET", "GET"], None);
    case("scope", &["POST", "GET"], Some("99991672"));
    case("expiry", &["POST", "GET", "POST", "GET"], None);
    case("reuse", &["POST", "GET", "GET"], None);
    case("renew", &["POST", "GET", "POST", "GET", "GET"], None);
    case(
        "denied",
        &["POST", "GET", "POST", "GET"],
        Some("access denied"),
    );
    case("forbidden", &["POST", "GET"], Some("access denied"));
    case("invalid", &["POST"], Some("OAuth"));
}
