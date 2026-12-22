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
    let a = r#"{"record_id":"recA","fields":{"code":"001","amount":10}}"#;
    let second = r#"{"record_id":"recB","fields":{"code":"002","amount":20}}"#;
    let c = r#"{"record_id":"recC","fields":{"code":"003","amount":30}}"#;
    let payload = r#"[{"fields":{"code":"001","amount":10}},{"fields":{"code":"002","amount":20}},{"fields":{"code":"003","amount":30}}]"#;
    let input = match mode {
        "dup" => payload.replace("003", "001"),
        "blank" => payload.replace("003", " "),
        "type" => payload.replace("30", "true"),
        _ => payload.to_string(),
    };
    let args = format!("'{url}','tbl','code','{input}'");
    let preview = format!("preview_{site}_base_upsert({args})");
    let create = "12345678-1234-4234-8234-123456789abc";
    let update = "12345678-1234-4234-8234-123456789abd";
    let apply =
        format!("upsert_{site}_base_records({args},getvariable('p'),'{create}','{update}')");
    let action = if mode == "preview" {
        format!("from {preview}")
    } else {
        format!("set variable p=(select plan_id from {preview});call {apply}")
    };
    let sql = format!("load '{file}';{action};");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    let prefix = site.to_uppercase();
    child
        .env(format!("{prefix}_BASE_WRITE_URL"), url)
        .env(format!("{prefix}_BASE_WRITE_TABLE"), "tbl")
        .env(
            format!("{prefix}_BASE_WRITE_KEY"),
            if mode == "wrongkey" { "id" } else { "code" },
        )
        .env(
            format!("{prefix}_BASE_WRITE_MODE"),
            if mode == "disabled" || mode == "preview" {
                "create"
            } else {
                "upsert"
            },
        )
        .env("LARK_FIXTURE_OAUTH", "no");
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
            .unwrap_or(0);
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes).unwrap();
        let req = String::from_utf8(bytes).unwrap();
        let path = &headers[0];
        let status = "200 OK";
        let data = if path.contains("/fields?") {
            events.push('F');
            r#"{"items":[{"field_id":"fldA","field_name":"code","type":1},{"field_id":"fldB","field_name":"amount","type":2}],"has_more":false}"#.to_string()
        } else if path.contains("/records?") {
            let next = path.contains("page_token=next");
            if !next {
                events.push('R');
                let amount = if mode == "stale" && events == "FRNFR" {
                    "11"
                } else if mode == "skip" {
                    "10"
                } else {
                    "9"
                };
                let row = a.replace(":10", &format!(":{amount}"));
                format!(r#"{{"items":[{row}],"has_more":true,"page_token":"next"}}"#)
            } else {
                events.push('N');
                let row = match mode {
                    "remote" => second.replace("002", "001"),
                    "skip" => format!("{second},{c}"),
                    _ => second.into(),
                };
                format!(r#"{{"items":[{row}],"has_more":false}}"#)
            }
        } else if path.contains("batch_update") {
            events.push('U');
            assert!(path.contains(update));
            assert_eq!(
                req,
                r#"{"records":[{"fields":{"amount":10},"record_id":"recA"}]}"#
            );
            format!(r#"{{"records":[{a}]}}"#)
        } else if path.contains("batch_create") {
            events.push('C');
            assert!(path.contains(create));
            assert_eq!(
                req,
                r#"{"records":[{"fields":{"amount":30,"code":"003"}}]}"#
            );
            if mode == "partial" {
                r#"{"records":[]}"#.into()
            } else {
                format!(r#"{{"records":[{c}]}}"#)
            }
        } else {
            assert!(path.contains("batch_get"));
            let row = if events.ends_with('U') {
                assert!(req.contains("recA"));
                if mode == "verify" {
                    a.replace("001", "004")
                } else {
                    a.into()
                }
            } else {
                assert!(req.contains("recC"));
                c.into()
            };
            events.push('V');
            format!(r#"{{"records":[{row}]}}"#)
        };
        let body = format!(r#"{{"code":0,"data":{data}}}"#);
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
        let text = String::from_utf8(o.stdout).unwrap();
        let line = text.trim();
        if mode == "skip" {
            assert!(line.starts_with("0|0|3|"))
        } else {
            assert!(
                line.starts_with("1|1|1|") && line.ends_with(r#"|["update","skip","create"]"#),
                "{line}"
            )
        }
    }
    println!("PASS upsert {mode} {events}");
}
fn main() {
    for m in ["mixed", "en-mixed"] {
        case(m, "FRNFRNUVCV", None)
    }
    case("preview", "FRN", None);
    case("skip", "FRNFRN", None);
    case("dup", "", Some("duplicate input"));
    case("blank", "", Some("nonblank"));
    case("type", "F", Some("matching values"));
    case("remote", "FRN", Some("duplicate remote"));
    for m in ["disabled", "wrongkey"] {
        case(m, "FRN", Some("target not enabled"))
    }
    case("stale", "FRNFRN", Some("stale Base"));
    case("verify", "FRNFRNUV", Some("no creates attempted"));
    case("partial", "FRNFRNUVC", Some("after 1 verified updates"));
}
