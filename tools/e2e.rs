//! Local HTTP contract tests. The fixtures build cannot read real credentials.
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    thread,
    time::Duration,
};
const SEARCH: &str = r#"{"field_names":["金额","编号"],"filter":{"conjunction":"and","conditions":[{"field_name":"状态","operator":"is","value":["已付"]}]},"sort":[{"field_name":"金额","desc":true}]}"#;
fn serve(mut socket: TcpStream, retried: &mut bool, sync_step: &mut usize) {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut input = BufReader::new(&socket);
    let request: Vec<_> = input
        .by_ref()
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
    let data = if path.starts_with("/open-apis/bitable/v1/apps/") {
        if path.contains("/records/search?") {
            assert!(request[0].starts_with("POST "));
            let n: usize = request
                .iter()
                .find_map(|h| {
                    h.to_lowercase()
                        .strip_prefix("content-length: ")?
                        .parse()
                        .ok()
                })
                .unwrap();
            let mut bytes = vec![0; n];
            input.read_exact(&mut bytes).unwrap();
            let body = String::from_utf8(bytes).unwrap();
            if path.contains("/tblSync/") {
                assert_eq!(
                    path,
                    "/open-apis/bitable/v1/apps/cn/tables/tblSync/records/search?page_size=100"
                );
                let floor = [1, 2, 3][*sync_step];
                *sync_step += 1;
                assert_eq!(body, r#"{"field_names":["revision_no","code","amount"],"filter":{"conjunction":"and","conditions":[{"field_name":"revision_no","operator":"isGreaterEqual","value":["N"]}]}}"#.replace(r#""N""#,&format!(r#""{floor}""#)));
                let items = match floor {
                    1 => {
                        r#"[{"record_id":"recA","fields":{"revision_no":2,"code":"001","amount":10}}]"#
                    }
                    _ => {
                        r#"[{"record_id":"recA","fields":{"revision_no":3,"code":"001","amount":20}},{"record_id":"recB","fields":{"revision_no":3,"code":"002","amount":30}}]"#
                    }
                };
                let response =
                    format!(r#"{{"code":0,"data":{{"items":{items},"has_more":false}}}}"#);
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                )
                .unwrap();
                return;
            }
            if path.contains("/tblTyped/") {
                assert_eq!(body, SEARCH)
            } else {
                assert_eq!(body, r#"{"field_names":["编号"]}"#)
            }
        } else {
            assert!(request[0].starts_with("GET "));
        }
        let route = path.strip_prefix("/open-apis/bitable/v1/apps/").unwrap();
        match route {
            "cn/tables/tblComplex/fields?page_size=100" | "en/tables/tblComplex/fields?page_size=100" => r#"{"items":[{"field_id":"fld0","field_name":"人员","type":11},{"field_id":"fld1","field_name":"标签","type":4},{"field_id":"fld2","field_name":"附件","type":17},{"field_id":"fld3","field_name":"网站","type":15},{"field_id":"fld4","field_name":"关联","type":18},{"field_id":"fld5","field_name":"备注","type":1},{"field_id":"fld6","field_name":"反向","type":21},{"field_id":"fld7","field_name":"金额","type":2},{"field_id":"fld8","field_name":"坏","type":17},{"field_id":"fld9","field_name":"空","type":4}],"has_more":false}"#,
            "cn/tables/tblComplex/records?page_size=100" | "en/tables/tblComplex/records?page_size=100" => r#"{"items":[{"record_id":"rec1","fields":{"人员":[{"id":"u1","name":"甲"},{"id":"u2","name":"乙"}],"标签":["蓝","红"],"附件":[{"name":"a.csv","file_token":"file1","size":123,"type":"text/csv"}],"网站":{"link":"https://example.org","text":"主页"},"关联":{"link_record_ids":["rec8","rec9"]},"备注":[{"type":"text","text":"00"},{"type":"text","text":"1"}],"反向":["rec2"],"坏":[{"size":-1,"file_token":"file2"}],"空":[]}}],"has_more":true,"page_token":"next"}"#,
            "cn/tables/tblComplex/records?page_size=100&page_token=next" | "en/tables/tblComplex/records?page_size=100&page_token=next" => r#"{"items":[{"record_id":"rec2","fields":{"标签":["蓝"],"备注":"002","人员":null}}],"has_more":false}"#,
            "cn/tables/tblTyped/records/search?page_size=100" | "en/tables/tblTyped/records/search?page_size=100" => r#"{"items":[{"record_id":"rec1","fields":{"编号":"001","金额":20}}],"has_more":true,"page_token":"p+/=","total":2}"#,
            "cn/tables/tblTyped/records/search?page_size=100&page_token=p%2B%2F%3D" | "en/tables/tblTyped/records/search?page_size=100&page_token=p%2B%2F%3D" => r#"{"items":[{"record_id":"rec2","fields":{"编号":"002","金额":10}}],"has_more":false,"total":2}"#,
            "cn/tables/tblLeak/records/search?page_size=100"=>r#"{"items":[{"record_id":"rec1","fields":{"金额":10}}],"has_more":false}"#,
            "en/tables/tblNone/records/search?page_size=100"=>r#"{"items":[],"has_more":false,"total":0}"#,
            "cn/tables/tblA/views?page_size=100" | "en/tables/tblA/views?page_size=100" => r#"{"items":[{"view_id":"vewA","view_name":"已发货","view_type":"grid"}],"has_more":false}"#,
            "cn/tables/tblA/records?page_size=100&view_id=vewA" | "en/tables/tblA/records?page_size=100&view_id=vewA" => r#"{"items":[{"record_id":"rec1","fields":{"编号":"001"}}],"has_more":true,"page_token":"x+"}"#,
            "cn/tables/tblA/records?page_size=100&view_id=vewA&page_token=x%2B" | "en/tables/tblA/records?page_size=100&view_id=vewA&page_token=x%2B" => r#"{"items":[{"record_id":"rec3","fields":{"编号":"003"}}],"has_more":false}"#,
            "cn/tables/tblTyped/fields?page_size=100" | "en/tables/tblTyped/fields?page_size=100" => r#"{"items":[{"field_id":"a","field_name":"编号","type":1},{"field_id":"b","field_name":"金额","type":2},{"field_id":"c","field_name":"已付","type":7},{"field_id":"d","field_name":"日期","type":5},{"field_id":"e","field_name":"标签","type":4},{"field_id":"f","field_name":"record_id","type":1}],"has_more":false}"#,
            "cn/tables/tblTyped/records?page_size=100" | "en/tables/tblTyped/records?page_size=100" => r#"{"items":[{"record_id":"rec4","fields":{"编号":"001","金额":2.5,"已付":true,"日期":1234567890000,"标签":["甲","乙"],"record_id":"own"}},{"record_id":"rec5","fields":{"编号":"002","金额":3}}],"has_more":false}"#,
            "cn/tables/tblTyped/records?page_size=100&view_id=vewA" => r#"{"items":[{"record_id":"rec7","fields":{"编号":"007","金额":4}}],"has_more":false}"#,
            "cn/tables?page_size=100" | "en/tables?page_size=100" => r#"{"items":[{"table_id":"tblA","name":"订单","revision":4}],"has_more":false}"#,
            "cn/tables/tblA/fields?page_size=100" | "en/tables/tblA/fields?page_size=100" => r#"{"items":[{"field_id":"fldA","field_name":"编号","type":1}],"has_more":false}"#,
            "cn/tables/tblA/records?page_size=100" | "en/tables/tblA/records?page_size=100" => r#"{"items":[{"record_id":"rec1","fields":{"编号":"001","tags":["甲","乙"]}}],"has_more":true,"page_token":"x+y&z=1","total":2}"#,
            "cn/tables/tblA/records?page_size=100&page_token=x%2By%26z%3D1" | "en/tables/tblA/records?page_size=100&page_token=x%2By%26z%3D1" => r#"{"items":[{"record_id":"rec2","fields":{"编号":"002","amount":12.5}}],"has_more":false,"total":2}"#,
            "cn/tables/tblEmpty/records?page_size=100" => r#"{"items":[],"has_more":false,"total":0}"#,
            "en/tables/tblLoop/records?page_size=100" => r#"{"items":[{"record_id":"rec1","fields":{}}],"has_more":true,"page_token":"loop"}"#,
            "en/tables/tblLoop/records?page_size=100&page_token=loop" => r#"{"items":[{"record_id":"rec2","fields":{}}],"has_more":true,"page_token":"loop"}"#,
            "en/tables/tblDenied/records?page_size=100" => { status="403 Forbidden"; "{}" },
            _ => panic!("unexpected fixture path {route}"),
        }.to_owned()
    } else if path.ends_with("/sheets/query") {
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
        let mut sync_step = 0;
        for stream in listener.incoming() {
            serve(stream.unwrap(), &mut retried, &mut sync_step)
        }
    });
    let cn = "'https://team.feishu.cn/sheets/cn'";
    let en = "'https://team.larksuite.com/sheets/en'";
    let base_cn = "'https://team.feishu.cn/base/cn?table=ignored'";
    let base_en = "'https://team.larksuite.com/base/en'";
    let sync = include_str!("../examples/base_incremental.sql");
    let cases=[
 (true,format!("select user_id,name from unnest_feishu_base({base_cn},'tblComplex','人员') order by item_index"),"u1,甲\nu2,乙"),
 (true,format!("select label,count(*) from unnest_lark_base({base_en},'tblComplex','标签') group by label order by count(*) desc"),"蓝,2\n红,1"),
 (true,format!("select file_token,name,size_bytes,typeof(size_bytes),mime_type from unnest_feishu_base({base_cn},'tblComplex','附件')"),"file1,a.csv,123,BIGINT,text/csv"),
 (true,format!("select text,link from unnest_lark_base({base_en},'tblComplex','网站')"),"主页,https://example.org"),
 (true,format!("select linked_record_id from unnest_feishu_base({base_cn},'tblComplex','关联') order by item_index"),"rec8\nrec9"),
 (true,format!("select linked_record_id from unnest_lark_base({base_en},'tblComplex','反向')"),"rec2"),
 (true,format!("select record_id,string_agg(text,'' order by item_index) from unnest_lark_base({base_en},'tblComplex','备注') group by record_id order by 1"),"rec1,001\nrec2,002"),
 (true,format!("select count(label) from unnest_feishu_base({base_cn},'tblComplex','空')"),"0"),
 (false,format!("from unnest_lark_base({base_en},'tblComplex','金额')"),"unsupported Base field"),
 (false,format!("from unnest_feishu_base({base_cn},'tblComplex','未知')"),"unknown Base field"),
 (false,format!("from unnest_lark_base({base_en},'tblComplex','坏')"),"invalid Base item"),
 (true,format!("{sync}\n{sync}\n{sync}\nselect record_id,fields->>'code',fields->>'amount' from base_mirror order by 1"),"1,2\n2,3\n2,3\nrecA,001,20\nrecB,002,30"),
 (true,format!("select record_id,fields->>'编号' from search_feishu_base({base_cn},'tblTyped','{SEARCH}') order by 1"),"rec1,001\nrec2,002"),
 (true,format!("select sum((fields->>'金额')::int) from search_lark_base({base_en},'tblTyped','{SEARCH}')"),"30"),
 (true,format!("from search_feishu_base_auto({base_cn},'tblTyped','{SEARCH}') order by 1"),"rec1,20.0,001\nrec2,10.0,002"),
 (true,format!("select sum(金额),typeof(sum(金额)) from search_lark_base_auto({base_en},'tblTyped','{SEARCH}')"),"30.0,DOUBLE"),
 (true,format!(r#"select count(*) from search_lark_base({base_en},'tblNone','{{"field_names":["编号"]}}')"#),"0"),
 (false,format!(r#"from search_feishu_base({base_cn},'tblLeak','{{"field_names":["编号"]}}')"#),"unexpected Base search field"),
 (false,format!(r#"from search_feishu_base_auto({base_cn},'tblTyped','{{"field_names":["未知"]}}')"#),"unknown projected Base field"),
 (false,format!(r#"from search_feishu_base({base_cn},'tblTyped','{{"view_id":"vewA","sort":[{{"field_name":"金额","desc":true}}]}}')"#),"view_id"),
 (true,format!("from feishu_base_views({base_cn},'tblA')"),"vewA,已发货,grid"),
 (true,format!("from lark_base_views({base_en},'tblA')"),"vewA,已发货,grid"),
 (true,format!("select record_id from read_feishu_base_view({base_cn},'tblA','vewA') order by 1"),"rec1\nrec3"),
 (true,format!("select count(*) from read_lark_base_view({base_en},'tblA','vewA')"),"2"),
 (false,format!("from read_feishu_base_view({base_cn},'tblA','v&filter=x')"),"invalid view ID"),
 (true,format!("select record_id,编号,金额,已付,日期,标签->>1,record_id_2 from read_feishu_base_auto({base_cn},'tblTyped') order by 1"),"rec4,001,2.5,true,1234567890000,乙,own\nrec5,002,3.0,missing,missing,missing,missing"),
 (true,format!("select typeof(编号),typeof(金额),typeof(已付),typeof(日期),typeof(标签) from read_lark_base_auto({base_en},'tblTyped') limit 1"),"VARCHAR,DOUBLE,BOOLEAN,BIGINT,VARCHAR"),
 (true,format!("select 编号,金额 from read_feishu_base_view_auto({base_cn},'tblTyped','vewA')"),"007,4.0"),
 (false,format!("from read_lark_base_auto({base_en},'tblA')"),"unknown Base field"),
 (true,format!("select b.record_id,s.实销 from read_feishu_base({base_cn},'tblA') b join read_feishu_sheet_auto({cn},'tab!A1:B3') s on (b.fields->>'编号')=s.编号 order by b.record_id"),"rec1,100\nrec2,200"),
 (true,format!("from feishu_base_tables({base_cn})"),"tblA,订单,4"),
 (true,format!("from lark_base_tables({base_en})"),"tblA,订单,4"),
 (true,format!("from feishu_base_fields({base_cn},'tblA')"),"fldA,编号,1"),
 (true,format!("from lark_base_fields({base_en},'tblA')"),"fldA,编号,1"),
 (true,format!("select record_id,fields->>'编号',fields->>'$.tags[1]' from read_feishu_base({base_cn},'tblA') order by record_id"),"rec1,001,乙\nrec2,002,missing"),
 (true,format!("select count(*),sum((fields->>'amount')::decimal(8,2)) from read_lark_base({base_en},'tblA')"),"2,12.50"),
 (true,format!("select count(*) from read_feishu_base({base_cn},'tblEmpty')"),"0"),
 (false,format!("from read_lark_base({base_en},'tblLoop')"),"repeated Base cursor"),
 (false,format!("from read_lark_base({base_en},'tblDenied')"),"Base access denied"),
 (false,format!("from read_lark_base({base_en},'tblA/records')"),"invalid table ID"),
 (false,format!("from read_feishu_base({base_en},'tblA')"),"wrong site"),
 (false,format!("from lark_base_tables({en})"),"invalid link"),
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
            .env("FEISHU_BASE_URL", "https://team.feishu.cn/base/cn")
            .env("FEISHU_BASE_TABLE", "tblSync")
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
