//! Read-only Base scans. Only opaque page cursors enter the query string.
mod search;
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
use search::Search;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 1000;
#[derive(Clone, Copy)]
enum Kind {
    Tables,
    Fields,
    Records,
    Search,
    Views,
}
impl Kind {
    fn scope(self) -> &'static str {
        match self {
            Self::Tables => "base:table:read",
            Self::Fields => "base:field:read",
            Self::Records | Self::Search => "base:record:read",
            Self::Views => "base:view:read",
        }
    }
    fn columns(self) -> &'static [&'static str] {
        match self {
            Self::Tables => &["table_id", "name", "revision"],
            Self::Fields => &["field_id", "field_name", "field_type"],
            Self::Views => &["view_id", "view_name", "view_type"],
            Self::Records | Self::Search => &["record_id", "fields"],
        }
    }
    fn row(self, item: &Value) -> Result<Vec<Option<String>>, String> {
        let text = |key: &str| {
            item[key]
                .as_str()
                .filter(|s| !s.contains('\0'))
                .map(str::to_owned)
                .ok_or("invalid Base text")
        };
        let id = text(self.columns()[0])?;
        if !valid_id(&id) {
            return Err("invalid Base item ID".into());
        }
        let mut row = vec![Some(id)];
        match self {
            Self::Tables => {
                row.push(Some(text("name")?));
                row.push(match item.get("revision") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_u64().ok_or("invalid Base revision")?.to_string()),
                });
            }
            Self::Fields => {
                row.push(Some(text("field_name")?));
                row.push(Some(
                    item["type"]
                        .as_u64()
                        .ok_or("invalid Base field type")?
                        .to_string(),
                ));
            }
            Self::Views => {
                row.push(Some(text("view_name")?));
                row.push(Some(text("view_type")?));
            }
            Self::Records | Self::Search => {
                if !item["fields"].is_object() {
                    return Err("invalid Base fields".into());
                }
                row.push(Some(item["fields"].to_string()));
            }
        }
        Ok(row)
    }
}
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}
struct Plan {
    lark: bool,
    kind: Kind,
    path: String,
    view: Option<String>,
    search: Option<Arc<Search>>,
}
unsafe fn bind_plan(b: &BindInfo, lark: bool, kind: Kind) -> Result<Plan, String> {
    let arg = |i| {
        b.get_parameter_value(i)
            .as_str()
            .map_err(|_| "expected a non-null string")
    };
    let url = arg(0)?;
    let table = if b.parameter_count() > 1 {
        Some(arg(1)?)
    } else {
        None
    };
    let option = if b.parameter_count() == 3 {
        Some(arg(2)?)
    } else {
        None
    };
    let plan = Plan::new(lark, kind, &url, table.as_deref(), option.as_deref())?;
    for name in kind.columns() {
        b.add_result_column(name, TypeId::Varchar);
    }
    Ok(plan)
}
impl Plan {
    fn new(
        lark: bool,
        kind: Kind,
        url: &str,
        table: Option<&str>,
        option: Option<&str>,
    ) -> Result<Self, String> {
        let app = site::base(url, lark)?;
        let mut path = format!("/open-apis/bitable/v1/apps/{app}/tables");
        if !matches!(kind, Kind::Tables) {
            let id = table.filter(|s| valid_id(s)).ok_or("invalid table ID")?;
            let suffix = match kind {
                Kind::Search => "records/search",
                Kind::Fields => "fields",
                Kind::Views => "views",
                _ => "records",
            };
            path.push_str(&format!("/{id}/{suffix}"));
        }
        let (view, search) = if matches!(kind, Kind::Search) {
            (
                None,
                Some(Arc::new(Search::parse(
                    option.ok_or("missing search options")?,
                )?)),
            )
        } else {
            (option, None)
        };
        if view.is_some_and(|v| !valid_id(v)) {
            return Err("invalid view ID".into());
        }
        Ok(Self {
            lark,
            kind,
            path,
            view: view.map(str::to_owned),
            search,
        })
    }
    fn open(&self) -> Result<Reader, String> {
        Ok(Reader {
            api: Api::base(self.lark, self.kind.scope())?,
            kind: self.kind,
            path: self.path.clone(),
            view: self.view.clone(),
            search: self.search.clone(),
            pages: Pages::default(),
        })
    }
}
pub fn typed_readers(
    lark: bool,
    url: &str,
    table: &str,
    option: Option<&str>,
    search: bool,
) -> Result<(Reader, Reader), String> {
    let records = Plan::new(
        lark,
        if search { Kind::Search } else { Kind::Records },
        url,
        Some(table),
        option,
    )?;
    Ok((
        Plan::new(lark, Kind::Fields, url, Some(table), None)?.open()?,
        records.open()?,
    ))
}
#[derive(Default)]
struct Pages {
    cursor: Option<String>,
    cursors: HashSet<String>,
    ids: HashSet<String>,
    total: Option<u64>,
    pages: usize,
    done: bool,
}
impl Pages {
    fn decode(&mut self, kind: Kind, data: &Value) -> Result<Rows, String> {
        self.pages += 1;
        let more = data["has_more"].as_bool().ok_or("missing Base has_more")?;
        let items = data["items"].as_array().ok_or("missing Base items")?;
        if items.len() > PAGE_SIZE || (more && items.is_empty()) {
            return Err("invalid Base page size".into());
        }
        if more && self.pages >= MAX_PAGES {
            return Err("Base exceeds 1000 pages".into());
        }
        if let Some(v) = data.get("total") {
            let total = v.as_u64().ok_or("invalid Base total")?;
            if self.total.is_some_and(|n| n != total) {
                return Err("Base total changed".into());
            }
            self.total = Some(total);
        }
        let mut rows = Rows::with_capacity(items.len());
        for item in items {
            let row = kind.row(item)?;
            let id = row[0].as_ref().ok_or("missing Base ID")?;
            if !self.ids.insert(id.clone()) {
                return Err("duplicate Base ID".into());
            }
            rows.push(row);
        }
        let count = self.ids.len() as u64;
        if self
            .total
            .is_some_and(|n| if more { count >= n } else { count != n })
        {
            return Err("Base total mismatch".into());
        }
        if more {
            let token = data["page_token"]
                .as_str()
                .filter(|t| !t.is_empty() && t.len() <= 4096)
                .ok_or("invalid Base cursor")?;
            if !self.cursors.insert(token.to_owned()) {
                return Err("repeated Base cursor".into());
            }
            self.cursor = Some(token.to_owned());
        } else {
            self.done = true;
        }
        Ok(rows)
    }
}
pub struct Reader {
    api: Api,
    kind: Kind,
    path: String,
    view: Option<String>,
    search: Option<Arc<Search>>,
    pages: Pages,
}
impl Reader {
    pub fn projection(&self) -> &[String] {
        self.search
            .as_ref()
            .map(|s| s.fields.as_slice())
            .unwrap_or_default()
    }
    pub fn page(&mut self) -> Result<Rows, String> {
        if self.pages.done {
            return Ok(vec![]);
        }
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query.append_pair("page_size", &PAGE_SIZE.to_string());
        if let Some(view) = &self.view {
            query.append_pair("view_id", view);
        }
        if let Some(token) = &self.pages.cursor {
            query.append_pair("page_token", token);
        }
        let path = format!("{}?{}", self.path, query.finish());
        let data = match &self.search {
            Some(q) => self.api.search(&path, &q.body),
            None => self.api.get(&path),
        }
        .map_err(|err| match err {
            Failure::Large => "Base response too large (local limit 12 MiB)".to_string(),
            Failure::Other(msg) => msg.replace("Sheets", "Base"),
        })?;
        if !self.projection().is_empty() {
            let allowed: HashSet<_> = self.projection().iter().collect();
            for item in data["items"].as_array().ok_or("missing Base items")? {
                let fields = item["fields"].as_object().ok_or("invalid Base fields")?;
                if fields.keys().any(|k| !allowed.contains(k)) {
                    return Err("unexpected Base search field".into());
                }
            }
        }
        self.pages.decode(self.kind, &data)
    }
}
quack_rs::table_init_callback!(init, |info| {
    unsafe {
        let ctx = InitInfo::new(info);
        ctx.set_max_threads(1);
        let Some(plan) = FfiBindData::<Plan>::get_from_init(info) else {
            ctx.set_error("missing Base plan");
            return;
        };
        match plan.open() {
            Ok(reader) => FfiInitData::<State>::set(
                info,
                State {
                    reader: Source::Base(reader),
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
binder!(cn_search, false, Search);
binder!(en_search, true, Search);
binder!(cn_tables, false, Tables);
binder!(en_tables, true, Tables);
binder!(cn_fields, false, Fields);
binder!(en_fields, true, Fields);
binder!(cn_records, false, Records);
binder!(en_records, true, Records);
binder!(en_views, true, Views);
binder!(cn_views, false, Views);
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, bind, arity) in [
        (
            "feishu_base_tables",
            cn_tables as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
            1,
        ),
        ("lark_base_tables", en_tables, 1),
        ("search_feishu_base", cn_search, 3),
        ("search_lark_base", en_search, 3),
        ("feishu_base_fields", cn_fields, 2),
        ("lark_base_fields", en_fields, 2),
        ("feishu_base_views", cn_views, 2),
        ("lark_base_views", en_views, 2),
        ("read_feishu_base", cn_records, 2),
        ("read_lark_base", en_records, 2),
        ("read_feishu_base_view", cn_records, 3),
        ("read_lark_base_view", en_records, 3),
    ] {
        let mut f = TableFunctionBuilder::new(name);
        for _ in 0..arity {
            f = f.param(TypeId::Varchar);
        }
        con.register_table(f.bind(bind).init(init).scan(crate::scan))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn strict_links() {
        for url in [
            "https://x.feishu.cn/base/../abc",
            "https://x.feishu.cn/base/%61",
            "https://x.feishu.cn/wiki/abc",
            "https://x.feishu.cn.evil.test/base/abc",
            "https://x.feishu.cn:443/base/abc",
        ] {
            assert!(site::base(url, false).is_err())
        }
        assert!(site::parse("https://x.feishu.cn/base/abc", false).is_err());
    }
    #[test]
    fn invalid_pages() {
        for page in [
            json!({"items":[]}),
            json!({"has_more":false}),
            json!({"has_more":true,"items":[]}),
            json!({"has_more":false,"items":[],"total":1}),
            json!({"has_more":false,"items":[{"record_id":"rec1","fields":[]}]}),
            json!({"has_more":true,"items":[{"record_id":"rec1","fields":{}}]}),
        ] {
            assert!(Pages::default().decode(Kind::Records, &page).is_err())
        }
    }
    #[test]
    fn duplicates_and_drift() {
        let mut p = Pages::default();
        let page = json!({"items":[{"record_id":"rec1","fields":{}}],"has_more":true,"page_token":"a","total":2});
        p.decode(Kind::Records, &page).unwrap();
        assert_eq!(
            p.decode(Kind::Records, &page).unwrap_err(),
            "duplicate Base ID"
        );
        assert_eq!(
            p.decode(
                Kind::Records,
                &json!({"items":[],"total":3,"has_more":false})
            )
            .unwrap_err(),
            "Base total changed"
        );
    }
    #[test]
    fn bounded_scan() {
        let mut p = Pages {
            pages: MAX_PAGES - 1,
            ..Pages::default()
        };
        assert_eq!(p.decode(Kind::Tables,&json!({"items":[{"table_id":"tbl","name":"test"}],"has_more":true,"page_token":"next"})).unwrap_err(),"Base exceeds 1000 pages");
    }
}
