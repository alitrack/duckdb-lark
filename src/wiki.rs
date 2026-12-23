mod tree;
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
    Spaces,
    Nodes,
    Resolve,
}
#[derive(Clone)]
struct Plan {
    lark: bool,
    kind: Kind,
    id: String,
    parent: String,
    bounds: Option<(usize, usize)>,
}
fn space(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_digit())
}
unsafe fn bind_plan(b: &BindInfo, lark: bool, kind: Kind) -> Result<Plan, String> {
    let param = |i| {
        b.get_parameter_value(i)
            .as_str()
            .map_err(|_| "expected non-null Wiki argument")
    };
    let mut id = String::new();
    let mut parent = String::new();
    match kind {
        Kind::Spaces => {}
        Kind::Nodes => {
            id = param(0)?;
            if b.parameter_count() == 2 {
                parent = param(1)?;
            }
            if !space(&id) || (!parent.is_empty() && !valid_id(&parent)) {
                return Err("invalid Wiki space or parent".into());
            }
        }
        Kind::Resolve => id = site::parse_path(&param(0)?, lark, "wiki/")?,
    }
    let columns: &[&str] = if matches!(kind, Kind::Spaces) {
        &["space_id", "name", "description", "raw_json"]
    } else {
        &[
            "space_id",
            "node_token",
            "parent_node_token",
            "title",
            "obj_type",
            "obj_token",
            "node_type",
            "has_child",
            "raw_json",
        ]
    };
    for c in columns {
        b.add_result_column(c, TypeId::Varchar);
    }
    let bounds = if b.parameter_count() == 3 {
        let depth = b
            .get_parameter_value(1)
            .as_i64()
            .filter(|x| (1..=64).contains(x))
            .ok_or("Wiki max_depth must be 1..64")?;
        let nodes = b
            .get_parameter_value(2)
            .as_i64()
            .filter(|x| (1..=10000).contains(x))
            .ok_or("Wiki max_nodes must be 1..10000")?;
        for c in ["depth", "title_path", "token_path", "resource_count"] {
            b.add_result_column(c, TypeId::Varchar);
        }
        Some((depth as usize, nodes as usize))
    } else {
        None
    };
    Ok(Plan {
        bounds,
        lark,
        kind,
        id,
        parent,
    })
}
impl Plan {
    fn open(&self) -> Result<Reader, String> {
        Ok(Reader {
            api: Api::base(self.lark, "wiki:wiki:readonly")?,
            plan: self.clone(),
            pages: 0,
            cursor: None,
            seen: HashSet::new(),
            ids: HashSet::new(),
        })
    }
}
pub(crate) struct Reader {
    api: Api,
    plan: Plan,
    pages: usize,
    cursor: Option<String>,
    seen: HashSet<String>,
    ids: HashSet<String>,
}
fn text(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if !s.contains('\0') => Ok(Some(s.clone())),
        _ => Err("invalid Wiki text".into()),
    }
}
fn token(v: &Value) -> Result<String, String> {
    v.as_str()
        .filter(|s| valid_id(s))
        .map(String::from)
        .ok_or_else(|| "invalid Wiki token".into())
}
impl Reader {
    fn row(&mut self, v: &Value) -> Result<Vec<Option<String>>, String> {
        let p = &self.plan;
        let sid = v["space_id"]
            .as_str()
            .filter(|s| space(s))
            .ok_or("invalid Wiki space")?;
        if matches!(p.kind, Kind::Spaces) {
            if !self.ids.insert(sid.into()) {
                return Err("duplicate Wiki space".into());
            }
            return Ok(vec![
                Some(sid.into()),
                text(&v["name"])?,
                text(&v["description"])?,
                Some(v.to_string()),
            ]);
        }
        let node = token(&v["node_token"])?;
        let parent = text(&v["parent_node_token"])?.unwrap_or_default();
        if !parent.is_empty() && !valid_id(&parent) {
            return Err("invalid Wiki parent".into());
        }
        match p.kind {
            Kind::Resolve if node != p.id => return Err("Wiki node mismatch".into()),
            Kind::Nodes if sid != p.id || parent != p.parent => {
                return Err("Wiki listing mismatch".into())
            }
            _ => {}
        }
        if !self.ids.insert(node.clone()) {
            return Err("duplicate Wiki node".into());
        }
        let child = match &v["has_child"] {
            Value::Null => None,
            Value::Bool(b) => Some(b.to_string()),
            _ => return Err("invalid Wiki has_child".into()),
        };
        Ok(vec![
            Some(sid.into()),
            Some(node),
            Some(parent),
            text(&v["title"])?,
            Some(token(&v["obj_type"])?),
            Some(token(&v["obj_token"])?),
            text(&v["node_type"])?,
            child,
            Some(v.to_string()),
        ])
    }
    pub(crate) fn page(&mut self) -> Result<Rows, String> {
        if let Some((depth, nodes)) = self.plan.bounds {
            if self.pages != 0 {
                return Ok(vec![]);
            }
            return tree::walk(self, depth, nodes);
        }
        self.list_page(self.pages == 0)
    }
    fn list_page(&mut self, mut first: bool) -> Result<Rows, String> {
        while first || self.cursor.is_some() {
            first = false;
            if self.pages >= 1000 {
                return Err("Wiki page limit (1000)".into());
            }
            let p = &self.plan;
            let mut path = String::from("/open-apis/wiki/v2/spaces");
            let mut q = url::form_urlencoded::Serializer::new(String::new());
            if matches!(p.kind, Kind::Resolve) {
                path.push_str("/get_node");
                q.append_pair("token", &p.id);
            } else {
                q.append_pair("page_size", "50");
                if matches!(p.kind, Kind::Nodes) {
                    path.push_str(&format!("/{}/nodes", p.id));
                    if !p.parent.is_empty() {
                        q.append_pair("parent_node_token", &p.parent);
                    }
                }
                if let Some(t) = self.cursor.take() {
                    q.append_pair("page_token", &t);
                }
            }
            // Space node listing has a 100 requests/minute quota on Feishu.
            #[cfg(not(feature = "fixtures"))]
            if self.plan.bounds.is_some() && self.pages > 0 {
                std::thread::sleep(std::time::Duration::from_millis(610));
            }
            let data = self
                .api
                .get(&format!("{path}?{}", q.finish()))
                .map_err(|e| match e {
                    Failure::Large => "Wiki response too large (12 MiB)".to_string(),
                    Failure::Other(s) => s.replace("Sheets", "Wiki"),
                })?;
            self.pages += 1;
            if matches!(p.kind, Kind::Resolve) {
                return Ok(vec![self.row(&data["node"])?]);
            }
            let items = data["items"].as_array().ok_or("missing Wiki items")?;
            if items.len() > 50 {
                return Err("oversized Wiki page".into());
            }
            if data["has_more"].as_bool().ok_or("missing Wiki has_more")? {
                let t = data["page_token"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 4096)
                    .ok_or("invalid Wiki cursor")?;
                if !self.seen.insert(t.to_string()) {
                    return Err("repeated Wiki cursor".into());
                }
                self.cursor = Some(t.to_string());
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
            ctx.set_error("missing Wiki plan");
            return;
        };
        match plan.open() {
            Ok(reader) => FfiInitData::<State>::set(
                info,
                State {
                    reader: Source::Wiki(reader),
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
binder!(feishu_wiki_spaces, false, Spaces);
binder!(lark_wiki_spaces, true, Spaces);
binder!(feishu_wiki_nodes, false, Nodes);
binder!(lark_wiki_nodes, true, Nodes);
binder!(resolve_feishu_wiki, false, Resolve);
binder!(resolve_lark_wiki, true, Resolve);
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, bind, arity) in [
        (
            "feishu_wiki_spaces",
            feishu_wiki_spaces as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
            0,
        ),
        ("lark_wiki_spaces", lark_wiki_spaces, 0),
        ("feishu_wiki_nodes", feishu_wiki_nodes, 2),
        ("lark_wiki_nodes", lark_wiki_nodes, 2),
        ("feishu_wiki_tree", feishu_wiki_nodes, 3),
        ("lark_wiki_tree", lark_wiki_nodes, 3),
        ("resolve_feishu_wiki", resolve_feishu_wiki, 1),
        ("resolve_lark_wiki", resolve_lark_wiki, 1),
    ] {
        let mut f = TableFunctionBuilder::new(name);
        for i in 0..arity {
            f = f.param(if arity == 3 && i > 0 {
                TypeId::BigInt
            } else {
                TypeId::Varchar
            });
        }
        con.register_table(f.bind(bind).init(init).scan(crate::scan))?;
    }
    Ok(())
}
