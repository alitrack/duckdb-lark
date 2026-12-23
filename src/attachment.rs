use crate::http::Api;
use quack_rs::{
    connection::{Connection, Registrar},
    error::ExtensionError,
    table::{BindInfo, FfiBindData, FfiInitData, FunctionInfo, InitInfo, TableFunctionBuilder},
    types::TypeId,
};
struct Attachment {
    lark: bool,
    file: String,
    size: i64,
}
macro_rules! bind_attachment {
    ($name:ident,$lark:expr) => {
        quack_rs::table_bind_callback!($name, |info| {
            unsafe {
                let b = BindInfo::new(info);
                let Ok(file) = b.get_parameter_value(0).as_str() else {
                    b.set_error("expected attachment token");
                    return;
                };
                let Some(size) = b.get_parameter_value(1).as_i64() else {
                    b.set_error("expected attachment size");
                    return;
                };
                b.add_result_column("size_bytes", TypeId::BigInt);
                b.add_result_column("content", TypeId::Blob);
                FfiBindData::<Attachment>::set(
                    info,
                    Attachment {
                        lark: $lark,
                        file,
                        size,
                    },
                );
            }
        });
    };
}
bind_attachment!(cn_attachment, false);
bind_attachment!(en_attachment, true);
quack_rs::table_init_callback!(init_attachment, |info| {
    unsafe {
        InitInfo::new(info).set_max_threads(1);
        FfiInitData::<bool>::set(info, false)
    }
});
quack_rs::table_scan_callback!(scan_attachment, |info, output| {
    unsafe {
        let chunk = quack_rs::data_chunk::DataChunk::from_raw(output);
        chunk.set_size(0);
        let (Some(plan), Some(done)) = (
            FfiBindData::<Attachment>::get_from_function(info),
            FfiInitData::<bool>::get_mut(info),
        ) else {
            FunctionInfo::new(info).set_error("missing attachment plan");
            return;
        };
        if std::mem::replace(done, true) {
            return;
        }
        match Api::attachment(plan.lark, &plan.file, plan.size) {
            Ok(bytes) => {
                chunk.writer(0).write_i64(0, plan.size);
                chunk.writer(1).write_blob(0, &bytes);
                chunk.set_size(1)
            }
            Err(e) => FunctionInfo::new(info).set_error(&e),
        }
    }
});
pub(super) unsafe fn register(con: &Connection) -> Result<(), ExtensionError> {
    for (name, binder) in [
        (
            "download_feishu_base_attachment",
            cn_attachment as unsafe extern "C" fn(libduckdb_sys::duckdb_bind_info),
        ),
        ("download_lark_base_attachment", en_attachment),
    ] {
        con.register_table(
            TableFunctionBuilder::new(name)
                .param(TypeId::Varchar)
                .param(TypeId::BigInt)
                .bind(binder)
                .init(init_attachment)
                .scan(scan_attachment),
        )?;
    }
    Ok(())
}
