mod cells;
use crate::base::valid_id;
use crate::{
    http::{Api, Failure},
    sheets::Rows,
    site, Source, State,
};
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use serde_json::Value;
use std::collections::HashSet;
#[derive(Clone, Copy)]
enum Kind {
    Info,
    Text,
    Blocks,
    Cells,
}
#[derive(Clone)]
struct Plan {
    lark: bool,
    kind: Kind,
    id: String,
    wiki: bool,
}
unsafe fn bind_plan(b: &BindInfo, lark: bool, kind: Kind) -> Result<Plan, String> {
    let link = b
        .get_parameter_value(0)
        .as_str()
        .map_err(|_| "expected Docs link")?;
    let (id, wiki) = match site::parse_path(&link, lark, "docx/") {
        Ok(id) => (id, false),
        Err(_) => (site::parse_path(&link, lark, "wiki/")?, true),
    };
    let columns: &[&str] = match kind {
        Kind::Info => &["document_id", "title", "revision_id", "raw_json"],
        Kind::Text => &["document_id", "content"],
        Kind::Cells => cells::COLUMNS,
        Kind::Blocks => &[
            "document_id",
            "revision_id",
            "block_index",
            "block_id",
            "parent_id",
            "block_type",
            "children",
            "raw_json",
        ],
    };
    for c in columns {
        b.add_result_column(c, TypeId::Varchar);
    }
    Ok(Plan {
        lark,
        kind,
        id,
        wiki,
    })
}
fn get(api: &Api, path: &str) -> Result<Value, String> {
    api.get(path).map_err(|e| match e {
        Failure::Large => "Docs response too large (12 MiB)".into(),
        Failure::Other(s) => s.replace("Sheets", "Docs"),
    })
}
fn id(v: &Value) -> Result<&str, String> {
    v.as_str()
        .filter(|s| valid_id(s))
        .ok_or_else(|| "invalid Docs identifier".into())
}
fn text(v: &Value) -> Result<String, String> {
    v.as_str()
        .filter(|s| !s.contains('\0'))
        .map(String::from)
        .ok_or_else(|| "invalid Docs text".into())
}
impl Plan {
    fn open(&self) -> Result<Reader, String> {
        Ok(Reader {
            plan: self.clone(),
            api: Api::base(self.lark, "docx:document:readonly")?,
            rev: 0,
            pages: 0,
            cursor: None,
            seen: HashSet::new(),
            ids: HashSet::new(),
        })
    }
}
pub(crate) struct Reader {
    plan: Plan,
    api: Api,
    rev: u64,
    pages: usize,
    cursor: Option<String>,
    seen: HashSet<String>,
    ids: HashSet<String>,
}
impl Reader {
    fn start(&mut self) -> Result<Rows, String> {
        let p = &mut self.plan;
        if p.wiki {
            let wiki = Api::base(p.lark, "wiki:wiki:readonly")?;
            let result = get(
                &wiki,
                &format!("/open-apis/wiki/v2/spaces/get_node?token={}", p.id),
            )?;
            let n = &result["node"];
            if id(&n["node_token"])? != p.id || n["obj_type"] != "docx" {
                return Err("expected matching Wiki docx node".into());
            }
            p.id = id(&n["obj_token"])?.into();
        }
        let path = format!("/open-apis/docx/v1/documents/{}", p.id);
        if matches!(p.kind, Kind::Text) {
            let data = get(&self.api, &format!("{path}/raw_content"))?;
            return Ok(vec![vec![
                Some(p.id.clone()),
                Some(text(&data["content"])?),
            ]]);
        }
        let data = get(&self.api, &path)?;
        let doc = &data["document"];
        if id(&doc["document_id"])? != p.id {
            return Err("Docs identity mismatch".into());
        }
        self.rev = doc["revision_id"]
            .as_u64()
            .filter(|x| *x > 0)
            .ok_or("invalid Docs revision")?;
        if matches!(p.kind, Kind::Info) {
            return Ok(vec![vec![
                Some(p.id.clone()),
                Some(text(&doc["title"])?),
                Some(self.rev.to_string()),
                Some(doc.to_string()),
            ]]);
        }
        Ok(vec![])
    }
    fn row(&mut self, v: &Value) -> Result<Vec<Option<String>>, String> {
        let block = id(&v["block_id"])?;
        if !self.ids.insert(block.into()) {
            return Err("duplicate Docs block".into());
        }
        let kind = v["block_type"]
            .as_u64()
            .filter(|k| *k > 0)
            .ok_or("invalid Docs block type")?;
        let parent = match v["parent_id"].as_str() {
            Some("") => None,
            None if v["parent_id"].is_null() => None,
            _ => Some(id(&v["parent_id"])?.to_owned()),
        };
        let children = match &v["children"] {
            Value::Null => None,
            Value::Array(a) => {
                for c in a {
                    id(c)?;
                }
                Some(v["children"].to_string())
            }
            _ => return Err("invalid Docs children".into()),
        };
        Ok(vec![
            Some(self.plan.id.clone()),
            Some(self.rev.to_string()),
            Some(self.ids.len().to_string()),
            Some(block.into()),
            parent,
            Some(kind.to_string()),
            children,
            Some(v.to_string()),
        ])
    }
    pub(crate) fn page(&mut self) -> Result<Rows, String> {
        if matches!(self.plan.kind, Kind::Cells) {
            if self.pages != 0 {
                return Ok(vec![]);
            }
            return cells::collect(self);
        }
        self.next_rows()
    }
    fn next_rows(&mut self) -> Result<Rows, String> {
        if self.pages == 0 {
            let rows = self.start()?;
            if !matches!(self.plan.kind, Kind::Blocks | Kind::Cells) {
                self.pages = 1;
                return Ok(rows);
            }
        }
        while self.pages == 0 || self.cursor.is_some() {
            if self.pages >= 1000 {
                return Err("Docs page limit (1000)".into());
            }
            let mut path = format!(
                "/open-apis/docx/v1/documents/{}/blocks?page_size=100&document_revision_id={}",
                self.plan.id, self.rev
            );
            if let Some(t) = self.cursor.take() {
                path.push('&');
                path.push_str(
                    &url::form_urlencoded::Serializer::new(String::new())
                        .append_pair("page_token", &t)
                        .finish(),
                );
            }
            let data = get(&self.api, &path)?;
            self.pages += 1;
            let items = data["items"].as_array().ok_or("missing Docs items")?;
            if items.len() > 100 {
                return Err("oversized Docs page".into());
            }
            if data["has_more"].as_bool().ok_or("missing Docs has_more")? {
                let t = data["page_token"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 4096)
                    .ok_or("invalid Docs cursor")?;
                if !self.seen.insert(t.into()) {
                    return Err("repeated Docs cursor".into());
                }
                self.cursor = Some(t.into());
            }
            if !items.is_empty() {
                return items.iter().map(|v| self.row(v)).collect();
            }
        }
        Ok(vec![])
    }
}
quack_rs::table_init_callback!(init, |info| {
    unsafe {
        let ctx = InitInfo::new(info);
        ctx.set_max_threads(1);
        let Some(plan) = FfiBindData::<Plan>::get_from_init(info) else {
            ctx.set_error("missing Docs plan");
            return;
        };
        match plan.open() {
            Ok(reader) => FfiInitData::<State>::set(
                info,
                State {
                    reader: Source::Docs(reader),
                    rows: vec![],
                    offset: 0,
                },
            ),
            Err(e) => ctx.set_error(&e),
        }
    }
});
macro_rules! binder {
    ($name:ident,$lark:expr,$kind:ident) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                match bind_plan(&b, $lark, Kind::$kind) {
                    Ok(p) => FfiBindData::<Plan>::set(info, p),
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
binder!(feishu_doc_cells, false, Cells);
binder!(lark_doc_cells, true, Cells);
binder!(feishu_doc_info, false, Info);
binder!(lark_doc_info, true, Info);
binder!(read_feishu_doc, false, Text);
binder!(read_lark_doc, true, Text);
binder!(feishu_doc_blocks, false, Blocks);
binder!(lark_doc_blocks, true, Blocks);
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, bind) in [
        (
            "feishu_doc_info",
            feishu_doc_info as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
        ),
        ("feishu_doc_cells", feishu_doc_cells),
        ("lark_doc_cells", lark_doc_cells),
        ("lark_doc_info", lark_doc_info),
        ("read_feishu_doc", read_feishu_doc),
        ("read_lark_doc", read_lark_doc),
        ("feishu_doc_blocks", feishu_doc_blocks),
        ("lark_doc_blocks", lark_doc_blocks),
    ] {
        con.register_table(
            TableFunctionBuilder::new(name)
                .param(TypeId::Varchar)
                .bind(bind)
                .init(init)
                .scan(crate::scan),
        )?;
    }
    Ok(())
}
