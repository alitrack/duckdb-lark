//! Only the opt-in auto readers request a snapshot at bind time.
mod attachment;
mod auth;
mod auto;
mod base;
mod base_write;
mod docs;
mod http;
mod range;
mod sheets;
mod site;
mod wiki;
mod writeback;
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
use sheets::{Plan, Reader, Rows};
enum Source {
    Sheet(Reader),
    Base(base::Reader),
    Wiki(wiki::Reader),
    Docs(docs::Reader),
}
impl Source {
    fn page(&mut self) -> Result<Rows, String> {
        match self {
            Self::Sheet(r) => r.page(),
            Self::Base(r) => r.page(),
            Self::Wiki(r) => r.page(),
            Self::Docs(r) => r.page(),
        }
    }
}
struct State {
    reader: Source,
    rows: Rows,
    offset: usize,
}
unsafe fn plan(info: &BindInfo, lark: bool, raw: bool) -> Result<Plan, String> {
    let param = |i| {
        info.get_parameter_value(i)
            .as_str()
            .map_err(|_| "expected a non-null string")
    };
    let token = site::parse(&param(0)?, lark)?;
    let rect = if info.parameter_count() == 2 {
        let r = range::parse(&param(1)?)?;
        for c in r.left..=r.right {
            info.add_result_column(&range::col(c), TypeId::Varchar);
        }
        info.set_cardinality(r.height() as u64, false);
        Some(r)
    } else {
        for c in ["sheet_id", "title", "hidden", "sheet_index"] {
            info.add_result_column(c, TypeId::Varchar);
        }
        None
    };
    Ok(Plan {
        token,
        lark,
        raw,
        rect,
    })
}
macro_rules! binder {
    ($name:ident,$lark:expr,$raw:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                match plan(&b, $lark, $raw) {
                    Ok(p) => FfiBindData::<Plan>::set(info, p),
                    Err(e) => b.set_error(&e),
                }
            }
        });
    };
}
binder!(bind_lark, true, false);
binder!(bind_feishu, false, false);
binder!(raw_lark, true, true);
binder!(raw_feishu, false, true);
quack_rs::table_init_callback!(init, |info| {
    unsafe {
        let ctx = InitInfo::new(info);
        ctx.set_max_threads(1);
        let Some(p) = FfiBindData::<Plan>::get_from_init(info) else {
            ctx.set_error("missing Sheets plan");
            return;
        };
        match Reader::new(p.clone()) {
            Ok(reader) => FfiInitData::<State>::set(
                info,
                State {
                    reader: Source::Sheet(reader),
                    rows: vec![],
                    offset: 0,
                },
            ),
            Err(e) => ctx.set_error(&e),
        }
    }
});
quack_rs::table_scan_callback!(scan, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let Some(state) = FfiInitData::<State>::get_mut(info) else {
            FunctionInfo::new(info).set_error("missing Sheets state");
            return;
        };
        if state.offset == state.rows.len() {
            state.rows = match state.reader.page() {
                Ok(rows) => rows,
                Err(e) => {
                    FunctionInfo::new(info).set_error(&e);
                    return;
                }
            };
            state.offset = 0;
        }
        let n = (state.rows.len() - state.offset).min(libduckdb_sys::duckdb_vector_size() as usize);
        if n == 0 {
            return;
        }
        let batch = &state.rows[state.offset..state.offset + n];
        for c in 0..batch[0].len() {
            let mut w = chunk.writer(c);
            for (i, row) in batch.iter().enumerate() {
                match &row[c] {
                    Some(s) => w.write_varchar(i, s),
                    None => w.set_null(i),
                }
            }
        }
        state.offset += n;
        chunk.set_size(n);
    }
});
unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, bind, discovery) in [
        (
            "lark_sheets",
            bind_lark as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
            true,
        ),
        ("feishu_sheets", bind_feishu, true),
        ("read_lark_sheet", bind_lark, false),
        ("read_feishu_sheet", bind_feishu, false),
        ("read_lark_sheet_raw", raw_lark, false),
        ("read_feishu_sheet_raw", raw_feishu, false),
    ] {
        let mut f = TableFunctionBuilder::new(name).param(TypeId::Varchar);
        if !discovery {
            f = f.param(TypeId::Varchar)
        }
        con.register_table(f.bind(bind).init(init).scan(scan))?;
    }
    docs::register(con)?;
    wiki::register(con)?;
    attachment::register(con)?;
    base::register(con)?;
    auto::register(con)?;
    base_write::register(con)?;
    writeback::register(con)
}
quack_rs::entry_point_v2!(lark_init_c_api, |con| register(con));
