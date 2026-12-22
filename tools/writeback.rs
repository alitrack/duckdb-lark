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
    let (site, domain) = if mode == "international" {
        ("lark", "team.larksuite.com")
    } else {
        ("feishu", "team.feishu.cn")
    };
    let url = format!("https://{domain}/sheets/demo");
    let prefix = site.to_uppercase();
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    for suffix in [
        "WRITE_URL",
        "WRITE_RANGE",
        "APP_ID",
        "APP_SECRET",
        "ACCESS_TOKEN",
    ] {
        child.env_remove(format!("{prefix}_{suffix}"));
    }
    if mode != "disabled" {
        child
            .env(
                format!("{prefix}_WRITE_URL"),
                if mode == "other" {
                    format!("{url}2")
                } else {
                    url.clone()
                },
            )
            .env(
                format!("{prefix}_WRITE_RANGE"),
                if mode == "range" {
                    "tab!A1:B3"
                } else {
                    "tab!A1:B2"
                },
            );
    }
    let payload = if mode == "shape" {
        "'[[1]]'"
    } else {
        "getvariable('payload')"
    };
    let function = format!("write_{site}_sheet('{url}','tab!A1:B2',{payload})");
    let action = match mode {
        "explain" => format!("explain select * from {function}"),
        "limit" => format!("from {function} limit 0"),
        _ => format!("call {function}"),
    };
    let sql=format!("load '{file}';set variable payload=(select to_json(list(json_array(id,n) order by id))::varchar from (values ('002',20),('001',10)) t(id,n));{action};");
    child
        .env(
            "LARK_FIXTURE_OAUTH",
            if matches!(mode, "managed" | "readonly") {
                "yes"
            } else {
                "no"
            },
        )
        .env(
            "LARK_FIXTURE_WRITE_SCOPE",
            if mode == "managed" { "yes" } else { "no" },
        )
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
        if headers[0].starts_with("POST /oauth/v3/token ") {
            events.push('O');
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
            assert!(String::from_utf8(bytes)
                .unwrap()
                .split('&')
                .any(|v| v == "scope=sheets%3Aspreadsheet"));
            let body = r#"{"code":0,"access_token":"synthetic","expires_in":3600,"token_type":"Bearer","scope":"sheets:spreadsheet"}"#;
            write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            continue;
        }
        let expected_token = if mode == "managed" {
            "synthetic".to_owned()
        } else {
            format!("fixture-{site}")
        };
        assert!(headers
            .iter()
            .any(|h| h.to_lowercase().strip_prefix("authorization: ")
                == Some(format!("{} {}", "bearer", expected_token).as_str())));
        let mut status = "200 OK";
        let body = if headers[0].starts_with("PUT ") {
            events.push('P');
            assert_eq!(
                headers[0],
                "PUT /open-apis/sheets/v2/spreadsheets/demo/values HTTP/1.1"
            );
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
            assert_eq!(
                String::from_utf8(bytes).unwrap(),
                r#"{"valueRange":{"range":"tab!A1:B2","values":[["001",10],["002",20]]}}"#
            );
            match mode {
                "drop" => continue,
                "busy" => status = "429 Too Many Requests",
                "denied" => status = "403 Forbidden",
                _ => {}
            }
            let ack = r#"{"code":0,"data":{"spreadsheetToken":"demo","updatedRange":"tab!A1:B2","updatedRows":2,"updatedColumns":2,"updatedCells":4,"revision":7}}"#;
            match mode {
                "partial" => ack.replace(":4", ":3"),
                "wrong" => ack.replace("demo", "other"),
                "code" => r#"{"code":99991663,"msg":"private-marker"}"#.into(),
                _ => ack.into(),
            }
        } else {
            events.push('G');
            assert_eq!(headers[0],"GET /open-apis/sheets/v2/spreadsheets/demo/values/tab!A1:B2?valueRenderOption=UnformattedValue HTTP/1.1");
            let data = r#"{"code":0,"data":{"spreadsheetToken":"demo","revision":7,"valueRange":{"majorDimension":"ROWS","range":"tab!A1:B2","values":[["001",10],["002",20]]}}}"#;
            match mode {
                "drift" => data.replace(":7", ":8"),
                "changed" => data.replace("002", "003"),
                _ => data.into(),
            }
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
        if expected.ends_with("PG") {
            assert_eq!(String::from_utf8(o.stdout).unwrap().trim(), "4|7")
        }
    }
    println!("PASS write {mode} {events}");
}
fn main() {
    for m in ["success", "international"] {
        case(m, "PG", None)
    }
    for m in ["explain", "limit"] {
        case(m, "", None)
    }
    for m in ["disabled", "other", "range"] {
        case(m, "", Some("target not enabled"))
    }
    case("shape", "", Some("shape"));
    case("managed", "OPG", None);
    case("readonly", "", Some("requires sheets:spreadsheet"));
    for m in ["partial", "wrong", "code", "busy", "denied", "drop"] {
        case(m, "P", Some("unconfirmed"))
    }
    for m in ["drift", "changed"] {
        case(m, "PG", Some("verification failed"))
    }
}
