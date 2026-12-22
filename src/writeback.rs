//! Opt-in single-range overwrite. Only the scan callback may issue a PUT.
use crate::{http::Api, range, site};
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use serde_json::{json, Value};
const LIMIT: usize = 1024 * 1024;
struct Write {
    lark: bool,
    token: String,
    area: String,
    rows: usize,
    cols: usize,
    values: Value,
}
// Compare ordinary decimal numbers without converting money to binary floats.
fn decimal(n: &serde_json::Number) -> String {
    let s = n.to_string();
    if s.contains('.') && !s.contains(['e', 'E']) {
        s.trim_end_matches('0').trim_end_matches('.').into()
    } else {
        s
    }
}
pub(crate) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => decimal(x) == decimal(y),
        _ => a == b,
    }
}
pub(crate) fn valid(v: &Value) -> bool {
    match v {
        Value::String(s) => {
            !s.is_empty()
                && !s.contains('\0')
                && !s.trim_start().starts_with('=')
                && s.chars().count() <= 50000
        }
        Value::Number(n) => {
            let s = decimal(n);
            !s.contains(['e', 'E']) && s.bytes().filter(u8::is_ascii_digit).count() <= 15
        }
        _ => false,
    }
}
impl Write {
    fn parse(lark: bool, url: &str, area: String, payload: &str) -> Result<Self, String> {
        let token = site::parse(url, lark)?;
        let rect = range::parse(&area)?;
        let (rows, cols) = (rect.height(), rect.width());
        if rows > 5000 || cols > 100 || payload.len() > LIMIT {
            return Err("write exceeds 5000 rows, 100 columns or 1 MiB".into());
        }
        let values: Value = serde_json::from_str(payload).map_err(|_| "invalid write JSON")?;
        let shape = "write shape must match rectangle";
        let matrix = values.as_array().ok_or(shape)?;
        if matrix.len() != rows {
            return Err(shape.into());
        }
        for row in matrix {
            let row = row.as_array().ok_or(shape)?;
            if row.len() != cols {
                return Err(shape.into());
            }
            if !row.iter().all(valid) {
                return Err(
                    "expected nonempty plain text or decimal numbers up to 15 digits".into(),
                );
            }
        }
        Ok(Self {
            lark,
            token,
            area,
            rows,
            cols,
            values,
        })
    }
    fn execute(&self) -> Result<u64, String> {
        let prefix = if self.lark { "LARK" } else { "FEISHU" };
        let allowed = std::env::var(format!("{prefix}_WRITE_URL"))
            .ok()
            .and_then(|s| site::parse(&s, self.lark).ok());
        if allowed.as_ref() != Some(&self.token)
            || std::env::var(format!("{prefix}_WRITE_RANGE")).as_ref() != Ok(&self.area)
        {
            return Err("write target not enabled by host".into());
        }
        let api = Api::new(self.lark)?;
        let path = format!("/open-apis/sheets/v2/spreadsheets/{}/values", self.token);
        let bytes =
            serde_json::to_vec(&json!({"valueRange":{"range":self.area,"values":self.values}}))
                .map_err(|_| "write encoding failed")?;
        if bytes.len() > LIMIT {
            return Err("write request exceeds 1 MiB".into());
        }
        let ack = api.put_once(&path, bytes)?;
        let unknown = "write unconfirmed: incomplete receipt; inspect destination";
        let revision = ack["revision"].as_u64().ok_or(unknown)?;
        if ack["spreadsheetToken"] != self.token
            || ack["updatedRange"] != self.area
            || ack["updatedRows"] != self.rows
            || ack["updatedColumns"] != self.cols
            || ack["updatedCells"] != self.rows * self.cols
        {
            return Err(unknown.into());
        }
        let failed = "write verification failed; data may already be written, inspect destination";
        let data = api
            .get(&format!(
                "{path}/{}?valueRenderOption=UnformattedValue",
                self.area
            ))
            .map_err(|_| failed)?;
        let vr = &data["valueRange"];
        if data["spreadsheetToken"] != self.token
            || data["revision"] != revision
            || vr.get("revision").is_some_and(|v| v != revision)
            || vr["majorDimension"] != "ROWS"
            || vr["range"] != self.area
        {
            return Err(failed.into());
        }
        let rows = vr["values"].as_array().ok_or(failed)?;
        if rows.len() != self.rows {
            return Err(failed.into());
        }
        for (i, row) in rows.iter().enumerate() {
            let cells = row.as_array().ok_or(failed)?;
            if cells.len() != self.cols
                || !cells
                    .iter()
                    .enumerate()
                    .all(|(j, v)| same(v, &self.values[i][j]))
            {
                return Err(failed.into());
            }
        }
        Ok(revision)
    }
}
macro_rules! bind {
    ($name:ident,$lark:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                let param = |i| {
                    b.get_parameter_value(i)
                        .as_str()
                        .map_err(|_| "expected a non-null string".to_owned())
                };
                match param(0).and_then(|url| Write::parse($lark, &url, param(1)?, &param(2)?)) {
                    Ok(plan) => {
                        b.add_result_column("updated_cells", TypeId::BigInt);
                        b.add_result_column("revision", TypeId::Varchar);
                        FfiBindData::<Write>::set(info, plan)
                    }
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
bind!(feishu, false);
bind!(lark, true);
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
            Ok(rev) => {
                chunk.writer(0).write_i64(0, (plan.rows * plan.cols) as i64);
                chunk.writer(1).write_varchar(0, &rev.to_string());
                chunk.set_size(1)
            }
            Err(e) => FunctionInfo::new(info).set_error(&e),
        }
    }
});
pub unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, binder) in [
        (
            "write_feishu_sheet",
            feishu as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
        ),
        ("write_lark_sheet", lark),
    ] {
        con.register_table(
            TableFunctionBuilder::new(name)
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
    fn parse(area: &str, payload: &str) -> bool {
        Write::parse(
            false,
            "https://team.feishu.cn/sheets/demo",
            area.into(),
            payload,
        )
        .is_ok()
    }
    #[test]
    fn cells() {
        assert!(parse("x!A1:B1", r#"[["中文001",-12.5]]"#));
        for bad in [
            "null",
            "true",
            "{}",
            "[]",
            "1e100",
            "9007199254740993",
            r#"" =A1""#,
            r#""""#,
        ] {
            assert!(!parse("x!A1:A1", &format!("[[{bad}]]")))
        }
        assert!(!valid(&json!("x".repeat(50001))))
    }
    #[test]
    fn limits() {
        assert!(!parse("x!A1:A5001", "[]"));
        assert!(!parse("x!A1:CW1", "[]"));
        assert!(!parse("x!A1:A1", &" ".repeat(LIMIT + 1)));
        assert!(!parse("x!A1:B2", "[[1,2],[3]]"))
    }
    #[test]
    fn numbers() {
        assert!(same(&json!(10), &json!(10.0)));
        assert!(!same(&json!(10), &json!("10")));
        assert!(!same(&json!(10), &json!(10.01)))
    }
}
