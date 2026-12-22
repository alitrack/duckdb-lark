//! Base metadata fixes the SQL schema even when all records are empty.
use super::{headers, Column, Kind, Snapshot, MAX_BYTES};
use serde_json::Value;
use std::collections::HashMap;

fn field_kind(code: &str) -> Kind {
    match code {
        "2" => Kind::Float,
        "7" => Kind::Bool,
        "5" | "1001" | "1002" => Kind::Int,
        _ => Kind::Text,
    }
}

fn validate(ty: Kind, v: &Value) -> Result<(), String> {
    let ok = v.is_null()
        || match ty {
            Kind::Float => {
                v.as_f64().is_some_and(f64::is_finite)
                    && !v.as_i64().is_some_and(|n| n.unsigned_abs() > 1 << 53)
                    && !v.as_u64().is_some_and(|n| n > 1 << 53)
            }
            Kind::Int => v.as_i64().is_some(),
            Kind::Bool => v.is_boolean(),
            _ => !v.as_str().is_some_and(|s| s.contains('\0')),
        };
    if ok {
        Ok(())
    } else {
        Err("Base value incompatible with field type; use the raw Base reader".into())
    }
}

pub(super) fn fetch(
    lark: bool,
    url: &str,
    table: &str,
    option: Option<&str>,
    search: bool,
) -> Result<Snapshot, String> {
    let (mut fields, mut records) = crate::base::typed_readers(lark, url, table, option, search)?;
    let mut keys = vec![Value::from("record_id")];
    let mut types = vec![Kind::Text];
    let mut lookup = HashMap::new();
    loop {
        let page = fields.page()?;
        if page.is_empty() {
            break;
        }
        for field in page {
            if lookup.len() >= 512 {
                return Err("Base auto exceeds 512 fields".into());
            }
            let name = field[1].as_deref().ok_or("missing Base field name")?;
            if name.is_empty()
                || name.len() > 1024
                || lookup.insert(name.to_owned(), keys.len()).is_some()
            {
                return Err("invalid or duplicate Base field name".into());
            }
            keys.push(Value::from(name));
            types.push(field_kind(
                field[2].as_deref().ok_or("missing Base field type")?,
            ));
        }
    }
    if lookup.is_empty() {
        return Err("Base has no readable fields".into());
    }
    if !records.projection().is_empty() {
        let all = std::mem::take(&mut lookup);
        let all_types = types.clone();
        keys.truncate(1);
        types.truncate(1);
        for name in records.projection() {
            let i = *all.get(name).ok_or("unknown projected Base field")?;
            lookup.insert(name.clone(), keys.len());
            keys.push(Value::from(name.as_str()));
            types.push(all_types[i]);
        }
    }
    let mut cols: Vec<_> = headers(&keys, 1)?
        .into_iter()
        .zip(types)
        .map(|(name, ty)| Column {
            name,
            ty,
            values: Vec::new(),
        })
        .collect();
    let mut remaining = MAX_BYTES;
    let mut len = 0;
    loop {
        let page = records.page()?;
        if page.is_empty() {
            break;
        }
        for record in page {
            if len >= 1_000_000 / cols.len() {
                return Err("Base auto exceeds 1000000 cells".into());
            }
            let id = record[0].as_deref().ok_or("missing Base record ID")?;
            let json = record[1].as_deref().ok_or("missing Base record fields")?;
            remaining = remaining
                .checked_sub(json.len() + id.len())
                .ok_or("Base auto exceeds 32 MiB of record JSON and IDs")?;
            let values: serde_json::Map<String, Value> =
                serde_json::from_str(json).map_err(|_| "invalid Base record fields")?;
            cols[0].values.push(Value::from(id));
            for col in &mut cols[1..] {
                col.values.push(Value::Null);
            }
            for (key, value) in values {
                let index = *lookup
                    .get(&key)
                    .ok_or("unknown Base field; refresh the schema or use the raw Base reader")?;
                validate(cols[index].ty, &value)?;
                cols[index].values[len] = value;
            }
            len += 1;
        }
    }
    Ok(Snapshot { cols, len })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn strict_types() {
        for (code, v) in [
            ("2", json!("001")),
            ("2", json!(9007199254740993u64)),
            ("7", json!(1)),
            ("5", json!(0.5)),
            ("1", json!("x\0y")),
        ] {
            assert!(validate(field_kind(code), &v).is_err());
        }
        for code in ["5", "1001", "1002"] {
            assert_eq!(field_kind(code), Kind::Int);
        }
        assert_eq!(field_kind("9999"), Kind::Text);
        assert!(validate(Kind::Bool, &Value::Null).is_ok());
    }
}
