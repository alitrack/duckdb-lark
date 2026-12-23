use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn step(
    db: &std::path::Path,
    site: &str,
    mode: &str,
    end: &str,
    floor: i32,
    pages: &[&str],
    error: &str,
    state: &str,
) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let file = env::current_dir()
        .unwrap()
        .join("build/fixtures/lark.duckdb_extension")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");

    let sql = format!(
        "load '{file}'; {}",
        std::fs::read_to_string("examples/base_checkpoint.sql").unwrap()
    );
    // Block at a fixture request after both local writes, before COMMIT.
    let crash = error == "kill-before-commit";
    let sql = if crash {
        sql.replace(
            "COMMIT;",
            &format!(
                "SELECT * FROM read_{site}_base(getenv('BASE_SYNC_URL'), 'tblBarrier'); COMMIT;"
            ),
        )
    } else {
        sql
    };
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    let url = if site == "lark" {
        "https://team.larksuite.com/base/demo"
    } else {
        "https://team.feishu.cn/base/demo"
    };
    child
        .env("BASE_SYNC_SITE", site)
        .env("BASE_SYNC_URL", url)
        .env("BASE_SYNC_TABLE", "tblDemo")
        .env("BASE_SYNC_MODE", mode)
        .env("BASE_SYNC_THROUGH", end)
        .env("LARK_FIXTURE_OAUTH", "no")
        .env(
            "LARK_FIXTURE_PORT",
            server.local_addr().unwrap().port().to_string(),
        )
        .arg(db)
        .args(["-unsigned", "-batch", "-bail", "-c", &sql]);
    let mut child = child
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut killed = false;
    let start = Instant::now();
    let mut seen = 0;
    while child.try_wait().unwrap().is_none() {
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

        if crash
            && headers[0]
                .starts_with("GET /open-apis/bitable/v1/apps/demo/tables/tblBarrier/records?")
        {
            child.kill().unwrap();
            killed = true;
            break;
        }
        let suffix = if seen == 0 { "" } else { "&page_token=p2" };
        assert_eq!(headers[0],format!("POST /open-apis/bitable/v1/apps/demo/tables/tblDemo/records/search?page_size=100{suffix} HTTP/1.1"));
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
        let body = String::from_utf8(buf).unwrap();
        if mode == "full" {
            assert!(!body.contains("filter"));
        } else {
            for (op, k) in [
                ("isGreaterEqual", floor.to_string()),
                ("isLessEqual", end.to_string()),
            ] {
                assert!(
                    body.contains(&format!(r#""operator":"{op}","value":["{k}"]"#)),
                    "{body}"
                );
            }
        }
        let items = pages[seen];
        seen += 1;
        let more = if seen < pages.len() {
            r#"true,"page_token":"p2""#
        } else {
            "false"
        };
        let response = format!(r#"{{"code":0,"data":{{"items":[{items}],"has_more":{more}}}}}"#);
        write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        )
        .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(crash, killed);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(seen, pages.len(), "{err}");
    assert!(
        out.status.success() == error.is_empty() && (killed || err.contains(error)),
        "{err}"
    );
    let check=Command::new(env::var("DUCKDB").unwrap_or("duckdb".into())).arg(db).args(["-list","-noheader","-c","select through_revision,(select string_agg(record_id||revision_no||if(missing,'?','+')||(fields->>'code'),',' order by record_id) from sync_records) from sync_progress"]).output().unwrap();
    assert!(check.status.success(), "{:?}", check.stderr);
    assert_eq!(String::from_utf8(check.stdout).unwrap().trim(), state);
    println!("PASS checkpoint {site} {mode} {end} {error} {state}");
}
fn main() {
    let a = r#"{"record_id":"a","fields":{"revision_no":1,"code":"001"}}"#;
    let b = r#"{"record_id":"b","fields":{"revision_no":1,"code":"002"}}"#;
    let c = r#"{"record_id":"a","fields":{"revision_no":2,"code":"003"}}"#;
    for site in ["feishu", "lark"] {
        let db = env::temp_dir().join(format!(
            "sync-{site}-{}-{}.duckdb",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = "1|a1+001,b1+002";
        let next = "2|a2+003,b1+002";
        step(&db, site, "delta", "1", 1, &[a, b], "", first);
        step(
            &db,
            site,
            "delta",
            "2",
            1,
            &[c, c],
            "duplicate Base ID",
            first,
        );
        step(
            &db,
            site,
            "delta",
            "2",
            1,
            &[b, c],
            "kill-before-commit",
            first,
        );
        step(&db, site, "delta", "2", 1, &[b, c], "", next);
        step(&db, site, "delta", "2", 2, &[c], "", next);
        step(
            &db,
            site,
            "delta",
            "1",
            0,
            &[],
            "checkpoint regression",
            next,
        );
        step(
            &db,
            if site == "lark" { "feishu" } else { "lark" },
            "delta",
            "3",
            0,
            &[],
            "source mismatch",
            next,
        );
        step(&db, site, "delta", "3", 2, &[a], "outside window", next);
        let empty = "3|a2+003,b1+002";
        step(&db, site, "delta", "3", 2, &[""], "", empty);
        step(
            &db,
            site,
            "full",
            "3",
            0,
            &[a],
            "revision regression",
            empty,
        );
        step(&db, site, "full", "3", 0, &[c], "", "3|a2+003,b1?002");
        step(&db, site, "full", "3", 0, &[b, c], "", empty);
        std::fs::remove_file(db).unwrap();
    }
}
