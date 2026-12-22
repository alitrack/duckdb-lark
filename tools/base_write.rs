//! Real DuckDB CALL against a loopback fixture. Never inherit external targets.
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};
fn case(mode: &str, expected: &str, error: Option<&str>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let file = env::current_dir()
        .unwrap()
        .join("build/fixtures/lark.duckdb_extension")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");
    let (site, domain) = if mode.starts_with("en") {
        ("lark", "team.larksuite.com")
    } else {
        ("feishu", "team.feishu.cn")
    };
    let url = format!("https://{domain}/base/demo");
    let op = if mode.ends_with("update") {
        "update"
    } else {
        "create"
    };
    let key = if mode == "badkey" {
        "invalid"
    } else {
        "12345678-1234-4234-8234-123456789abc"
    };
    let one = r#"{"fields":{"amount":10,"code":"001"}}"#;
    let two = r#"{"fields":{"amount":20,"code":"002"}}"#;
    let a = r#"{"fields":{"amount":10,"code":"001"},"record_id":"recA"}"#;
    let b = r#"{"fields":{"amount":20,"code":"002"},"record_id":"recB"}"#;
    let batch = mode.contains("batch");
    let payload = match mode {
        "invalid" => "[{\"fields\":{\"x\":null}}]".into(),
        "duplicate-update" => format!("[{a},{a}]"),
        _ if op == "update" && batch => format!("[{a},{b}]"),
        _ if op == "update" => format!("[{a}]"),
        _ if batch => format!("[{one},{two}]"),
        _ => format!("[{one}]"),
    };
    let function =
        format!("{op}_{site}_base_records('{url}','tbl',getvariable('payload'),'{key}')");
    let action = match mode {
        "explain" => format!("explain select * from {function}"),
        "limit" => format!("from {function} limit 0"),
        _ => format!("call {function}"),
    };
    let sql = format!("load '{file}';set variable payload='{payload}';{action};");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    let prefix = site.to_uppercase();
    child
        .env(
            format!("{prefix}_BASE_WRITE_URL"),
            if mode == "other" {
                format!("{url}2")
            } else {
                url
            },
        )
        .env(
            format!("{prefix}_BASE_WRITE_TABLE"),
            if mode == "table" { "tbl2" } else { "tbl" },
        )
        .env(
            format!("{prefix}_BASE_WRITE_MODE"),
            if mode == "disabled" {
                ""
            } else if mode == "wrongmode" {
                "update"
            } else {
                op
            },
        )
        .env(
            "LARK_FIXTURE_OAUTH",
            if mode.contains("managed") {
                "yes"
            } else {
                "no"
            },
        );
    child
        .env(
            "LARK_FIXTURE_PORT",
            server.local_addr().unwrap().port().to_string(),
        )
        .args(["-unsigned", "-batch", "-list", "-noheader", "-c", &sql]);
    let join = thread::spawn(move || child.output().unwrap());
    let start = Instant::now();
    let mut events = String::new();
    while !join.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(20));
        let Ok((mut sock, _)) = server.accept() else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut input = BufReader::new(&sock);
        let headers: Vec<_> = input
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .take_while(|s| !s.is_empty())
            .collect();
        let n = headers
            .iter()
            .find_map(|h| {
                h.to_lowercase()
                    .strip_prefix("content-length: ")?
                    .parse::<usize>()
                    .ok()
            })
            .unwrap();
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes).unwrap();
        let req = String::from_utf8(bytes).unwrap();
        let mut status = "200 OK";
        let read = events.contains('W');
        let scope = if read { "read" } else { op };
        let body = if headers[0].starts_with("POST /oauth/v3/token ") {
            events.push('O');
            assert!(req.contains(&format!("scope=base%3Arecord%3A{scope}")));
            format!(
                r#"{{"code":0,"access_token":"synthetic-{scope}","expires_in":3600,"token_type":"Bearer","scope":"base:record:{scope}"}}"#
            )
        } else {
            let token = if mode.contains("managed") {
                format!("synthetic-{scope}")
            } else {
                format!("fixture-{site}")
            };
            assert!(headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case(&format!("authorization: Bearer {token}"))));
            let path = "POST /open-apis/bitable/v1/apps/demo/tables/tbl/records/batch_";
            let rows = if read {
                events.push('R');
                assert_eq!(headers[0], format!("{path}get HTTP/1.1"));
                assert_eq!(
                    req,
                    if batch {
                        r#"{"record_ids":["recA","recB"]}"#
                    } else {
                        r#"{"record_ids":["recA"]}"#
                    }
                );
                match mode {
                    "drift" => a.replace("001", "003"),
                    "absent" => String::new(),
                    "wrongid" => a.replace("recA", "recZ"),
                    _ if batch => format!("{b},{a}"),
                    _ => a.into(),
                }
            } else {
                events.push('W');
                assert_eq!(
                    headers[0],
                    format!("{path}{op}?client_token={key} HTTP/1.1")
                );
                assert_eq!(req, format!(r#"{{"records":{payload}}}"#));
                match mode {
                    "drop" => continue,
                    "busy" => status = "429 Too Many Requests",
                    "denied" => status = "401 Unauthorized",
                    _ => (),
                }
                match mode {
                    "partial" => String::new(),
                    "wrong-update" => a.replace("recA", "recZ"),
                    "duplicate-batch" => format!("{a},{a}"),
                    _ if batch => format!("{a},{b}"),
                    _ => a.into(),
                }
            };
            let code = if mode == "code" { 99991663 } else { 0 };
            format!(r#"{{"code":{code},"data":{{"records":[{rows}]}}}}"#)
        };
        write!(
            sock,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    let o = join.join().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!err.contains("private-marker"));
    assert_eq!(events, expected, "{mode}: {err}");
    if let Some(e) = error {
        assert!(!o.status.success() && err.contains(e), "{mode}: {err}")
    } else {
        assert!(o.status.success(), "{err}");
        if expected.ends_with('R') {
            assert_eq!(
                String::from_utf8(o.stdout).unwrap().trim(),
                if batch {
                    r#"2|["recA","recB"]"#
                } else {
                    r#"1|["recA"]"#
                }
            )
        }
    }
    println!("PASS Base write {mode} {events}");
}
fn main() {
    for m in [
        "create",
        "update",
        "batch",
        "batch-update",
        "en-create",
        "en-update",
        "en-batch",
        "en-batch-update",
    ] {
        case(m, "WR", None)
    }
    for m in ["managed", "en-managed-update"] {
        case(m, "OWOR", None)
    }
    for m in ["explain", "limit"] {
        case(m, "", None)
    }
    for m in ["disabled", "other", "table", "wrongmode"] {
        case(m, "", Some("target not enabled"))
    }
    for m in ["invalid", "duplicate-update"] {
        case(m, "", Some("invalid Base records"))
    }
    case("badkey", "", Some("UUIDv4"));
    for m in [
        "drop",
        "busy",
        "denied",
        "code",
        "partial",
        "wrong-update",
        "duplicate-batch",
    ] {
        case(m, "W", Some("unconfirmed"))
    }
    for m in ["drift", "absent", "wrongid"] {
        case(m, "WR", Some("verification failed"))
    }
}
