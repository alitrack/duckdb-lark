//! One explicit mutation followed by a separate read-only batch lookup.
mod complex;
mod upsert;
use crate::{
    base::valid_id,
    http::Api,
    site,
    writeback::{same, valid},
};
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
const LIMIT: usize = 1024 * 1024;
type Fields = BTreeMap<String, Value>;
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(
        default,
        skip_serializing_if = "String::is_empty",
        deserialize_with = "record_id"
    )]
    record_id: String,
    #[serde(deserialize_with = "fields")]
    fields: Fields,
}
fn record_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if !valid_id(&s) {
        return Err(serde::de::Error::custom("invalid ID"));
    }
    Ok(s)
}
fn fields<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Fields, D::Error> {
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = Fields;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("field map")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(self, mut m: M) -> Result<Fields, M::Error> {
            let mut out = Fields::new();
            while let Some((key, raw)) = m.next_entry::<String, &serde_json::value::RawValue>()? {
                let value: Value =
                    serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
                if key.trim().is_empty()
                    || key.contains('\0')
                    || key.len() > 1024
                    || out.len() >= 512
                    || raw.get().starts_with(['{', '['])
                    || (!value.is_boolean() && !valid(&value))
                    || out.insert(key, value).is_some()
                {
                    return Err(serde::de::Error::custom("invalid field"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Visitor)
}
fn uuid4(s: &str) -> bool {
    s.len() == 36
        && s.as_bytes()[14] == b'4'
        && matches!(s.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
            }
        })
}
struct Write {
    lark: bool,
    update: bool,
    token: String,
    table: String,
    key: String,
    records: Vec<Record>,
}
const BAD: &str =
    "invalid Base records: supply 1-100 records with unique scalar fields and IDs only for updates";
const UNKNOWN: &str = "Base write unconfirmed; inspect destination before retrying";
const FAILED: &str = "Base verification failed; write may have succeeded, inspect destination";
impl Write {
    fn parse(
        lark: bool,
        update: bool,
        url: &str,
        table: String,
        payload: &str,
        key: String,
    ) -> Result<Self, String> {
        let token = site::base(url, lark)?;
        if !valid_id(&table) || !uuid4(&key) {
            return Err("invalid table ID or lowercase UUIDv4 client token".into());
        }
        let records = Self::records(payload, update)?;
        Ok(Self {
            lark,
            update,
            token,
            table,
            key,
            records,
        })
    }
    fn records(payload: &str, update: bool) -> Result<Vec<Record>, String> {
        if payload.len() > LIMIT {
            return Err("Base payload exceeds 1 MiB".into());
        }
        let raw: Vec<&serde_json::value::RawValue> =
            serde_json::from_str(payload).map_err(|_| BAD)?;
        if !(1..=100).contains(&raw.len()) {
            return Err(BAD.into());
        }
        let records: Vec<Record> = raw
            .into_iter()
            .map(|r| {
                if !r.get().starts_with('{') {
                    return Err(BAD);
                }
                serde_json::from_str(r.get()).map_err(|_| BAD)
            })
            .collect::<Result<_, _>>()?;
        let mut ids = HashSet::new();
        if records.iter().any(|r| {
            r.fields.is_empty()
                || if update {
                    r.record_id.is_empty() || !ids.insert(&r.record_id)
                } else {
                    !r.record_id.is_empty()
                }
        }) {
            return Err(BAD.into());
        }
        Ok(records)
    }
    fn authorize(&self, op: &str, business_key: Option<&str>) -> Result<(), String> {
        let prefix = if self.lark { "LARK" } else { "FEISHU" };
        let env = |k: &str| std::env::var(format!("{prefix}_BASE_WRITE_{k}")).ok();
        if env("URL")
            .and_then(|url| site::base(&url, self.lark).ok())
            .as_ref()
            != Some(&self.token)
            || env("TABLE").as_ref() != Some(&self.table)
            || env("MODE").as_deref() != Some(op)
            || business_key.is_some_and(|key| env("KEY").as_deref() != Some(key))
        {
            return Err("Base write target not enabled for operation".into());
        }
        Ok(())
    }
    fn body(&self) -> Result<Vec<u8>, String> {
        let body = serde_json::to_vec(&json!({"records":self.records})).map_err(|_| BAD)?;
        if body.len() > LIMIT {
            return Err("Base request exceeds 1 MiB".into());
        }
        Ok(body)
    }
    fn execute(&self) -> Result<String, String> {
        self.authorize(if self.update { "update" } else { "create" }, None)?;
        self.submit(self.body()?, &self.records)
    }
    fn submit(&self, body: Vec<u8>, expected: &[Record]) -> Result<String, String> {
        let (op, scope) = if self.update {
            ("update", "base:record:update")
        } else {
            ("create", "base:record:create")
        };
        let path = format!(
            "/open-apis/bitable/v1/apps/{}/tables/{}/records/batch_",
            self.token, self.table
        );
        let ack = Api::base_post(
            self.lark,
            scope,
            &format!("{path}{op}?client_token={}", self.key),
            body,
        )?;
        let rows = ack["records"]
            .as_array()
            .filter(|rs| rs.len() == self.records.len())
            .ok_or(UNKNOWN)?;
        let mut ids = Vec::new();
        for (r, row) in self.records.iter().zip(rows) {
            let id = row["record_id"]
                .as_str()
                .filter(|s| valid_id(s))
                .ok_or(UNKNOWN)?;
            if ids.contains(&id) || (self.update && id != r.record_id) {
                return Err(UNKNOWN.into());
            }
            ids.push(id);
        }
        let body = serde_json::to_vec(&json!({"record_ids":ids})).map_err(|_| FAILED)?;
        let data = Api::base_post(self.lark, "base:record:read", &format!("{path}get"), body)
            .map_err(|_| FAILED)?;
        Self::verify(expected, &ids, &data)?;
        serde_json::to_string(&ids).map_err(|_| FAILED.into())
    }
    fn verify(expected: &[Record], ids: &[&str], data: &Value) -> Result<(), String> {
        for k in ["forbidden_record_ids", "absent_record_ids"] {
            if data
                .get(k)
                .is_some_and(|v| !v.is_null() && !v.as_array().is_some_and(Vec::is_empty))
            {
                return Err(FAILED.into());
            }
        }
        let rows = data["records"]
            .as_array()
            .filter(|rs| rs.len() == ids.len())
            .ok_or(FAILED)?;
        for (r, id) in expected.iter().zip(ids) {
            let fields = rows
                .iter()
                .find(|row| row["record_id"] == *id)
                .and_then(|row| row["fields"].as_object())
                .ok_or(FAILED)?;
            if !r
                .fields
                .iter()
                .all(|(k, v)| fields.get(k).is_some_and(|actual| same(actual, v)))
            {
                return Err(FAILED.into());
            }
        }
        Ok(())
    }
}
macro_rules! bind {
    ($name:ident,$lark:expr,$update:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                let param = |i| {
                    b.get_parameter_value(i)
                        .as_str()
                        .map_err(|_| "expected a non-null string".to_owned())
                };
                match param(0).and_then(|url| {
                    Write::parse($lark, $update, &url, param(1)?, &param(2)?, param(3)?)
                }) {
                    Ok(plan) => {
                        b.add_result_column("verified_records", TypeId::BigInt);
                        b.add_result_column("record_ids", TypeId::Varchar);
                        FfiBindData::<Write>::set(info, plan)
                    }
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
bind!(feishu, false, false);
bind!(lark, true, false);
bind!(cn_update, false, true);
bind!(en_update, true, true);
quack_rs::table_init_callback!(init, |info| {
    unsafe {
        InitInfo::new(info).set_max_threads(1);
        FfiInitData::<bool>::set(info, false)
    }
});
quack_rs::table_scan_callback!(scan, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let (Some(plan), Some(done)) = (
            FfiBindData::<Write>::get_from_function(info),
            FfiInitData::<bool>::get_mut(info),
        ) else {
            FunctionInfo::new(info).set_error("missing write plan");
            return;
        };
        if std::mem::replace(done, true) {
            return;
        }
        match plan.execute() {
            Ok(ids) => {
                chunk.writer(0).write_i64(0, plan.records.len() as i64);
                chunk.writer(1).write_varchar(0, &ids);
                chunk.set_size(1)
            }
            Err(e) => FunctionInfo::new(info).set_error(&e),
        }
    }
});
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    complex::register(con)?;
    upsert::register(con)?;
    for (name, binder) in [
        (
            "create_feishu_base_records",
            feishu as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
        ),
        ("create_lark_base_records", lark),
        ("update_feishu_base_records", cn_update),
        ("update_lark_base_records", en_update),
    ] {
        con.register_table(
            TableFunctionBuilder::new(name)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .param(TypeId::Varchar)
                .bind(binder)
                .init(init)
                .scan(scan),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(update: bool, s: &str) -> bool {
        Write::parse(
            false,
            update,
            "https://team.feishu.cn/base/demo",
            "tbl".into(),
            s,
            "12345678-1234-4234-8234-123456789abc".into(),
        )
        .is_ok()
    }
    #[test]
    fn reject_ambiguous() {
        for s in [
            r#"[{"fields":{"a":1,"\u0061":2}}]"#,
            r#"[{"fields":{"x":null}}]"#,
            r#"[{"fields":{"x":{}}}]"#,
            r#"[{"record_id":"","fields":{"x":true}}]"#,
            r#"[{"fields":{"x":true},"extra":2}]"#,
            "[]",
        ] {
            assert!(!parse(false, s))
        }
        let row = r#"{"record_id":"rec","fields":{"x":true}}"#;
        assert!(!parse(true, &format!("[{row},{row}]")));
        assert!(!parse(false, &format!("[{row}]")));
        assert!(parse(true, &format!("[{row}]")));
    }
    #[test]
    fn batch_limits() {
        for n in [100, 101] {
            assert_eq!(
                parse(
                    false,
                    &format!("[{}]", vec![r#"{"fields":{"a":"001"}}"#; n].join(","))
                ),
                n == 100
            )
        }
        assert!(!parse(false, &" ".repeat(LIMIT + 1)));
    }
}
