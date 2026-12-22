//! Business-key matching over the entire visible table, with a mandatory preview.
use super::*;
use ring::digest::{digest, SHA256};
use std::fmt::Write as _;

const KEY: &str = "Base upsert requires a nonblank unique text key without surrounding whitespace";
const TYPE: &str =
    "Base upsert requires known text, number or checkbox fields with matching values";
const SIZE: &str = "Base upsert exceeds 32 MiB of remote record data";
struct Approval {
    plan: String,
    create: String,
    update: String,
}
struct Upsert {
    lark: bool,
    url: String,
    table: String,
    key: String,
    records: Vec<Record>,
    approval: Option<Approval>,
}
struct Summary {
    counts: [usize; 3],
    plan: String,
    actions: String,
}
fn key_of<'a>(fields: &'a Fields, key: &str) -> Result<&'a str, String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.trim() == *v && !v.contains('\0'))
        .ok_or_else(|| KEY.into())
}
fn matches_type(value: &Value, ty: &str) -> bool {
    match ty {
        "1" => value.is_string(),
        "2" => value.is_number(),
        "7" => value.is_boolean(),
        _ => false,
    }
}
impl Upsert {
    fn parse(
        lark: bool,
        apply: bool,
        arg: impl Fn(usize) -> Result<String, String>,
    ) -> Result<Self, String> {
        let url = arg(0)?;
        site::base(&url, lark)?;
        let table = arg(1)?;
        if !valid_id(&table) {
            return Err("invalid table ID".into());
        }
        let key = arg(2)?;
        let records = Write::records(&arg(3)?, false)?;
        let mut seen = HashSet::new();
        for r in &records {
            if !seen.insert(key_of(&r.fields, &key)?) {
                return Err("duplicate input business key".into());
            }
        }
        let approval = if apply {
            let plan = arg(4)?;
            let create = arg(5)?;
            let update = arg(6)?;
            if plan.len() != 64
                || !plan.bytes().all(|b| b.is_ascii_hexdigit())
                || !uuid4(&create)
                || !uuid4(&update)
                || create == update
            {
                return Err(
                    "expected preview plan and two distinct lowercase UUIDv4 tokens".into(),
                );
            }
            Some(Approval {
                plan,
                create,
                update,
            })
        } else {
            None
        };
        Ok(Self {
            lark,
            url,
            table,
            key,
            records,
            approval,
        })
    }
    fn snapshot(&self) -> Result<BTreeMap<String, Record>, String> {
        let (mut fields, mut rows) =
            crate::base::typed_readers(self.lark, &self.url, &self.table, None, false)?;
        let mut schema = BTreeMap::new();
        loop {
            let page = fields.page()?;
            if page.is_empty() {
                break;
            }
            for f in page {
                let name = f[1].as_ref().ok_or(TYPE)?;
                let ty = f[2].as_ref().ok_or(TYPE)?;
                if name.len() > 1024
                    || schema.len() >= 512
                    || schema.insert(name.clone(), ty.clone()).is_some()
                {
                    return Err("ambiguous or oversized Base schema".into());
                }
            }
        }
        let mut wanted = BTreeMap::new();
        for record in &self.records {
            for (field, v) in &record.fields {
                if !matches_type(v, schema.get(field).ok_or(TYPE)?) {
                    return Err(TYPE.into());
                }
            }
            wanted.insert(key_of(&record.fields, &self.key)?, &record.fields);
        }
        let mut remaining = 32 * 1024 * 1024usize;
        let mut seen = HashSet::new();
        let mut matched = BTreeMap::new();
        loop {
            let page = rows.page()?;
            if page.is_empty() {
                break;
            }
            for row in page {
                let id = row[0].as_ref().ok_or("missing record ID")?;
                let raw = row[1].as_ref().ok_or(KEY)?;
                remaining = remaining.checked_sub(id.len() + raw.len()).ok_or(SIZE)?;
                let mut current: Fields = serde_json::from_str(raw).map_err(|_| TYPE)?;
                let key = key_of(&current, &self.key)?.to_owned();
                if !seen.insert(key.clone()) {
                    return Err("duplicate remote business key".into());
                }
                if let Some(input) = wanted.get(key.as_str()) {
                    current.retain(|k, _| input.contains_key(k));
                    for (k, v) in &current {
                        if !v.is_null() && !matches_type(v, schema.get(k).ok_or(TYPE)?) {
                            return Err(TYPE.into());
                        }
                    }
                    matched.insert(
                        key,
                        Record {
                            record_id: id.clone(),
                            fields: current,
                        },
                    );
                }
            }
        }
        Ok(matched)
    }
    fn run(&self) -> Result<Summary, String> {
        let token = site::base(&self.url, self.lark)?;
        let batch = |update| Write {
            lark: self.lark,
            token: token.clone(),
            table: self.table.clone(),
            update,
            key: String::new(),
            records: vec![],
        };
        let mut create = batch(false);
        let mut update = batch(true);
        if let Some(a) = &self.approval {
            create.authorize("upsert", Some(&self.key))?;
            create.key = a.create.clone();
            update.key = a.update.clone()
        }
        let current = self.snapshot()?;
        let mut expected = Vec::new();
        let mut actions = Vec::new();
        for r in &self.records {
            let Some(old) = current.get(key_of(&r.fields, &self.key)?) else {
                create.records.push(r.clone());
                actions.push("create");
                continue;
            };
            let mut change = r.clone();
            change.record_id = old.record_id.clone();
            change
                .fields
                .retain(|k, v| k != &self.key && !old.fields.get(k).is_some_and(|a| same(a, v)));
            if change.fields.is_empty() {
                actions.push("skip");
                continue;
            }
            actions.push("update");
            update.records.push(change);
            expected.push(Record {
                record_id: old.record_id.clone(),
                fields: r.fields.clone(),
            });
        }
        // Validate both encoded batches before sending either. The key is checked on readback only.
        let new_body = create.body()?;
        let patch = update.body()?;
        let bytes = serde_json::to_vec(&(
            "upsert-v1",
            self.lark,
            token,
            &self.table,
            &self.key,
            &self.records,
            current,
            &actions,
        ))
        .map_err(|_| BAD)?;
        let mut plan = String::new();
        for byte in digest(&SHA256, &bytes).as_ref() {
            write!(plan, "{byte:02x}").map_err(|_| BAD)?
        }
        let c = create.records.len();
        let u = update.records.len();
        let summary = Summary {
            counts: [c, u, self.records.len() - c - u],
            plan,
            actions: serde_json::to_string(&actions).map_err(|_| BAD)?,
        };
        if let Some(a) = &self.approval {
            if a.plan != summary.plan {
                return Err("stale Base upsert plan; preview again".into());
            }
            if u > 0 {
                update
                    .submit(patch, &expected)
                    .map_err(|e| format!("Base upsert update failed; no creates attempted: {e}"))?;
            }
            if c > 0 {
                create.submit(new_body,&create.records).map_err(|e|format!("Base upsert create failed after {u} verified updates; inspect destination: {e}"))?;
            }
        }
        Ok(summary)
    }
}
macro_rules! bind_upsert {
    ($name:ident,$lark:expr,$apply:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                match Upsert::parse($lark, $apply, |i| {
                    b.get_parameter_value(i as u64)
                        .as_str()
                        .map_err(|_| "expected a non-null string".to_owned())
                }) {
                    Ok(plan) => {
                        for name in ["create_count", "update_count", "skip_count"] {
                            b.add_result_column(name, TypeId::BigInt);
                        }
                        for name in ["plan_id", "actions"] {
                            b.add_result_column(name, TypeId::Varchar);
                        }
                        FfiBindData::<Upsert>::set(info, plan)
                    }
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
bind_upsert!(cn_preview, false, false);
bind_upsert!(en_preview, true, false);
bind_upsert!(cn_apply, false, true);
bind_upsert!(en_apply, true, true);
quack_rs::table_scan_callback!(scan_upsert, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let (Some(plan), Some(done)) = (
            FfiBindData::<Upsert>::get_from_function(info),
            FfiInitData::<bool>::get_mut(info),
        ) else {
            FunctionInfo::new(info).set_error("missing upsert plan");
            return;
        };
        if std::mem::replace(done, true) {
            return;
        }
        match plan.run() {
            Ok(s) => {
                for (i, n) in s.counts.iter().enumerate() {
                    chunk.writer(i).write_i64(0, *n as i64)
                }
                chunk.writer(3).write_varchar(0, &s.plan);
                chunk.writer(4).write_varchar(0, &s.actions);
                chunk.set_size(1)
            }
            Err(e) => FunctionInfo::new(info).set_error(&e),
        }
    }
});
pub(super) unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, binder, arity) in [
        (
            "preview_feishu_base_upsert",
            cn_preview as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
            4,
        ),
        ("preview_lark_base_upsert", en_preview, 4),
        ("upsert_feishu_base_records", cn_apply, 7),
        ("upsert_lark_base_records", en_apply, 7),
    ] {
        let mut f = TableFunctionBuilder::new(name);
        for _ in 0..arity {
            f = f.param(TypeId::Varchar)
        }
        con.register_table(f.bind(binder).init(init).scan(scan_upsert))?;
    }
    Ok(())
}
