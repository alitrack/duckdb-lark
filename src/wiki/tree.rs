//! Breadth-first traversal. Reuse one authenticated reader and one page budget.
use super::{Reader, Rows};
use std::collections::{HashMap, VecDeque};
#[derive(Default)]
struct Branch {
    tokens: Vec<String>,
    titles: Vec<Option<String>>,
}
const MAX_BYTES: usize = 32 * 1024 * 1024;
fn resource(row: &[Option<String>]) -> Result<(&str, &str), String> {
    Ok((
        row[4].as_deref().ok_or("missing Wiki object type")?,
        row[5].as_deref().ok_or("missing Wiki object token")?,
    ))
}
pub(super) fn walk(
    reader: &mut Reader,
    max_depth: usize,
    max_nodes: usize,
) -> Result<Rows, String> {
    let mut queue = VecDeque::from([Branch::default()]);
    let mut rows = Rows::new();
    let mut bytes = 0;
    while let Some(parent) = queue.pop_front() {
        reader.plan.parent = parent.tokens.last().cloned().unwrap_or_default();
        // Cursors belong to one sibling list. Node IDs stay global for cycle detection.
        reader.seen.clear();
        let mut first = true;
        loop {
            let page = reader.list_page(first)?;
            first = false;
            if page.is_empty() {
                break;
            }
            for mut row in page {
                if rows.len() >= max_nodes {
                    return Err("Wiki tree max_nodes exceeded".into());
                }
                let mut branch = Branch {
                    tokens: parent.tokens.clone(),
                    titles: parent.titles.clone(),
                };
                branch
                    .tokens
                    .push(row[1].clone().ok_or("missing Wiki node token")?);
                branch.titles.push(row[3].clone());
                let depth = branch.tokens.len();
                let descend = match row[7].as_deref() {
                    Some("true") => true,
                    Some("false") => false,
                    _ => return Err("missing Wiki has_child".into()),
                };
                if descend && depth >= max_depth {
                    return Err("Wiki tree max_depth exceeded".into());
                }
                row.push(Some(depth.to_string()));
                row.push(Some(
                    serde_json::to_string(&branch.titles).map_err(|_| "invalid Wiki titles")?,
                ));
                row.push(Some(
                    serde_json::to_string(&branch.tokens).map_err(|_| "invalid Wiki tokens")?,
                ));
                // Reserve five bytes for the occurrence count (at most 10000).
                bytes += 5 + row.iter().flatten().map(String::len).sum::<usize>();
                if bytes > MAX_BYTES {
                    return Err("Wiki tree exceeds 32 MiB output budget".into());
                }
                if descend {
                    queue.push_back(branch);
                }
                rows.push(row);
            }
            if reader.cursor.is_none() {
                break;
            }
        }
    }
    // Retain every placement, including shortcuts, regardless of discovery order.
    let mut counts = HashMap::new();
    for row in &rows {
        *counts.entry(resource(row)?).or_insert(0usize) += 1;
    }
    let totals = rows
        .iter()
        .map(|row| Ok(counts[&resource(row)?]))
        .collect::<Result<Vec<_>, String>>()?;
    for (row, n) in rows.iter_mut().zip(totals) {
        row.push(Some(n.to_string()));
    }
    Ok(rows)
}
