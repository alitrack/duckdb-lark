use crate::{
    http::{Api, Failure},
    range::{col, Rect},
};
use serde_json::Value;
pub type Rows = Vec<Vec<Option<String>>>;
#[derive(Clone)]
pub struct Plan {
    pub lark: bool,
    pub token: String,
    pub rect: Option<Rect>,
    pub raw: bool,
}
pub struct Reader {
    plan: Plan,
    api: Api,
    next: usize,
    revision: Option<u64>,
}
impl Reader {
    pub fn new(plan: Plan) -> Result<Self, String> {
        let api = Api::new(plan.lark)?;
        let next = plan.rect.as_ref().map_or(1, |r| r.top);
        Ok(Self {
            plan,
            api,
            next,
            revision: None,
        })
    }
    pub fn page(&mut self) -> Result<Rows, String> {
        self.fetch(false)
    }
    // Preserve JSON scalar types without requesting raw formulas.
    pub fn fetch(&mut self, json_cells: bool) -> Result<Rows, String> {
        let token = &self.plan.token;
        if self.next == 0 {
            return Ok(vec![]);
        }
        let Some(r) = &self.plan.rect else {
            self.next = 0;
            let data = self
                .api
                .get(&format!(
                    "/open-apis/sheets/v3/spreadsheets/{token}/sheets/query"
                ))
                .map_err(|e| match e {
                    Failure::Large => "worksheet list too large".into(),
                    Failure::Other(s) => s,
                })?;
            if data["has_more"] == true {
                return Err("incomplete worksheet list".into());
            }
            return data["sheets"]
                .as_array()
                .ok_or("missing worksheets")?
                .iter()
                .map(|sheet| {
                    let id = sheet["sheet_id"].as_str().ok_or("missing sheet id")?;
                    let title = sheet["title"].as_str().ok_or("missing sheet title")?;
                    Ok(vec![
                        Some(id.into()),
                        Some(title.into()),
                        sheet["hidden"].as_bool().map(|v| v.to_string()),
                        sheet["index"].as_i64().map(|v| v.to_string()),
                    ])
                })
                .collect();
        };
        let mut n = (r.bottom - self.next + 1).min(500).min(20000 / r.width());
        loop {
            let area = format!(
                "{}!{}{}:{}{}",
                r.sheet,
                col(r.left),
                self.next,
                col(r.right),
                self.next + n - 1
            );
            let render = if self.plan.raw {
                "Formula"
            } else {
                "UnformattedValue"
            };
            let path=format!("/open-apis/sheets/v2/spreadsheets/{token}/values/{area}?valueRenderOption={render}");
            let data = match self.api.get(&path) {
                Ok(data) => data,
                Err(Failure::Large) if n > 1 => {
                    n /= 2;
                    continue;
                }
                Err(Failure::Large) => return Err(format!("row {} too large", self.next)),
                Err(Failure::Other(s)) => return Err(format!("row {}: {s}", self.next)),
            };
            if data.get("spreadsheetToken").is_some_and(|v| v != token) {
                return Err("unexpected spreadsheet".into());
            }
            let rows = decode(
                &data,
                &area,
                n,
                r.width(),
                self.plan.raw || json_cells,
                &mut self.revision,
            )?;
            self.next += n;
            if self.next > r.bottom {
                self.next = 0
            }
            return Ok(rows);
        }
    }
}
fn decode(
    data: &Value,
    area: &str,
    n: usize,
    width: usize,
    raw: bool,
    revision: &mut Option<u64>,
) -> Result<Rows, String> {
    let vr = &data["valueRange"];
    let rev = data["revision"].as_u64().ok_or("missing revision")?;
    if revision.is_some_and(|v| v != rev)
        || vr.get("revision").is_some_and(|v| v.as_u64() != Some(rev))
    {
        return Err("sheet revision changed during scan".into());
    }
    *revision = Some(rev);
    if vr["majorDimension"] != "ROWS" || vr["range"] != area {
        return Err("unexpected or incomplete response range".into());
    }
    let values = vr["values"].as_array().ok_or("missing rows")?;
    if values.len() != n {
        return Err("incomplete row count".into());
    }
    values
        .iter()
        .map(|row| {
            let cells = row.as_array().ok_or("invalid row")?;
            if cells.len() > width {
                return Err("too many columns".into());
            }
            let mut result: Vec<_> = cells
                .iter()
                .map(|v| match v {
                    Value::Null => None,
                    Value::String(s) if !raw => Some(s.clone()),
                    _ => Some(v.to_string()),
                })
                .collect();
            result.resize(width, None);
            Ok(result)
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows() {
        let d = serde_json::json!({"revision":7,"valueRange":{"range":"abc!A1:D1","majorDimension":"ROWS","values":[["001",null,12]]}});
        let mut rev = None;
        let out = decode(&d, "abc!A1:D1", 1, 4, false, &mut rev).unwrap();
        assert_eq!(
            out[0],
            vec![Some("001".into()), None, Some("12".into()), None]
        );
        assert!(decode(&d, "bad", 1, 4, false, &mut rev).is_err());
        assert!(decode(&d, "abc!A1:D1", 2, 4, false, &mut rev).is_err());
        assert!(decode(&d, "abc!A1:D1", 1, 2, false, &mut rev).is_err());
        assert!(decode(&d, "abc!A1:D1", 1, 4, false, &mut Some(8)).is_err());
    }
}
