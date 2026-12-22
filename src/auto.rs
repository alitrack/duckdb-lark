//! Opt-in header and type inference over a single bounded bind-time snapshot.
mod base;
mod items;
use crate::{
    range,
    sheets::{Plan, Reader},
    site,
};
use chrono::NaiveDate;
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use serde_json::Value;
use std::collections::HashSet;

const MAX_BYTES: usize = 32 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Empty,
    Bool,
    Int,
    Float,
    Date,
    Text,
}
fn date(s: &str) -> Option<i32> {
    if s.len() != 10
        || s.as_bytes()[4] != b'-'
        || s.as_bytes()[7] != b'-'
        || !s.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        || s.starts_with("0000")
    {
        return None;
    }
    let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
    (d.to_string() == s).then(|| (d - NaiveDate::default()).num_days() as i32)
}
fn kind(v: &Value) -> Kind {
    match v {
        Value::Null => Kind::Empty,
        Value::Bool(_) => Kind::Bool,
        Value::Number(n) if n.as_i64().is_some() => Kind::Int,
        Value::Number(n)
            if !n.is_u64()
                && n.as_f64().is_some_and(f64::is_finite)
                && n.to_string().contains(['.', 'e', 'E']) =>
        {
            Kind::Float
        }
        Value::String(s) if date(s).is_some() => Kind::Date,
        _ => Kind::Text,
    }
}
fn infer(col: &[Value]) -> Kind {
    use Kind::*;
    let mut ty = Empty;
    let mut large = false;
    for v in col {
        large |= v.as_i64().is_some_and(|x| x.unsigned_abs() > 1 << 53);
        ty = match (ty, kind(v)) {
            (Empty, b) => b,
            (a, Empty) => a,
            (Int, Float) | (Float, Int) => Float,
            (a, b) if a == b => a,
            _ => Text,
        };
        if ty == Text || (ty == Float && large) {
            return Text;
        }
    }
    if ty == Empty {
        Text
    } else {
        ty
    }
}
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => v.to_string(),
    }
}
fn headers(row: &[Value], left: usize) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for (i, v) in row.iter().enumerate() {
        let mut base = text(v).trim().to_string();
        if base.contains('\0') || base.len() > 1024 {
            return Err("invalid or oversized header".into());
        }
        if base.is_empty() {
            base = range::col(left + i)
        }
        let mut name = base.clone();
        let mut n = 1;
        while !seen.insert(name.to_ascii_lowercase()) {
            n += 1;
            name = format!("{base}_{n}")
        }
        names.push(name);
    }
    Ok(names)
}
struct Column {
    name: String,
    ty: Kind,
    values: Vec<Value>,
}
struct Snapshot {
    cols: Vec<Column>,
    len: usize,
}
fn fetch(lark: bool, link: &str, area: &str) -> Result<Snapshot, String> {
    let mut plan = Plan {
        token: site::parse(link, lark)?,
        lark,
        raw: false,
        rect: None,
    };
    let rect = if let Some(named) = area.strip_prefix('@') {
        let (title, cells) = named.rsplit_once('!').ok_or("expected @title!A1:B2")?;
        if title.is_empty() {
            return Err("missing worksheet title".into());
        }
        range::parse(&format!("x!{cells}"))?;
        let tabs = Reader::new(plan.clone())?.page()?;
        let mut ids = tabs
            .iter()
            .filter(|r| r[1].as_deref() == Some(title))
            .filter_map(|r| r[0].as_deref());
        let id = ids.next().ok_or("worksheet title not found")?;
        if ids.next().is_some() {
            return Err("ambiguous worksheet title".into());
        }
        range::parse(&format!("{id}!{cells}"))?
    } else {
        range::parse(area)?
    };
    let (left, len) = (rect.left, rect.height() - 1);
    plan.rect = Some(rect);
    let mut reader = Reader::new(plan)?;
    let mut remaining = MAX_BYTES;
    let mut cols: Vec<Column> = vec![];
    loop {
        let page = reader.fetch(true)?;
        if page.is_empty() {
            break;
        }
        for row in page {
            let cells = row
                .into_iter()
                .map(|s| match s {
                    None => Ok(Value::Null),
                    Some(s) => {
                        remaining = remaining
                            .checked_sub(s.len())
                            .ok_or("auto snapshot exceeds 32 MiB of cell JSON")?;
                        serde_json::from_str(&s).map_err(|_| "invalid cell JSON")
                    }
                })
                .collect::<Result<Vec<Value>, &str>>()?;
            if cols.is_empty() {
                cols = headers(&cells, left)?
                    .into_iter()
                    .map(|name| Column {
                        name,
                        ty: Kind::Text,
                        values: Vec::with_capacity(len),
                    })
                    .collect()
            } else {
                for (col, v) in cols.iter_mut().zip(cells) {
                    col.values.push(v)
                }
            }
        }
    }
    if cols.is_empty() || cols.iter().any(|c| c.values.len() != len) {
        return Err("incomplete auto snapshot".into());
    }
    for col in &mut cols {
        col.ty = infer(&col.values)
    }
    Ok(Snapshot { cols, len })
}
enum Source {
    Sheet,
    Base,
    Search,
    Items,
}
macro_rules! bind {
    ($name:ident,$lark:expr,$source:ident) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                let param = |i| {
                    b.get_parameter_value(i)
                        .as_str()
                        .map_err(|_| "expected a non-null string".to_owned())
                };
                match param(0).and_then(|url| match Source::$source {
                    Source::Items => items::fetch($lark, &url, &param(1)?, &param(2)?),
                    Source::Sheet => fetch($lark, &url, &param(1)?),
                    source @ (Source::Base | Source::Search) => {
                        let option = if b.parameter_count() == 3 {
                            Some(param(2)?)
                        } else {
                            None
                        };
                        base::fetch(
                            $lark,
                            &url,
                            &param(1)?,
                            option.as_deref(),
                            matches!(source, Source::Search),
                        )
                    }
                }) {
                    Ok(s) => {
                        for c in &s.cols {
                            b.add_result_column(
                                &c.name,
                                match c.ty {
                                    Kind::Bool => TypeId::Boolean,
                                    Kind::Int => TypeId::BigInt,
                                    Kind::Float => TypeId::Double,
                                    Kind::Date => TypeId::Date,
                                    _ => TypeId::Varchar,
                                },
                            );
                        }
                        b.set_cardinality(s.len as u64, true);
                        FfiBindData::<Snapshot>::set(info, s)
                    }
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
bind!(feishu, false, Sheet);
bind!(lark, true, Sheet);
bind!(cn_base, false, Base);
bind!(en_base, true, Base);
bind!(cn_search, false, Search);
bind!(en_search, true, Search);
bind!(cn_items, false, Items);
bind!(en_items, true, Items);
quack_rs::table_init_callback!(init, |info| {
    unsafe {
        InitInfo::new(info).set_max_threads(1);
        FfiInitData::<usize>::set(info, 0)
    }
});
quack_rs::table_scan_callback!(scan, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let (Some(s), Some(offset)) = (
            FfiBindData::<Snapshot>::get_from_function(info),
            FfiInitData::<usize>::get_mut(info),
        ) else {
            FunctionInfo::new(info).set_error("missing auto snapshot");
            return;
        };
        let n = (s.len - *offset).min(libduckdb_sys::duckdb_vector_size() as usize);
        if n == 0 {
            return;
        }
        for (i, c) in s.cols.iter().enumerate() {
            let mut w = chunk.writer(i);
            for (j, v) in c.values[*offset..*offset + n].iter().enumerate() {
                if v.is_null() {
                    w.set_null(j);
                    continue;
                }
                // Same immutable values and column kind used to bind the physical DuckDB type.
                match c.ty {
                    Kind::Bool => w.write_bool(j, v.as_bool().unwrap()),
                    Kind::Int => w.write_i64(j, v.as_i64().unwrap()),
                    Kind::Float => w.write_f64(j, v.as_f64().unwrap()),
                    Kind::Date => w.write_date(j, date(v.as_str().unwrap()).unwrap()),
                    _ => w.write_varchar(j, &text(v)),
                }
            }
        }
        *offset += n;
        chunk.set_size(n);
    }
});
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, binder, arity) in [
        (
            "read_feishu_sheet_auto",
            feishu as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
            2,
        ),
        ("read_lark_sheet_auto", lark, 2),
        ("unnest_feishu_base", cn_items, 3),
        ("unnest_lark_base", en_items, 3),
        ("search_feishu_base_auto", cn_search, 3),
        ("search_lark_base_auto", en_search, 3),
        ("read_feishu_base_auto", cn_base, 2),
        ("read_lark_base_auto", en_base, 2),
        ("read_feishu_base_view_auto", cn_base, 3),
        ("read_lark_base_view_auto", en_base, 3),
    ] {
        let mut f = TableFunctionBuilder::new(name);
        for _ in 0..arity {
            f = f.param(TypeId::Varchar);
        }
        con.register_table(f.bind(binder).init(init).scan(scan))?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn names() {
        assert_eq!(
            headers(
                &[json!(" ID "), json!("id"), json!("ID_2"), Value::Null],
                26
            )
            .unwrap(),
            ["ID", "id_2", "ID_2_2", "AC"]
        );
        assert!(headers(&[json!("x\0")], 1).is_err());
    }
    #[test]
    fn types() {
        for (v, k) in [
            (json!([null]), Kind::Text),
            (json!(["001", "002"]), Kind::Text),
            (json!([1, null, 2]), Kind::Int),
            (json!([1, 2.25]), Kind::Float),
            (json!([9007199254740993_i64, 1.1]), Kind::Text),
            (json!([true, 1]), Kind::Text),
            (json!([false, null]), Kind::Bool),
            (json!(["2025-02-29"]), Kind::Text),
            (json!(["2024-02-29"]), Kind::Date),
        ] {
            assert_eq!(infer(v.as_array().unwrap()), k)
        }
    }
    #[test]
    fn epoch() {
        assert_eq!(date("1970-01-01"), Some(0));
        assert_eq!(date("1969-12-31"), Some(-1));
    }
}
