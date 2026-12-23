//! Explicit structured-field updates: multi-select, people, URL and linked records.
use super::{uuid4, Write, FAILED, LIMIT, UNKNOWN};
use crate::{base::valid_id, http::Api, site};
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const BAD: &str =
    "invalid complex Base records: supply 1-100 unique record IDs with 1-512 structured fields";
type Fields = BTreeMap<String, Value>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    #[serde(deserialize_with = "row_id")]
    record_id: String,
    #[serde(deserialize_with = "complex_fields")]
    fields: Fields,
}
fn row_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if !valid_id(&s) {
        return Err(serde::de::Error::custom("invalid ID"));
    }
    Ok(s)
}
// Validate every supported nested object before Value can collapse duplicate keys.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nested {
    #[serde(rename = "id")]
    _id: Option<serde::de::IgnoredAny>,
    #[serde(rename = "link")]
    _link: Option<serde::de::IgnoredAny>,
    #[serde(rename = "text")]
    _text: Option<serde::de::IgnoredAny>,
    #[serde(rename = "link_record_ids")]
    _ids: Option<serde::de::IgnoredAny>,
}
fn check_keys(raw: &str) -> serde_json::Result<()> {
    if raw.starts_with('{') {
        serde_json::from_str::<Nested>(raw)?;
    } else if raw.starts_with('[') {
        for item in serde_json::from_str::<Vec<&serde_json::value::RawValue>>(raw)? {
            if item.get().starts_with('{') {
                serde_json::from_str::<Nested>(item.get())?;
            }
        }
    }
    Ok(())
}
fn complex_fields<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Fields, D::Error> {
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = Fields;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("complex field map")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut m: M) -> Result<Fields, M::Error> {
            let mut out = Fields::new();
            while let Some((key, raw)) = m.next_entry::<String, &serde_json::value::RawValue>()? {
                check_keys(raw.get()).map_err(serde::de::Error::custom)?;
                let value: Value =
                    serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
                if key.is_empty()
                    || key.trim() != key.as_str()
                    || key.contains('\0')
                    || key.len() > 1024
                    || out.len() >= 512
                    || (!value.is_array() && !value.is_object())
                    || out.insert(key, value).is_some()
                {
                    return Err(serde::de::Error::custom("invalid complex field"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Visitor)
}
fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && !s.contains('\0')
            && !s.trim_start().starts_with('=')
            && s.chars().count() <= 50000
    })
}
fn prepare_value(code: &str, v: &Value) -> Result<Value, String> {
    match code {
        "4" => {
            let a = v.as_array().ok_or(BAD)?;
            if a.len() > 1000 {
                return Err("multi-select exceeds 1000 options".into());
            }
            let mut seen = BTreeSet::new();
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let s = x
                    .as_str()
                    .filter(|s| !s.is_empty() && s.trim() == *s && !s.contains('\0') && s.len() <= 1024)
                    .ok_or("invalid multi-select option")?;
                if !seen.insert(s) {
                    return Err("duplicate multi-select option".into());
                }
                out.push(Value::String(s.to_owned()));
            }
            Ok(Value::Array(out))
        }
        "11" => {
            let a = v.as_array().ok_or(BAD)?;
            if a.len() > 1000 {
                return Err("people field exceeds 1000 users".into());
            }
            let mut seen = BTreeSet::new();
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                let o = x.as_object().filter(|o| o.len() == 1).ok_or(BAD)?;
                let id = o.get("id").and_then(Value::as_str).ok_or(BAD)?;
                if id.is_empty()
                    || id.len() > 128
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err("invalid user ID".into());
                }
                if !seen.insert(id) {
                    return Err("duplicate user ID".into());
                }
                out.push(json!({"id": id}));
            }
            Ok(Value::Array(out))
        }
        "15" => {
            let o = v
                .as_object()
                .filter(|o| o.len() == 2 && o.contains_key("text") && o.contains_key("link"))
                .ok_or(BAD)?;
            let label = text(o.get("text").ok_or(BAD)?).ok_or("invalid URL text")?;
            let link = text(o.get("link").ok_or(BAD)?).ok_or("invalid URL link")?;
            if link.chars().any(|c| c.is_whitespace()||c.is_control()) || !url::Url::parse(link).is_ok_and(|u|matches!(u.scheme(),"https"|"http")&&u.has_host()&&u.username().is_empty()&&u.password().is_none()) {return Err("invalid URL link".into())}
            Ok(json!({"text": label, "link": link}))
        }
        "18" | "21" => {
            let list = if let Some(a) = v.as_array() {
                a
            } else if let Some(o) = v.as_object() {
                if o.len() != 1 {
                    return Err(BAD.into());
                }
                o.get("link_record_ids")
                    .and_then(Value::as_array)
                    .ok_or("invalid linked record list")?
            } else {
                return Err(BAD.into());
            };
            if list.len() > 500 {
                return Err("linked field exceeds 500 records".into());
            }
            let mut seen = BTreeSet::new();
            let mut out = Vec::with_capacity(list.len());
            for x in list {
                let id = x
                    .as_str()
                    .filter(|s| valid_id(s))
                    .ok_or("invalid linked record ID")?;
                if !seen.insert(id) {
                    return Err("duplicate linked record ID".into());
                }
                out.push(Value::String(id.to_owned()));
            }
            Ok(json!({"link_record_ids": out}))
        }
        _ => Err("unsupported complex Base field type; only multi-select, people, URL and link fields can be written".into()),
    }
}
fn set_matches(
    want: &Value,
    actual: Option<&Value>,
    pick: impl Fn(&Value) -> Option<&str>,
) -> bool {
    let Some(w) = want.as_array() else {
        return false;
    };
    let mut want_set = BTreeSet::new();
    for v in w {
        let Some(s) = pick(v) else {
            return false;
        };
        if !want_set.insert(s) {
            return false;
        }
    }
    match actual {
        None => false,
        Some(Value::Null) => want_set.is_empty(),
        Some(a) => {
            let Some(list) = a.as_array() else {
                return false;
            };
            if list.len() != want_set.len() {
                return false;
            }
            let mut actual_set = BTreeSet::new();
            for v in list {
                let Some(s) = pick(v) else {
                    return false;
                };
                if !actual_set.insert(s) {
                    return false;
                }
            }
            actual_set == want_set
        }
    }
}
fn matches(code: &str, want: &Value, actual: Option<&Value>) -> bool {
    match code {
        "4" => set_matches(want, actual, Value::as_str),
        "11" => set_matches(want, actual, |v| v.get("id").and_then(Value::as_str)),
        "15" => match (want, actual) {
            (Value::Object(w), Some(a)) => {
                text(a.get("text").unwrap_or(&Value::Null)) == w.get("text").and_then(Value::as_str)
                    && text(a.get("link").unwrap_or(&Value::Null))
                        == w.get("link").and_then(Value::as_str)
            }
            _ => false,
        },
        "18" | "21" => {
            let Some(w) = want.get("link_record_ids").and_then(Value::as_array) else {
                return false;
            };
            let mut want_set = BTreeSet::new();
            for v in w {
                let Some(s) = v.as_str() else {
                    return false;
                };
                if !want_set.insert(s) {
                    return false;
                }
            }
            match actual {
                None => false,
                Some(Value::Null) => want_set.is_empty(),
                Some(a) => {
                    if a.get("has_more")
                        .is_some_and(|more| more.as_bool() != Some(false))
                    {
                        return false;
                    }
                    let list = if let Some(list) = a.as_array() {
                        list
                    } else if let Some(list) = a.get("link_record_ids").and_then(Value::as_array) {
                        list
                    } else {
                        return false;
                    };
                    if list.len() != want_set.len() {
                        return false;
                    }
                    let mut actual_set = BTreeSet::new();
                    for v in list {
                        let Some(s) = v.as_str() else {
                            return false;
                        };
                        if !actual_set.insert(s) {
                            return false;
                        }
                    }
                    actual_set == want_set
                }
            }
        }
        _ => false,
    }
}
fn verify(
    rows: &[Row],
    ids: &[&str],
    data: &Value,
    types: &BTreeMap<String, String>,
) -> Result<(), String> {
    for k in ["forbidden_record_ids", "absent_record_ids"] {
        if data
            .get(k)
            .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
        {
            return Err(FAILED.into());
        }
    }
    let actual = data["records"]
        .as_array()
        .filter(|rs| rs.len() == ids.len())
        .ok_or(FAILED)?;
    for (r, id) in rows.iter().zip(ids) {
        let fields = actual
            .iter()
            .find(|row| row["record_id"] == *id)
            .and_then(|row| row["fields"].as_object())
            .ok_or(FAILED)?;
        for (name, want) in &r.fields {
            let code = types.get(name).ok_or(FAILED)?;
            if !matches(code, want, fields.get(name)) {
                return Err(FAILED.into());
            }
        }
    }
    Ok(())
}
struct Complex {
    lark: bool,
    url: String,
    token: String,
    table: String,
    key: String,
    rows: Vec<Row>,
}
impl Complex {
    fn new(
        lark: bool,
        url: &str,
        table: String,
        payload: &str,
        key: String,
    ) -> Result<Self, String> {
        let token = site::base(url, lark)?;
        if !valid_id(&table) || !uuid4(&key) {
            return Err("invalid table ID or lowercase UUIDv4 client token".into());
        }
        if payload.len() > LIMIT {
            return Err("Base payload exceeds 1 MiB".into());
        }
        let raw: Vec<&serde_json::value::RawValue> =
            serde_json::from_str(payload).map_err(|_| BAD)?;
        if !(1..=100).contains(&raw.len()) {
            return Err(BAD.into());
        }
        let rows: Vec<Row> = raw
            .into_iter()
            .map(|r| {
                if !r.get().starts_with('{') {
                    return Err(BAD);
                }
                serde_json::from_str(r.get()).map_err(|_| BAD)
            })
            .collect::<Result<_, _>>()?;
        let mut seen = HashSet::new();
        if rows
            .iter()
            .any(|r| r.fields.is_empty() || !seen.insert(&r.record_id))
        {
            return Err(BAD.into());
        }
        Ok(Self {
            lark,
            url: url.to_owned(),
            token,
            table,
            key,
            rows,
        })
    }
    fn types(&self) -> Result<BTreeMap<String, String>, String> {
        let (mut fields, _) =
            crate::base::typed_readers(self.lark, &self.url, &self.table, None, false)?;
        let mut types = BTreeMap::new();
        loop {
            let page = fields.page()?;
            if page.is_empty() {
                break;
            }
            for row in page {
                let name = row[1].as_deref().ok_or("missing Base field name")?;
                let ty = row[2].as_deref().ok_or("missing Base field type")?;
                if types.len() >= 512 || name.len() > 1024 {
                    return Err("oversized Base schema".into());
                }
                if types.insert(name.to_owned(), ty.to_owned()).is_some() {
                    return Err("ambiguous Base field name".into());
                }
            }
        }
        Ok(types)
    }
    fn prepare(&self) -> Result<(BTreeMap<String, String>, Vec<Row>), String> {
        let types = self.types()?;
        let mut rows = Vec::with_capacity(self.rows.len());
        for r in &self.rows {
            let mut fields = Fields::new();
            for (name, value) in &r.fields {
                let code = types
                    .get(name)
                    .ok_or("unknown Base field for complex update")?;
                fields.insert(name.clone(), prepare_value(code, value)?);
            }
            rows.push(Row {
                record_id: r.record_id.clone(),
                fields,
            });
        }
        Ok((types, rows))
    }
    fn execute(&self) -> Result<String, String> {
        let auth = Write {
            lark: self.lark,
            update: true,
            token: self.token.clone(),
            table: self.table.clone(),
            key: String::new(),
            records: Vec::new(),
        };
        auth.authorize("complex-update", None)?;
        let (types, rows) = self.prepare()?;
        let body = serde_json::to_vec(&json!({"records": rows})).map_err(|_| BAD)?;
        if body.len() > LIMIT {
            return Err("Base request exceeds 1 MiB".into());
        }
        let path = format!(
            "/open-apis/bitable/v1/apps/{}/tables/{}/records/batch_",
            self.token, self.table
        );
        let ack = Api::base_post(
            self.lark,
            "base:record:update",
            &format!("{path}update?client_token={}", self.key),
            body,
        )?;
        let ack_rows = ack["records"]
            .as_array()
            .filter(|rs| rs.len() == rows.len())
            .ok_or(UNKNOWN)?;
        let mut ids = Vec::new();
        for (r, row) in rows.iter().zip(ack_rows) {
            let id = row["record_id"]
                .as_str()
                .filter(|s| valid_id(s))
                .ok_or(UNKNOWN)?;
            if id != r.record_id || ids.contains(&id) {
                return Err(UNKNOWN.into());
            }
            ids.push(id);
        }
        let lookup = serde_json::to_vec(&json!({"record_ids": ids})).map_err(|_| FAILED)?;
        let data = Api::base_post(self.lark, "base:record:read", &format!("{path}get"), lookup)
            .map_err(|_| FAILED)?;
        verify(&rows, &ids, &data, &types)?;
        serde_json::to_string(&ids).map_err(|_| FAILED.into())
    }
}
macro_rules! bind_complex {
    ($name:ident,$lark:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                let param = |i| {
                    b.get_parameter_value(i)
                        .as_str()
                        .map_err(|_| "expected a non-null string".to_owned())
                };
                match param(0)
                    .and_then(|url| Complex::new($lark, &url, param(1)?, &param(2)?, param(3)?))
                {
                    Ok(plan) => {
                        b.add_result_column("verified_records", TypeId::BigInt);
                        b.add_result_column("record_ids", TypeId::Varchar);
                        FfiBindData::<Complex>::set(info, plan)
                    }
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
bind_complex!(cn_complex, false);
bind_complex!(en_complex, true);
quack_rs::table_init_callback!(init_complex, |info| {
    unsafe {
        InitInfo::new(info).set_max_threads(1);
        FfiInitData::<bool>::set(info, false)
    }
});
quack_rs::table_scan_callback!(scan_complex, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let (Some(plan), Some(done)) = (
            FfiBindData::<Complex>::get_from_function(info),
            FfiInitData::<bool>::get_mut(info),
        ) else {
            FunctionInfo::new(info).set_error("missing complex update plan");
            return;
        };
        if std::mem::replace(done, true) {
            return;
        }
        match plan.execute() {
            Ok(ids) => {
                chunk.writer(0).write_i64(0, plan.rows.len() as i64);
                chunk.writer(1).write_varchar(0, &ids);
                chunk.set_size(1)
            }
            Err(e) => FunctionInfo::new(info).set_error(&e),
        }
    }
});
pub(super) unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, binder) in [
        (
            "update_feishu_base_complex_records",
            cn_complex as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
        ),
        ("update_lark_base_complex_records", en_complex),
    ] {
        con.register_table(
            TableFunctionBuilder::new(name)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .bind(binder)
                .init(init_complex)
                .scan(scan_complex),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(s: &str) -> bool {
        Complex::new(
            false,
            "https://team.feishu.cn/base/demo",
            "tbl".into(),
            s,
            "12345678-1234-4234-8234-123456789abc".into(),
        )
        .is_ok()
    }
    #[test]
    fn nested_keys() {
        for s in [
            r#"{"link":"a","l\u0069nk":"b"}"#,
            r#"[{"id":"a","id":"b"}]"#,
            r#"{"link_record_ids":[],"link_record_ids":[]}"#,
        ] {
            assert!(check_keys(s).is_err());
        }
        assert!(prepare_value("15", &json!({"text":"home","link":"abc"})).is_err());
    }
    #[test]
    fn strict_records() {
        for s in [
            r#"[{"record_id":"recA","fields":{"tags":"x"}}]"#,
            r#"[{"record_id":"recA","fields":{"tags":null}}]"#,
            r#"[{"record_id":"recA","fields":{}}]"#,
            r#"[{"record_id":"recA","fields":{"tags":[]},"x":1}]"#,
            r#"[{"record_id":"recA","fields":{"tags":[],"tags":[]}}]"#,
            r#"[{"record_id":"recA","fields":{"tags":[]}},{"record_id":"recA","fields":{"tags":[]}}]"#,
            r#"[{"record_id":"bad id","fields":{"tags":[]}}]"#,
            "[]",
        ] {
            assert!(!plan(s), "{s}")
        }
        assert!(plan(r#"[{"record_id":"recA","fields":{"tags":["红"]}}]"#));
        assert!(!plan(&format!(
            "[{}]",
            vec![r#"{"record_id":"recA","fields":{"tags":[]}}"#; 101].join(",")
        )));
    }
    #[test]
    fn typed_values() {
        assert_eq!(
            prepare_value("4", &json!(["红", "蓝"])).unwrap(),
            json!(["红", "蓝"])
        );
        assert!(prepare_value("4", &json!(["红", "红"])).is_err());
        assert!(prepare_value("4", &json!([""])).is_err());
        assert!(prepare_value("4", &json!(vec!["x"; 1001])).is_err());
        assert_eq!(
            prepare_value("11", &json!([{"id": "ou_1"}])).unwrap(),
            json!([{"id": "ou_1"}])
        );
        assert!(prepare_value("11", &json!([{"id": "ou_1", "name": "x"}])).is_err());
        assert!(prepare_value("11", &json!([{"id": "a b"}])).is_err());
        assert!(prepare_value("11", &json!([{"id": "ou_1"}, {"id": "ou_1"}])).is_err());
        let site = json!({"text": "主页", "link": "https://example.org"});
        assert_eq!(prepare_value("15", &site).unwrap(), site);
        assert!(prepare_value("15", &json!("https://example.org")).is_err());
        assert!(prepare_value("15", &json!({"link": "https://example.org"})).is_err());
        assert!(prepare_value("15", &json!({"text": "a", "link": "b", "x": "c"})).is_err());
        assert_eq!(
            prepare_value("18", &json!(["recB", "recC"])).unwrap(),
            json!({"link_record_ids": ["recB", "recC"]})
        );
        assert_eq!(
            prepare_value("21", &json!({"link_record_ids": ["recD"]})).unwrap(),
            json!({"link_record_ids": ["recD"]})
        );
        assert!(prepare_value("18", &json!({"link_record_ids": ["recB"], "x": []})).is_err());
        assert!(prepare_value("18", &json!(["recB", "recB"])).is_err());
        assert!(prepare_value("18", &json!(["bad/id"])).is_err());
        assert!(prepare_value("2", &json!([])).is_err());
        assert!(prepare_value("17", &json!(["file"])).is_err());
        assert_eq!(
            prepare_value("18", &json!([])).unwrap(),
            json!({"link_record_ids": []})
        );
    }
    #[test]
    fn readback_semantics() {
        assert!(matches(
            "4",
            &json!(["蓝", "红"]),
            Some(&json!(["红", "蓝"]))
        ));
        assert!(!matches("4", &json!(["蓝", "红"]), Some(&json!(["红"]))));
        assert!(!matches("4", &json!([]), None));
        assert!(matches("4", &json!([]), Some(&json!([]))));
        assert!(!matches("4", &json!([]), Some(&json!(["红"]))));
        let people = json!([{"id": "ou_1"}, {"id": "ou_2"}]);
        let readback = json!([{"id": "ou_2", "name": "乙"}, {"id": "ou_1", "name": "甲"}]);
        assert!(matches("11", &people, Some(&readback)));
        let site = json!({"text": "主页", "link": "https://example.org"});
        assert!(matches("15", &site, Some(&site)));
        assert!(!matches(
            "15",
            &site,
            Some(&json!({"text": "其他", "link": "https://example.org"}))
        ));
        let links = json!({"link_record_ids": ["recB", "recC"]});
        let readback = json!({"link_record_ids": ["recC", "recB"], "has_more": false});
        assert!(matches("18", &links, Some(&readback)));
        assert!(!matches(
            "18",
            &links,
            Some(&json!({"link_record_ids": ["recB"]}))
        ));
        assert!(!matches(
            "18",
            &json!({"link_record_ids": []}),
            Some(&json!({"link_record_ids": ["recB"]}))
        ));
        assert!(!matches("18", &json!({"link_record_ids": []}), None));
        assert!(!matches("9999", &json!([]), None));
    }
}
