//! One field per scan. Metadata fixes the columns even for empty results.
use super::{Column, Kind, Snapshot, MAX_BYTES};
use serde_json::Value;
const BAD: &str = "invalid Base item; use the raw Base reader";
const LARGE: &str = "Base items exceed 32 MiB";
fn columns(code: &str) -> Result<&'static [&'static str], String> {
    Ok(match code {
        "1" => &["text", "segment_type", "link"],
        "4" => &["label"],
        "11" => &["user_id", "name", "en_name", "email", "avatar_url"],
        "15" => &["text", "link"],
        "17" => &[
            "file_token",
            "name",
            "mime_type",
            "size_bytes",
            "url",
            "tmp_url",
        ],
        "18" | "21" => &["linked_record_id"],
        _ => return Err("unsupported Base field type for expansion".into()),
    })
}
fn string(v: &Value) -> Result<Value, String> {
    v.as_str()
        .filter(|s| !s.contains('\0'))
        .map(Value::from)
        .ok_or_else(|| BAD.into())
}
fn required(v: &Value) -> Result<Value, String> {
    if v.as_str().is_some_and(|s| !s.trim().is_empty()) {
        string(v)
    } else {
        Err(BAD.into())
    }
}
fn optional(v: &Value) -> Result<Value, String> {
    if v.is_null() {
        Ok(Value::Null)
    } else {
        string(v)
    }
}
fn decode(code: &str, v: &Value) -> Result<Vec<Value>, String> {
    Ok(match code {
        "1" if v.is_string() => vec![string(v)?, Value::Null, Value::Null],
        "1" => vec![
            string(&v["text"])?,
            optional(&v["type"])?,
            optional(&v["link"])?,
        ],
        "4" => vec![required(v)?],
        "11" => vec![
            required(&v["id"])?,
            optional(&v["name"])?,
            optional(&v["en_name"])?,
            optional(&v["email"])?,
            optional(&v["avatar_url"])?,
        ],
        "15" => vec![optional(&v["text"])?, required(&v["link"])?],
        "17" => {
            let size = &v["size"];
            if !size.is_null() && !size.as_i64().is_some_and(|x| x >= 0) {
                return Err(BAD.into());
            }
            vec![
                required(&v["file_token"])?,
                optional(&v["name"])?,
                optional(&v["type"])?,
                size.clone(),
                optional(&v["url"])?,
                optional(&v["tmp_url"])?,
            ]
        }
        "18" | "21" => {
            let id = if v.is_object() { &v["record_id"] } else { v };
            if !id.as_str().is_some_and(crate::base::valid_id) {
                return Err(BAD.into());
            }
            vec![string(id)?]
        }
        _ => return Err(BAD.into()),
    })
}
fn items<'a>(code: &str, v: &'a Value) -> Result<&'a [Value], String> {
    if v.is_null() {
        return Ok(&[]);
    }
    if (code == "1" && v.is_string()) || (code == "15" && v.is_object()) {
        return Ok(std::slice::from_ref(v));
    }
    let list = if matches!(code, "18" | "21") && v.is_object() {
        &v["link_record_ids"]
    } else {
        v
    };
    list.as_array().map(Vec::as_slice).ok_or_else(|| BAD.into())
}
fn append(
    s: &mut Snapshot,
    remaining: &mut usize,
    code: &str,
    id: &str,
    v: &Value,
) -> Result<(), String> {
    for (index, item) in items(code, v)?.iter().enumerate() {
        if s.len >= 1_000_000 / s.cols.len() {
            return Err("Base items exceed one million cells".into());
        }
        let mut row = vec![Value::from(id), Value::from(index + 1)];
        row.extend(decode(code, item)?);
        row.push(Value::String(item.to_string()));
        if row.len() != s.cols.len() {
            return Err(BAD.into());
        }
        for (col, value) in s.cols.iter_mut().zip(row) {
            *remaining = remaining
                .checked_sub(value.as_str().map_or(8, str::len))
                .ok_or(LARGE)?;
            col.values.push(value);
        }
        s.len += 1;
    }
    Ok(())
}
pub(super) fn fetch(lark: bool, url: &str, table: &str, field: &str) -> Result<Snapshot, String> {
    if field.trim().is_empty() || field.len() > 1024 || field.contains('\0') {
        return Err("invalid Base field name".into());
    }
    let (mut fields, mut records) = crate::base::typed_readers(lark, url, table, None, false)?;
    let mut found = None;
    loop {
        let page = fields.page()?;
        if page.is_empty() {
            break;
        }
        for f in page {
            if f[1].as_deref() == Some(field) && found.replace(f[2].clone().ok_or(BAD)?).is_some() {
                return Err("ambiguous Base field".into());
            }
        }
    }
    let code = found.ok_or("unknown Base field")?;
    let cols = ["record_id", "item_index"]
        .into_iter()
        .chain(columns(&code)?.iter().copied())
        .chain(["item_json"])
        .map(|name| Column {
            name: name.into(),
            ty: if matches!(name, "item_index" | "size_bytes") {
                Kind::Int
            } else {
                Kind::Text
            },
            values: vec![],
        })
        .collect();
    let mut s = Snapshot { cols, len: 0 };
    let mut input = MAX_BYTES;
    let mut output = MAX_BYTES;
    loop {
        let page = records.page()?;
        if page.is_empty() {
            break;
        }
        for row in page {
            let id = row[0].as_deref().ok_or(BAD)?;
            let json = row[1].as_deref().ok_or(BAD)?;
            input = input.checked_sub(id.len() + json.len()).ok_or(LARGE)?;
            let values: Value = serde_json::from_str(json).map_err(|_| BAD)?;
            append(&mut s, &mut output, &code, id, &values[field])?;
        }
    }
    Ok(s)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn invalid_shapes() {
        for (code, v) in [
            ("11", json!({"id":""})),
            ("1", json!({"text":"x\0y"})),
            ("17", json!({"file_token":"a","size":1.5})),
            ("21", json!("a/b")),
            ("15", json!({})),
            ("4", json!(false)),
        ] {
            assert!(decode(code, &v).is_err())
        }
        assert!(items("18", &json!({"other":[]})).is_err());
    }
    #[test]
    fn links() {
        assert_eq!(
            decode("18", &json!({"record_id":"rec2"})).unwrap(),
            [json!("rec2")]
        );
        assert!(items("1", &Value::Null).unwrap().is_empty());
    }
    #[test]
    fn limits() {
        let mut s = Snapshot {
            len: 0,
            cols: (0..4)
                .map(|_| Column {
                    name: String::new(),
                    ty: Kind::Text,
                    values: vec![],
                })
                .collect(),
        };
        let v = json!(["a"]);
        assert_eq!(append(&mut s, &mut 1, "4", "rec", &v).unwrap_err(), LARGE);
        s.len = 250000;
        assert!(append(&mut s, &mut 100, "4", "rec", &v)
            .unwrap_err()
            .contains("million"));
    }
}
