//! Real DuckDB CALL of structured-field updates against a loopback fixture.
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};
const FIELDS: &str = r#"{"items":[{"field_id":"fld1","field_name":"tags","type":4},{"field_id":"fld2","field_name":"owners","type":11},{"field_id":"fld3","field_name":"site","type":15},{"field_id":"fld4","field_name":"linked","type":18},{"field_id":"fld5","field_name":"duplex","type":21},{"field_id":"fld6","field_name":"amount","type":2}],"has_more":false}"#;
const PAYLOAD: &str = r#"[{"record_id":"recA","fields":{"tags":["蓝","红"],"owners":[{"id":"ou_1"},{"id":"ou_2"}],"site":{"text":"主页","link":"https://example.org"},"linked":["recB","recC"],"duplex":{"link_record_ids":["recD"]}}}]"#;
const BODY: &str = r#"{"records":[{"fields":{"duplex":{"link_record_ids":["recD"]},"linked":{"link_record_ids":["recB","recC"]},"owners":[{"id":"ou_1"},{"id":"ou_2"}],"site":{"link":"https://example.org","text":"主页"},"tags":["蓝","红"]},"record_id":"recA"}]}"#;
const CLEAR: &str =
    r#"[{"record_id":"recA","fields":{"tags":[],"owners":[],"linked":[],"duplex":[]}}]"#;
const CLEAR_BODY: &str = r#"{"records":[{"fields":{"duplex":{"link_record_ids":[]},"linked":{"link_record_ids":[]},"owners":[],"tags":[]},"record_id":"recA"}]}"#;
const READBACK: &str = r#"{"records":[{"record_id":"recA","fields":{"tags":["红","蓝"],"owners":[{"id":"ou_2","name":"乙","email":"b@example.org"},{"id":"ou_1","name":"甲"}],"site":{"text":"主页","link":"https://example.org"},"linked":{"link_record_ids":["recC","recB"],"has_more":false},"duplex":{"link_record_ids":["recD"]},"amount":10}}]}"#;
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
    let key = if mode == "badkey" {
        "invalid"
    } else {
        "12345678-1234-4234-8234-123456789abc"
    };
    let payload = match mode {
        "clear" | "missing-clear" => CLEAR,
        "duplicate-id" => {
            r#"[{"record_id":"recA","fields":{"owners":[{"id":"ou_1","id":"ou_2"}]}}]"#
        }
        "unknown" => r#"[{"record_id":"recA","fields":{"missing":[]}}]"#,
        "scalar" => r#"[{"record_id":"recA","fields":{"amount":[]}}]"#,
        "badpeople" => r#"[{"record_id":"recA","fields":{"owners":[{"id":"ou_1","name":"甲"}]}}]"#,
        "badurl" => r#"[{"record_id":"recA","fields":{"site":{"text":"主页"}}}]"#,
        "badlinkdup" => r#"[{"record_id":"recA","fields":{"linked":["recB","recB"]}}]"#,
        "dupe-rec" => {
            r#"[{"record_id":"recA","fields":{"tags":["红"]}},{"record_id":"recA","fields":{"tags":["蓝"]}}]"#
        }
        "nullfield" => r#"[{"record_id":"recA","fields":{"tags":null}}]"#,
        _ => PAYLOAD,
    };
    let function =
        format!("update_{site}_base_complex_records('{url}','tbl',getvariable('payload'),'{key}')");
    let action = match mode {
        "explain" => format!("explain select * from {function}"),
        "limit" => format!("from {function} limit 0"),
        _ => format!("call {function}"),
    };
    let sql = format!("load '{file}';set variable payload='{payload}';{action};");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    let prefix = site.to_uppercase();
    child
        .env(format!("{prefix}_BASE_WRITE_URL"), &url)
        .env(format!("{prefix}_BASE_WRITE_TABLE"), "tbl")
        .env(
            format!("{prefix}_BASE_WRITE_MODE"),
            match mode {
                "disabled" => "",
                "wrongmode" => "update",
                _ => "complex-update",
            },
        )
        .env("LARK_FIXTURE_OAUTH", "no")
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
                    .strip_prefix("content-length: ")
                    .and_then(|v| v.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes).unwrap();
        let req = String::from_utf8(bytes).unwrap();
        assert!(headers.iter().any(|h| {
            let lower = h.to_ascii_lowercase();
            lower.starts_with("authorization:") && lower.ends_with(&format!("fixture-{site}"))
        }));
        let data: String = if headers[0]
            .starts_with("GET /open-apis/bitable/v1/apps/demo/tables/tbl/fields?")
        {
            events.push('F');
            assert_eq!(
                headers[0],
                "GET /open-apis/bitable/v1/apps/demo/tables/tbl/fields?page_size=100 HTTP/1.1"
            );
            FIELDS.to_string()
        } else if headers[0]
            .starts_with("POST /open-apis/bitable/v1/apps/demo/tables/tbl/records/batch_update?")
        {
            events.push('W');
            assert_eq!(
                headers[0],
                format!("POST /open-apis/bitable/v1/apps/demo/tables/tbl/records/batch_update?client_token={key} HTTP/1.1")
            );
            assert_eq!(
                req,
                if mode.ends_with("clear") {
                    CLEAR_BODY
                } else {
                    BODY
                }
            );
            r#"{"records":[{"record_id":"recA"}]}"#.to_string()
        } else {
            events.push('R');
            assert_eq!(
                headers[0],
                "POST /open-apis/bitable/v1/apps/demo/tables/tbl/records/batch_get HTTP/1.1"
            );
            assert_eq!(req, r#"{"record_ids":["recA"]}"#);
            match mode {
                "incomplete"=>READBACK.replace("false","true"),
                "missing-clear"=>r#"{"records":[{"record_id":"recA","fields":{}}]}"#.to_string(),
                "clear" => {
                    r#"{"records":[{"record_id":"recA","fields":{"tags":[],"owners":null,"linked":[],"duplex":{"link_record_ids":[]}}}]}"#
                        .to_string()
                }
                "drift" => READBACK.replace(r#""tags":["红","蓝"]"#, r#""tags":["红"]"#),
                "wrongid" => READBACK.replace("recA", "recZ"),
                "absent" => READBACK.replacen(
                    r#"{"records":"#,
                    r#"{"absent_record_ids":["recA"],"records":"#,
                    1,
                ),
                _ => READBACK.to_string(),
            }
        };
        let body = format!(r#"{{"code":0,"data":{data}}}"#);
        write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    let o = join.join().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(events, expected, "{mode}: {err}");
    if let Some(e) = error {
        assert!(!o.status.success() && err.contains(e), "{mode}: {err}")
    } else {
        assert!(o.status.success(), "{mode}: {err}");
        if expected == "FWR" {
            assert_eq!(String::from_utf8(o.stdout).unwrap().trim(), r#"1|["recA"]"#)
        }
    }
    println!("PASS complex write {mode} {events}");
}
fn main() {
    for m in ["success", "en-success", "clear"] {
        case(m, "FWR", None)
    }
    for m in ["disabled", "wrongmode"] {
        case(m, "", Some("target not enabled"))
    }
    for (m, e) in [
        ("unknown", "unknown Base field for complex update"),
        ("scalar", "unsupported complex Base field type"),
        ("badurl", "invalid complex Base records"),
        ("badlinkdup", "duplicate linked record ID"),
    ] {
        case(m, "F", Some(e))
    }
    for m in ["dupe-rec", "nullfield", "duplicate-id", "badpeople"] {
        case(m, "", Some("invalid complex Base records"))
    }
    case("badkey", "", Some("UUIDv4"));
    for m in ["drift", "wrongid", "absent", "incomplete", "missing-clear"] {
        case(m, "FWR", Some("verification failed"))
    }
    for m in ["explain", "limit"] {
        case(m, "", None)
    }
}
