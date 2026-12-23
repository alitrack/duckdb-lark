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

    let (depth, nodes) = match mode {
        "depth" => (2, 5),
        "nodes" => (3, 4),
        "zero" => (0, 5),
        "large" => (3, 10001),
        _ => (3, 5),
    };
    let limit = if mode == "limit" { "limit 0" } else { "" };
    let sql=format!("load '{file}'; select node_token,depth,title_path,token_path,node_type,resource_count from {site}_wiki_tree('123',{depth},{nodes}) order by node_token {limit}");
    let mut child = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()));
    child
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

        let suffix = match events.len() {
            0 => "",
            1 => "&page_token=p%2B",
            2 => "&parent_node_token=A",
            3 => "&parent_node_token=A&page_token=p%2B",
            4 => "&parent_node_token=B",
            5 => "&parent_node_token=C",
            _ => panic!("unexpected request"),
        };
        assert_eq!(
            headers[0],
            format!("GET /open-apis/wiki/v2/spaces/123/nodes?page_size=50{suffix} HTTP/1.1")
        );
        assert!(headers.iter().any(
            |h| h.eq_ignore_ascii_case(&format!("authorization: {} fixture-{site}", "Bearer"))
        ));
        events.push('D');
        if mode == "deny" && events.len() == 3 {
            write!(sock, "HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n").unwrap();
            continue;
        }
        let node = |n: &str,
                    parent: &str,
                    title: &str,
                    obj: &str,
                    ty: &str,
                    k: &str,
                    child: bool| {
            format!(
                r#"{{"space_id":"123","node_token":"{n}","parent_node_token":"{parent}","title":{title},"obj_type":"{ty}","obj_token":"{obj}","node_type":"{k}","has_child":{child}}}"#
            )
        };
        let (items, more) = match events.len() {
            1 if mode == "empty" => (String::new(), false),
            1 if mode == "missing" => (
                node("A", "", "null", "X", "docx", "origin", false)
                    .replace(",\"has_child\":false", ""),
                false,
            ),
            1 => (
                node("A", "", r#""文/档""#, "X", "docx", "origin", true),
                true,
            ),
            2 => (node("B", "", "null", "X", "sheet", "origin", true), false),
            3 => (String::new(), true),
            4 => (
                node(
                    if mode == "cycle" { "A" } else { "C" },
                    if mode == "wrong" { "B" } else { "A" },
                    r#""子""#,
                    "Y",
                    "bitable",
                    "origin",
                    true,
                ),
                false,
            ),
            5 => (
                node(
                    if mode == "duplicate" { "C" } else { "D" },
                    "B",
                    r#""子""#,
                    "X",
                    "docx",
                    "shortcut",
                    false,
                ),
                false,
            ),
            _ => (
                node("E", "C", r#""叶""#, "Z", "docx", "origin", false),
                false,
            ),
        };
        let tail = if more {
            r#"true,"page_token":"p+""#
        } else {
            "false"
        };
        let data = format!(r#"{{"items":[{items}],"has_more":{tail}}}"#);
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
        events.len(),
        match mode {
            "limit" | "zero" | "large" => 0,
            "empty" | "missing" => 1,
            "deny" => 3,
            "depth" | "wrong" | "cycle" => 4,
            "duplicate" => 5,
            _ => 6,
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
    println!("PASS tree {site} {mode}");
}

fn main() {
    for site in ["feishu", "lark"] {
        case(
            site,
            "tree",
            r#"A|1|["文/档"]|["A"]|origin|2
B|1|[null]|["B"]|origin|1
C|2|["文/档","子"]|["A","C"]|origin|1
D|2|[null,"子"]|["B","D"]|shortcut|2
E|3|["文/档","子","叶"]|["A","C","E"]|origin|1"#,
            None,
        );
        for m in ["empty", "limit"] {
            case(site, m, "", None);
        }
        for (m, e) in [
            ("depth", "max_depth exceeded"),
            ("nodes", "max_nodes exceeded"),
            ("zero", "max_depth must"),
            ("large", "max_nodes must"),
            ("cycle", "duplicate Wiki node"),
            ("duplicate", "duplicate Wiki node"),
            ("missing", "missing Wiki has_child"),
            ("wrong", "listing mismatch"),
            ("deny", "access denied"),
        ] {
            case(site, m, "", Some(e));
        }
    }
}
