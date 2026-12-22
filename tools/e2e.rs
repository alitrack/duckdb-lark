//! Local HTTP contract tests. The fixtures build cannot read real credentials.
use std::{
    env,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    thread,
    time::Duration,
};
fn serve(mut socket: TcpStream, retried: &mut bool) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request: Vec<_> = BufReader::new(&socket)
        .lines()
        .map(Result::unwrap)
        .take_while(|s| !s.is_empty())
        .collect();
    let path = request[0].split_whitespace().nth(1).unwrap();
    let auth = if path.contains("/cn/") {
        "fixture-feishu"
    } else {
        "fixture-lark"
    };
    assert!(request
        .iter()
        .any(|l| l.eq_ignore_ascii_case(&format!("authorization: Bearer {auth}"))));
    let mut status = "200 OK";
    let data = if path.ends_with("/sheets/query") {
        assert!(path.starts_with("/open-apis/sheets/v3/spreadsheets/"));
        r#"{"sheets":[{"sheet_id":"tab","title":"目标","hidden":false,"index":0}]}"#.to_string()
    } else {
        assert!(path.starts_with("/open-apis/sheets/v2/spreadsheets/"));
        let (area, query) = path
            .split_once("/values/")
            .unwrap()
            .1
            .split_once('?')
            .unwrap();
        let (sheet, cells) = area.split_once('!').unwrap();
        if sheet == "deny" {
            status = "403 Forbidden";
        }
        if sheet == "busy" && !*retried {
            status = "429 Too Many Requests";
            *retried = true;
        }
        if sheet == "split" && cells == "A1:B2" {
            status = "413 Too Large";
        }
        let (start, end) = cells.split_once(':').unwrap();
        let first = start[1..].parse::<usize>().unwrap();
        let last = end[1..].parse::<usize>().unwrap();
        let revision = if sheet == "drift" && first > 1 { 8 } else { 7 };
        let values = (first..=last)
            .map(|i| match sheet {
                "tab" if cells == "A1:B3" && i == 1 => r#"["编号","实销"]"#.into(),
                "tab" if cells == "A1:B3" => format!(r#"["00{}",{}]"#, i - 1, (i - 1) * 100),
                "sales" if i == 1 => r#"["编号","金额","是否","日期","金额",null]"#.into(),
                "sales" if i == 2 => r#"["001",10,true,"2024-02-29",4,null]"#.into(),
                "sales" => r#"["002",2.5,false,"2024-03-01",3,"文本"]"#.into(),
                "late" if i == 1 => r#"["编号","价格"]"#.into(),
                "late" if i == 501 => r#"["000501","待定"]"#.into(),
                "late" => format!(r#"["{i:06}",{i}]"#),
                "tab" if i == 1 => r#"["001",100]"#.into(),
                "tab" => r#"["002",200]"#.into(),
                "raw" => {
                    assert_eq!(query, "valueRenderOption=Formula");
                    r#"["=A1+1",null]"#.into()
                }
                "short" => String::new(),
                _ => format!("[{i},{}]", if i == 1 { "null" } else { "1" }),
            })
            .collect::<Vec<String>>()
            .join(",");
        format!(
            r#"{{"revision":{revision},"valueRange":{{"majorDimension":"ROWS","range":"{area}","values":[{values}]}}}}"#
        )
    };
    let body = format!(r#"{{"code":0,"data":{data}}}"#);
    write!(socket,"HTTP/1.1 {status}\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}
fn main() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let t = thread::spawn(move || {
        let mut retried = false;
        for stream in listener.incoming() {
            serve(stream.unwrap(), &mut retried)
        }
    });
    let cn = "'https://team.feishu.cn/sheets/cn'";
    let en = "'https://team.larksuite.com/sheets/en'";
    let cases=[
 (true,format!("select 编号,实销 from read_feishu_sheet_auto({cn},'@目标!A1:B3') order by 编号"),"001,100\n002,200"),
 (false,format!("from read_lark_sheet_auto({en},'@未知!A1:B3')"),"title not found"),
 (true,format!("select count(*),max(编号) from read_lark_sheet_auto({en},'late!A1:B4100')"),"4099,004100"),
 (true,format!("select 编号,金额,是否,日期,金额_2,F from read_feishu_sheet_auto({cn},'sales!A1:F3') order by 编号"),"001,10.0,true,2024-02-29,4,missing\n002,2.5,false,2024-03-01,3,文本"),
 (true,format!("select typeof(编号),typeof(金额),typeof(是否),typeof(日期),typeof(金额_2),typeof(F) from read_lark_sheet_auto({en},'sales!A1:F3') limit 1"),"VARCHAR,DOUBLE,BOOLEAN,DATE,BIGINT,VARCHAR"),
 (true,format!("select count(*),max(编号),max(价格) from read_feishu_sheet_auto({cn},'late!A1:B501')"),"500,000501,待定"),
 (true,format!("select count(*) from read_feishu_sheet_auto({cn},'sales!A1:F1')"),"0"),
 (false,format!("from read_lark_sheet_auto({en},'drift!A1:B501')"),"revision changed"),
 (true,format!("select * from feishu_sheets({cn})"),"tab,目标,false,0"),
 (true,format!("select title from lark_sheets({en})"),"目标"),
 (true,format!("with pos(id,sales) as (values ('001',80)) select a,b::int-sales from read_feishu_sheet({cn},'tab!A1:B2') left join pos on a=id order by a"),"001,20\n002,missing"),
 (true,format!("select count(*),sum(a::int),count(b) from read_lark_sheet({en},'page!A1:B1001')"),"1001,501501,1000"),
 (true,format!("select a::JSON::VARCHAR='\"=A1+1\"',b is null from read_feishu_sheet_raw({cn},'raw!A1:B1')"),"true,true"),
 (true,format!("select count(*) from read_lark_sheet({en},'busy!A1:B1')"),"1"),
 (true,format!("select sum(a::int) from read_lark_sheet({en},'split!A1:B2')"),"3"),
 (false,format!("create temp table partial as from read_lark_sheet({en},'drift!A1:B501')"),"revision changed"),
 (false,format!("from read_lark_sheet({en},'short!A1:B1')"),"incomplete row count"),
 (false,format!("from read_lark_sheet({en},'deny!A1:B1')"),"access denied"),
 (false,format!("from read_lark_sheet({cn},'tab!A1:B2')"),"wrong site"),
 (false,"from read_lark_sheet(NULL,'tab!A1:B2')".into(),"non-null"),
 (false,format!("from read_lark_sheet({en},'tab!A1:B999999')"),"cell count"),
 ];
    let fixture = env::current_dir()
        .unwrap()
        .join("build/fixtures/lark.duckdb_extension")
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");
    for (ok, sql, expected) in &cases {
        let out = Command::new(env::var("DUCKDB").unwrap_or("duckdb".into()))
            .args([
                "-unsigned",
                "-batch",
                "-list",
                "-separator",
                ",",
                "-noheader",
                "-nullvalue",
                "missing",
                "-c",
                &format!("LOAD '{fixture}'; {sql}"),
            ])
            .env("LARK_FIXTURE_PORT", port.to_string())
            .env_remove("LARK_FIXTURE_OAUTH")
            .env_remove("FEISHU_APP_SECRET")
            .env_remove("LARK_APP_SECRET")
            .env_remove("LARK_ACCESS_TOKEN")
            .env_remove("FEISHU_ACCESS_TOKEN")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !t.is_finished()
                && out.status.success() == *ok
                && if *ok {
                    stdout.trim() == *expected
                } else {
                    out.status.code() == Some(1) && stderr.contains(expected)
                },
            "{sql}: {stdout} {stderr}"
        );
        println!("PASS {sql}");
    }
    println!("{} SQL cases passed", cases.len());
}
