use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};
fn case(site: &str, mode: &str, expected: &str, error: Option<&str>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let file = env::current_dir()
        .unwrap()
        .join("build/fixtures/lark.duckdb_extension")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");

    let domain = if site == "lark" {
        "larksuite.com"
    } else {
        "feishu.cn"
    };
    let api = "/open-apis/wiki/v2/spaces";
    let query=match mode{
"spaces"|"loop"|"missing"|"dup"|"deny"|"renew"|"empty"=>format!("select space_id,name from {site}_wiki_spaces()"),
"root"=>format!("select title,has_child from {site}_wiki_nodes('123','')"),
"child"|"wrongparent"=>format!("select node_token,parent_node_token from {site}_wiki_nodes('123','P')"),
"bad"=>format!("from {site}_wiki_nodes('../x','')"),
"cross"=>format!("from resolve_{site}_wiki('https://team.{}/wiki/N')",if site=="lark"{"feishu.cn"}else{"larksuite.com"}),
"limit"=>format!("from {site}_wiki_spaces() limit 0"),
_=>format!("select node_token,obj_type,obj_token,node_type from resolve_{site}_wiki('https://team.{domain}/wiki/N?sheet=ignored#x')")};
    let sql = format!("load '{file}'; {query}");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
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
            assert!(String::from_utf8_lossy(&buf).contains("scope=wiki%3Awiki%3Areadonly"));
            let body = format!(
                r#"{{"code":0,"access_token":"synthetic-{}","expires_in":7200,"token_type":"Bearer","scope":"wiki:wiki:readonly"}}"#,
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

        let retry = events == "ADA";
        let second = events == "D";
        let path = match mode {
            "root" => "/123/nodes?page_size=50",
            "child" | "wrongparent" => "/123/nodes?page_size=50&parent_node_token=P",
            "resolve" | "mismatch" | "bitable" => "/get_node?token=N",
            _ if second => "?page_size=50&page_token=p%2B%2F%3D",
            _ => "?page_size=50",
        };
        assert_eq!(headers[0], format!("GET {api}{path} HTTP/1.1"));
        let identity = if mode == "renew" {
            format!("synthetic-{}", events.len())
        } else {
            format!("fixture-{site}")
        };
        assert!(headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&format!("authorization: {} {identity}", "Bearer"))));
        events.push('D');
        assert!(events.len() <= 4);
        if mode == "deny" || mode == "renew" && !retry {
            let status = if mode == "deny" { 403 } else { 401 };
            write!(sock, "HTTP/1.1 {status} Test\r\nConnection: close\r\n\r\n").unwrap();
            continue;
        }
        let parent = if mode == "child" { "P" } else { "" };
        let id = if mode == "mismatch" { "M" } else { "N" };
        let kind = if mode == "bitable" {
            "bitable"
        } else {
            "sheet"
        };
        let node = format!(
            r#"{{"space_id":"123","node_token":"{id}","parent_node_token":"{parent}","title":"目录","obj_type":"{kind}","obj_token":"Obj1","node_type":"shortcut","has_child":true}}"#
        );
        let data = match mode {
            "resolve" | "mismatch" | "bitable" => format!(r#"{{"node":{node}}}"#),
            "root" | "child" | "wrongparent" => format!(r#"{{"items":[{node}],"has_more":false}}"#),
            "missing" => r#"{"items":[],"has_more":true}"#.into(),
            "loop" => r#"{"items":[],"has_more":true,"page_token":"p+/="}"#.into(),
            "empty" if !second => r#"{"items":[],"has_more":true,"page_token":"p+/="}"#.into(),
            _ if second && mode != "dup" => {
                r#"{"items":[{"space_id":"456","name":"B"}],"has_more":false}"#.into()
            }
            _ if mode == "renew" || second => {
                r#"{"items":[{"space_id":"123","name":"A"}],"has_more":false}"#.into()
            }
            _ => r#"{"items":[{"space_id":"123","name":"A"}],"has_more":true,"page_token":"p+/="}"#
                .into(),
        };
        let body = format!(r#"{{"code":0,"data":{data}}}"#);
        write!(
            sock,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
    let out = join.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        events,
        match mode {
            "renew" => "ADAD",
            "spaces" | "loop" | "dup" | "empty" => "DD",
            "limit" | "cross" | "bad" => "",
            _ => "D",
        },
        "{mode} {err}"
    );
    if let Some(e) = error {
        assert!(
            !out.status.success() && err.contains(e),
            "{mode} {err} {text}"
        );
    } else {
        assert!(out.status.success(), "{mode} {err}");
        assert_eq!(text.trim(), expected);
    }
    println!("PASS wiki {site} {mode}");
}
fn main() {
    for site in ["feishu", "lark"] {
        for (mode, out) in [
            ("spaces", "123|A\n456|B"),
            ("root", "目录|true"),
            ("child", "N|P"),
            ("resolve", "N|sheet|Obj1|shortcut"),
            ("bitable", "N|bitable|Obj1|shortcut"),
            ("limit", ""),
            ("renew", "123|A"),
            ("empty", "456|B"),
        ] {
            case(site, mode, out, None);
        }
        for (mode, e) in [
            ("bad", "invalid Wiki space"),
            ("cross", "wrong site"),
            ("loop", "repeated Wiki cursor"),
            ("missing", "invalid Wiki cursor"),
            ("dup", "duplicate Wiki space"),
            ("wrongparent", "Wiki listing mismatch"),
            ("mismatch", "Wiki node mismatch"),
            ("deny", "Wiki access denied"),
        ] {
            case(site, mode, "", Some(e));
        }
    }
}
