use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
fn step(db: &Path, site: &str, mode: &str, events: &str, state: &str) {
    let s = TcpListener::bind("127.0.0.1:0").unwrap();
    s.set_nonblocking(true).unwrap();
    let mut child = Command::new("build/mirror_fixture")
        .arg(db)
        .env("WIKI_SITE", site)
        .env("WIKI_SPACE", "123")
        .env(
            "WIKI_PROFILE",
            if mode == "source" { "other" } else { "test" },
        )
        .env(
            "LARK_FIXTURE_PORT",
            s.local_addr().unwrap().port().to_string(),
        )
        .env("LARK_FIXTURE_OAUTH", "no")
        .spawn()
        .unwrap();
    let mut trace = String::new();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(40), "{mode} {trace}");
        let Ok((mut sock, _)) = s.accept() else {
            thread::sleep(Duration::from_millis(5));
            continue;
        };
        sock.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let headers: Vec<_> = BufReader::new(&sock)
            .lines()
            .map(Result::unwrap)
            .take_while(|x| !x.is_empty())
            .collect();
        assert!(headers.iter().any(|h| h
            .eq_ignore_ascii_case(&format!("{}: {} fixture-{site}", "authorization", "Bearer"))));
        let route = headers[0].split_whitespace().nth(1).unwrap();
        let data = if route == "/open-apis/wiki/v2/spaces/123/nodes?page_size=50" {
            trace.push('W');
            let nodes=[("N1","docx","A","origin"),("N2","docx","A","shortcut"),("N3","sheet","A","origin"),("N4","docx","B","origin")].iter().filter(|(_,k,_,_)|mode!="empty"||*k!="docx").map(|(n,k,id,t)|format!(r#"{{"space_id":"123","node_token":"{n}","obj_type":"{k}","obj_token":"{id}","node_type":"{t}","has_child":false}}"#)).collect::<Vec<_>>().join(",");
            format!(r#"{{"items":[{nodes}],"has_more":false}}"#)
        } else {
            let rest = route.strip_prefix("/open-apis/docx/v1/documents/").unwrap();
            let id = rest.split('/').next().unwrap();
            assert!(matches!(id, "A" | "B"));
            let raw = rest != id;
            trace.push(
                if raw {
                    id.to_lowercase()
                } else {
                    id.to_string()
                }
                .chars()
                .next()
                .unwrap(),
            );
            if mode == "kill" && id == "B" {
                child.kill().unwrap();
                child.wait().unwrap();
                break;
            }
            let rev = match (mode, id) {
                ("kill" | "resume" | "deny" | "drift", "A") => 2,
                ("kill" | "resume" | "deny" | "drift" | "retry" | "regress", "B") => 2,
                ("retry", "A") => 3,
                _ => 1,
            };
            if raw {
                assert_eq!(rest, format!("{id}/raw_content"));
                format!(r#"{{"content":"文'{id}{rev}"}}"#)
            } else {
                let rev = if mode == "drift" && trace.ends_with("aA") {
                    3
                } else {
                    rev
                };
                format!(
                    r#"{{"document":{{"document_id":"{id}","title":"name","revision_id":{rev}}}}}"#
                )
            }
        };
        if mode == "deny" && trace.ends_with('a') || mode == "inventory" {
            write!(sock, "HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n").unwrap();
            continue;
        }
        let body = format!(r#"{{"code":0,"data":{data}}}"#);
        write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    let code = child.wait().unwrap();
    assert_eq!(trace, events, "{mode} {code}");
    if mode != "kill" {
        assert_eq!(
            code.code(),
            Some(match mode {
                "deny" | "drift" | "regress" => 2,
                "inventory" | "source" => 1,
                _ => 0,
            })
        );
    }
    let out = loop {
        let r=Command::new(env::var_os("DUCKDB").unwrap_or_else(||"duckdb".into())).arg(db).args(["-no-agent","-list","-noheader","-c","select string_agg(document_id||revision_id||content,',' order by document_id),(select string_agg(status||coalesce(reason,''),',' order by document_id) from wiki_jobs),(select count(*) from wiki_mirror_current) from wiki_cache;"]).output().unwrap();
        if r.status.success() {
            break r;
        }
        assert!(
            mode == "kill" && start.elapsed() < Duration::from_secs(45),
            "{}",
            String::from_utf8_lossy(&r.stderr)
        );
        thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), state, "{mode}");
    println!("PASS mirror {site} {mode} {trace}");
}
fn main() {
    for site in ["feishu", "lark"] {
        let db = env::current_dir()
            .unwrap()
            .join(format!("build/mirror-{site}-{}.duckdb", std::process::id()));
        assert!(!db.exists());
        let run = |mode, events, state| step(&db, site, mode, events, state);
        let one = "A1文'A1,B1文'B1|updated,updated|2";
        run("initial", "WAaABbB", one);
        run("source", "", one);
        run("inventory", "W", one);
        run("same", "WAB", "A1文'A1,B1文'B1|unchanged,unchanged|2");
        run(
            "drift",
            "WAaABbB",
            "A1文'A1,B2文'B2|failedrevision changed,updated|1",
        );
        run(
            "deny",
            "WAaB",
            "A1文'A1,B2文'B2|failedaccess denied,unchanged|1",
        );
        run("kill", "WAaAB", "A2文'A2,B2文'B2|updated,pending|1");
        run("resume", "WAB", "A2文'A2,B2文'B2|unchanged,unchanged|2");
        run("retry", "WAaAB", "A3文'A3,B2文'B2|updated,unchanged|2");
        run(
            "regress",
            "WAB",
            "A3文'A3,B2文'B2|failedrevision regression,unchanged|1",
        );
        run("empty", "W", "A3文'A3,B2文'B2|NULL|0");
        std::fs::remove_file(db).unwrap();
    }
}
