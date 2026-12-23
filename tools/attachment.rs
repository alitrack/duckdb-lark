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
    let site = if matches!(mode, "lark" | "cross") {
        "lark"
    } else {
        "feishu"
    };
    let token = if mode == "path" { "../file" } else { "file1" };
    let size = match mode {
        "zero" => "0",
        "large" => "16777217",
        "negative" => "-1",
        "null" => "NULL",
        _ => "3",
    };
    let limit = if mode == "limit" { "limit 0" } else { "" };
    let sql=format!("load '{file}'; select size_bytes,typeof(content),hex(content) from download_{site}_base_attachment('{token}',{size}) {limit}");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    child
        .env_remove("FEISHU_BASE_ATTACHMENT_TOKEN")
        .env_remove("LARK_BASE_ATTACHMENT_TOKEN");
    if mode != "disabled" {
        child.env(
            if mode == "lark" {
                "LARK_BASE_ATTACHMENT_TOKEN"
            } else {
                "FEISHU_BASE_ATTACHMENT_TOKEN"
            },
            if mode == "wrong" { "file2" } else { token },
        );
    }
    child
        .env(
            "LARK_FIXTURE_OAUTH",
            if mode == "renew" { "yes" } else { "no" },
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
        if headers[0] == "POST /oauth/v3/token HTTP/1.1" {
            assert_eq!(mode, "renew");
            assert!(matches!(events.as_str(), "" | "AD"));
            events.push('A');
            let n: usize = headers
                .iter()
                .find_map(|h| {
                    h.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse()
                        .ok()
                })
                .unwrap();
            let mut buf = vec![0; n];
            input.read_exact(&mut buf).unwrap();
            assert!(
                String::from_utf8_lossy(&buf).contains("scope=docs%3Adocument.media%3Adownload")
            );
            let body = format!(
                r#"{{"code":0,"access_token":"synthetic-{}","expires_in":7200,"token_type":"Bearer","scope":"docs:document.media:download"}}"#,
                events.len()
            );
            write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            continue;
        }
        assert_eq!(
            headers[0],
            "GET /open-apis/drive/v1/medias/file1/download HTTP/1.1"
        );
        let identity = if mode == "renew" {
            format!("synthetic-{}", events.len())
        } else {
            format!("fixture-{site}")
        };
        assert!(headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&format!("authorization: {} {identity}", "Bearer"))));
        events.push('D');
        assert!(expected.starts_with(&events));
        if mode == "renew" && events == "AD" {
            write!(
                sock,
                "HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            continue;
        }
        let status = match mode {
            "deny" => 403,
            "redirect" => 302,
            "partial" => 206,
            "throttle" => 429,
            _ => 200,
        };
        let header = if mode == "json" {
            "Content-Type: application/json"
        } else {
            "Content-Disposition: attachment; filename=test.bin"
        };
        let body: &[u8] = match mode {
            "json" => b"{} ",
            "short" => b"ab",
            "over" => b"abcd",
            "zero" => b"",
            _ => b"\x00\xffA",
        };
        write!(
            sock,
            "HTTP/1.1 {status} Test\r\n{header}\r\nLocation: /other\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        sock.write_all(body).unwrap();
    }
    let out = join.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(events, expected, "{mode} {err}");
    if let Some(e) = error {
        assert!(
            !out.status.success() && err.contains(e),
            "{mode} {err} {text}"
        );
    } else {
        assert!(out.status.success(), "{mode} {err}");
        assert_eq!(
            text.trim(),
            match mode {
                "limit" => "",
                "zero" => "0|BLOB|",
                _ => "3|BLOB|00FF41",
            }
        );
    }
    println!("PASS attachment {mode}");
}
fn main() {
    case("renew", "ADAD", None);
    for m in ["feishu", "lark", "zero"] {
        case(m, "D", None)
    }
    case("limit", "", None);
    for m in ["disabled", "wrong", "cross"] {
        case(m, "", Some("not enabled"))
    }
    for m in ["large", "negative", "path"] {
        case(m, "", Some("invalid attachment"))
    }
    case("null", "", Some("expected attachment size"));
    for m in ["short", "over"] {
        case(m, "D", Some("size mismatch"))
    }
    case("json", "D", Some("response headers"));
    for (m, status) in [
        ("redirect", "302"),
        ("partial", "206"),
        ("deny", "403"),
        ("throttle", "429"),
    ] {
        case(m, "D", Some(&format!("attachment HTTP {status}")))
    }
}
