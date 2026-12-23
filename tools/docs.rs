use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::Command,
    thread,
    time::{Duration, Instant},
};
// Deliberately return cell blocks and text in a different order than the grid.
fn grid(mode: &str, next: bool) -> String {
    if mode == "cells-none" {
        return r#"{"items":[],"has_more":false}"#.into();
    }
    if next {
        let page = r#"{"items":[
 {"block_id":"C3","parent_id":"T","block_type":32,"children":["P3"]},
 {"block_id":"P2","parent_id":"C1","block_type":2,"text":{"elements":[{"text_run":{"content":"尾"}}]}},
 {"block_id":"P3","parent_id":"C3","block_type":27},
 {"block_id":"C1","parent_id":"T","block_type":32,"children":["P1","P2"]},
 {"block_id":"C2","parent_id":"T","block_type":32},
 {"block_id":"C4","parent_id":"T","block_type":32,"children":["P4"]}
 ],"has_more":false}"#;
        return match mode {
            "cells-parent" => page.replace(r#""parent_id":"C1""#, r#""parent_id":"C2""#),
            "cells-missing" => page.replace("P4", "P5"),
            "cells-reuse" => page.replace("P2\"]", "P1\"]"),
            "cells-orphan" => page.replace("[\n", "[{\"block_id\":\"X\",\"block_type\":32},\n"),
            _ => page.into(),
        };
    }
    let page = r#"{"items":[
 {"block_id":"P4","parent_id":"C4","block_type":2,"text":{"elements":[{"text_run":{"content":"42"}},{"mention_user":{}}]}},
 {"block_id":"T","block_type":31,"children":["C1","C2","C3","C4"],"table":{"cells":["C1","C2","C3","C4"],"property":{"row_size":2,"column_size":2,"merge_info":[{"row_span":1,"col_span":2},{"row_span":0,"col_span":0},{},{}]}}},
 {"block_id":"P1","parent_id":"C1","block_type":2,"text":{"elements":[{"text_run":{"content":"00"}},{"text_run":{"content":"1"}}]}}
 ],"has_more":true,"page_token":"a+/="}"#;
    match mode {
        "cells-size" => page.replace("row_size\":2", "row_size\":3"),
        "cells-order" => page.replacen("C2", "C3", 1),
        "cells-merge" => page.replace(",{},{}", ",{}"),
        _ => page.into(),
    }
}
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

    let link = format!("https://team.{domain}/docx/D?ignored=1");
    let query=match mode{
 "info"|"mismatch"|"zero"=>format!("select document_id,title,revision_id from {site}_doc_info('{link}')"),
 "text"|"empty"|"renew"|"deny"|"null"=>format!("select document_id,content from read_{site}_doc('{link}')"),
 "wiki"|"wrong"|"other"|"invalid"=>format!("select document_id,content from read_{site}_doc('https://team.{domain}/wiki/N')"),
 "limit"=>format!("from {site}_doc_blocks('{link}') limit 0"),
 "legacy"=>format!("from read_{site}_doc('https://team.{domain}/doc/D')"),
 "cross"=>format!("from read_{site}_doc('https://team.{}/docx/D')",if site=="lark"{"feishu.cn"}else{"larksuite.com"}),
 _=>format!("select revision_id,block_index,block_id,parent_id,block_type,children,raw_json->>'block_id' from {site}_doc_blocks('{link}') order by block_index::int")};
    let query = if mode.starts_with("cells") {
        format!("select revision_id,table_id,row_no,column_no,cell_id,cell_text,text_partial,merge_json->>'col_span' from {site}_doc_cells('{link}') order by row_no,column_no")
    } else {
        query
    };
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
        .args([
            "-unsigned",
            "-batch",
            "-list",
            "-noheader",
            "-nullvalue",
            "",
            "-c",
            &sql,
        ]);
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
            assert!(String::from_utf8_lossy(&buf).contains("scope=docx%3Adocument%3Areadonly"));
            let body = format!(
                r#"{{"code":0,"access_token":"synthetic-{}","expires_in":7200,"token_type":"Bearer","scope":"docx:document:readonly"}}"#,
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

        let api = "/open-apis/docx/v1/documents/D";
        let identity = if mode == "renew" {
            format!("synthetic-{}", events.len())
        } else {
            format!("fixture-{site}")
        };
        assert!(headers
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&format!("authorization: {} {identity}", "Bearer"))));
        let (path, data) = if matches!(mode, "wiki" | "wrong" | "other" | "invalid")
            && events.is_empty()
        {
            events.push('W');
            let ty = if mode == "wrong" { "sheet" } else { "docx" };
            let node = if mode == "other" { "Z" } else { "N" };
            let obj = if mode == "invalid" { "../D" } else { "D" };
            (
                "/open-apis/wiki/v2/spaces/get_node?token=N".into(),
                format!(
                    r#"{{"node":{{"node_token":"{node}","obj_type":"{ty}","obj_token":"{obj}"}}}}"#
                ),
            )
        } else if matches!(mode, "wiki" | "text" | "empty" | "renew" | "deny" | "null") {
            events.push('D');
            let content = match mode {
                "empty" => r#""""#,
                "null" => "null",
                _ => r#""中文\nline2""#,
            };
            (
                format!("{api}/raw_content"),
                format!(r#"{{"content":{content}}}"#),
            )
        } else if events.is_empty() {
            events.push('M');
            let doc = if mode == "mismatch" { "Z" } else { "D" };
            let rev = if mode == "zero" { 0 } else { 7 };
            (
                api.into(),
                format!(
                    r#"{{"document":{{"document_id":"{doc}","title":"标题","revision_id":{rev}}}}}"#
                ),
            )
        } else {
            let next = events == "MB";
            events.push('B');
            let suffix = if next { "&page_token=a%2B%2F%3D" } else { "" };
            let data = match mode {
                "cursor" => r#"{"items":[],"has_more":true}"#,
                "loop" => r#"{"items":[],"has_more":true,"page_token":"a+/="}"#,
                "badchild" => {
                    r#"{"items":[{"block_id":"D","block_type":1,"children":[null]}],"has_more":false}"#
                }
                "skip" if !next => r#"{"items":[],"has_more":true,"page_token":"a+/="}"#,
                "dup" if next => r#"{"items":[{"block_id":"D","block_type":1}],"has_more":false}"#,
                _ if next => {
                    r#"{"items":[{"block_id":"B","parent_id":"D","block_type":3,"heading1":{"elements":[{"text_run":{"content":"标题"}}]}}],"has_more":false}"#
                }
                _ => {
                    r#"{"items":[{"block_id":"D","parent_id":"","block_type":1,"children":["B"]}],"has_more":true,"page_token":"a+/="}"#
                }
            };
            (
                format!("{api}/blocks?page_size=100&document_revision_id=7{suffix}"),
                if mode.starts_with("cells") {
                    grid(mode, next)
                } else {
                    data.into()
                },
            )
        };
        assert_eq!(headers[0], format!("GET {path} HTTP/1.1"));
        assert!(events.len() <= 4);
        if mode == "deny"
            || mode == "renew" && events == "AD"
            || mode == "revoked" && events == "MBB"
        {
            let status = if mode == "renew" { 401 } else { 403 };
            write!(sock, "HTTP/1.1 {status} Test\r\nConnection: close\r\n\r\n").unwrap();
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
    let out = join.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        events,
        match mode {
            "cells-none" => "MB",
            m if m.starts_with("cells") => "MBB",
            "renew" => "ADAD",

            "wiki" => "WD",
            "other" | "wrong" | "invalid" => "W",
            "limit" | "cross" | "legacy" => "",
            "info" | "zero" | "mismatch" => "M",
            "cursor" | "badchild" => "MB",
            "blocks" | "loop" | "skip" | "dup" | "revoked" => "MBB",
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
    println!("PASS docs {site} {mode}");
}

fn main() {
    for site in ["feishu", "lark"] {
        for (m, out) in [
            ("info", "D|标题|7"),
            ("text", "D|中文\nline2"),
            ("wiki", "D|中文\nline2"),
            ("cells-none",""),
            ("cells","7|T|1|1|C1|001\n尾|false|2\n7|T|1|2|C2||false|0\n7|T|2|1|C3||true|\n7|T|2|2|C4|42|true|"),
            ("empty", "D|"),
            ("renew", "D|中文\nline2"),
            ("limit", ""),
            ("blocks", "7|1|D||1|[\"B\"]|D\n7|2|B|D|3||B"),
            ("skip", "7|1|B|D|3||B"),
        ] {
            case(site, m, out, None);
        }
        for (m, e) in [
            ("cells-parent", "Docs table parent mismatch"),
            ("cells-missing", "missing or reused"),
            ("cells-reuse", "missing or reused"),
            ("cells-size", "Docs table shape mismatch"),
            ("cells-order", "Docs table shape mismatch"),
            ("cells-merge", "Docs merge count mismatch"),
            ("cells-orphan", "unreferenced Docs cell"),
            ("zero", "invalid Docs revision"),
            ("mismatch", "Docs identity mismatch"),
            ("null", "invalid Docs text"),
            ("wrong", "expected matching"),
            ("other", "expected matching"),
            ("invalid", "invalid Docs identifier"),
            ("legacy", "invalid link"),
            ("cross", "wrong site"),
            ("dup", "duplicate Docs block"),
            ("cursor", "invalid Docs cursor"),
            ("loop", "repeated Docs cursor"),
            ("badchild", "invalid Docs identifier"),
            ("deny", "Docs access denied"),
            ("revoked", "Docs access denied"),
        ] {
            case(site, m, "", Some(e));
        }
    }
}
