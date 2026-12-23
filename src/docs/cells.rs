//! Collect one pinned revision before resolving references across block pages.
use super::{id, text, Reader, Rows, Value};
use std::collections::HashMap;
pub(super) const COLUMNS: &[&str] = &[
    "document_id",
    "revision_id",
    "table_id",
    "row_no",
    "column_no",
    "cell_id",
    "cell_text",
    "text_partial",
    "merge_json",
    "child_ids",
];
const MAX_BYTES: usize = 32 * 1024 * 1024;
type Index = HashMap<String, String>;
fn dimension(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .filter(|n| (1..=100_000).contains(n))
        .map(|n| n as usize)
        .ok_or_else(|| "invalid Docs table dimension".into())
}
fn children(v: &Value) -> Result<&[Value], String> {
    match &v["children"] {
        Value::Null => Ok(&[]),
        Value::Array(a) => Ok(a),
        _ => Err("invalid Docs children".into()),
    }
}
fn take(index: &mut Index, key: &str, parent: &str) -> Result<Value, String> {
    let raw = index
        .remove(key)
        .ok_or("missing or reused Docs table reference")?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "invalid Docs block JSON")?;
    if v["parent_id"] != parent {
        return Err("Docs table parent mismatch".into());
    }
    Ok(v)
}
fn paragraph(v: &Value, partial: &mut bool) -> Result<String, String> {
    let field = match v["block_type"].as_u64() {
        Some(2) => "text".into(),
        Some(n @ 3..=11) => format!("heading{}", n - 2),
        Some(12) => "bullet".into(),
        Some(13) => "ordered".into(),
        Some(14) => "code".into(),
        Some(15) => "quote".into(),
        Some(17) => "todo".into(),
        _ => {
            *partial = true;
            return Ok(String::new());
        }
    };
    if !children(v)?.is_empty() {
        *partial = true;
    }
    let mut value = String::new();
    if let Some(elements) = v[&field]["elements"].as_array() {
        for e in elements {
            if let Some(run) = e.get("text_run") {
                value.push_str(&text(&run["content"])?);
            } else {
                *partial = true;
            }
        }
    } else {
        *partial = true;
    }
    Ok(value)
}
fn expand(table: &Value, index: &mut Index, reader: &Reader, out: &mut Rows) -> Result<(), String> {
    let key = id(&table["block_id"])?;
    let body = &table["table"];
    let prop = &body["property"];
    let rows = dimension(&prop["row_size"])?;
    let cols = dimension(&prop["column_size"])?;
    let ids = body["cells"].as_array().ok_or("missing Docs table cells")?;
    if rows.checked_mul(cols) != Some(ids.len())
        || (!table["children"].is_null() && children(table)? != ids)
    {
        return Err("Docs table shape mismatch".into());
    }
    let merges = match &prop["merge_info"] {
        Value::Null => None,
        Value::Array(a) if a.is_empty() => None,
        Value::Array(a) if a.len() == ids.len() => Some(a),
        _ => return Err("Docs merge count mismatch".into()),
    };
    for (i, cell) in ids.iter().enumerate() {
        let cid = id(cell)?;
        let block = take(index, cid, key)?;
        if block["block_type"] != 32 {
            return Err("expected Docs table cell".into());
        }
        let refs = children(&block)?;
        let mut lines = Vec::new();
        let mut partial = false;
        for child in refs {
            let v = take(index, id(child)?, cid)?;
            if v["block_type"] == 32 {
                return Err("nested Docs cell reference".into());
            }
            lines.push(paragraph(&v, &mut partial)?);
        }
        let merge = if let Some(a) = merges {
            let m = &a[i];
            if !m.is_object()
                || ["row_span", "col_span"]
                    .iter()
                    .any(|k| m.get(*k).is_some_and(|n| n.as_u64().is_none()))
            {
                return Err("invalid Docs merge metadata".into());
            }
            Some(m.to_string())
        } else {
            None
        };
        out.push(vec![
            Some(reader.plan.id.clone()),
            Some(reader.rev.to_string()),
            Some(key.into()),
            Some((i / cols + 1).to_string()),
            Some((i % cols + 1).to_string()),
            Some(cid.into()),
            Some(lines.join("\n")),
            Some(partial.to_string()),
            merge,
            Some(Value::Array(refs.to_vec()).to_string()),
        ]);
    }
    Ok(())
}
pub(super) fn collect(reader: &mut Reader) -> Result<Rows, String> {
    let mut tables = Vec::new();
    let mut index = Index::new();
    let mut bytes = 0;
    let mut cell_count = 0;
    loop {
        let page = reader.next_rows()?;
        if page.is_empty() {
            break;
        }
        for row in page {
            // Reuse the validated block ID/type without decoding every block again.
            let [_, _, _, Some(key), _, Some(kind), _, Some(raw)]: [Option<String>; 8] =
                row.try_into().map_err(|_| "invalid Docs block row")?
            else {
                return Err("missing Docs block fields".into());
            };
            bytes += raw.len();
            if bytes > MAX_BYTES {
                return Err("Docs cells exceed 32 MiB block snapshot".into());
            }
            if kind == "31" {
                tables.push(raw);
            } else {
                if kind == "32" {
                    cell_count += 1;
                }
                index.insert(key, raw);
            }
        }
    }
    let mut out = vec![];
    for raw in tables {
        let v: Value = serde_json::from_str(&raw).map_err(|_| "invalid Docs table JSON")?;
        expand(&v, &mut index, reader, &mut out)?;
    }
    if cell_count != out.len() {
        return Err("unreferenced Docs cell".into());
    }
    Ok(out)
}
