//! Run a local release check, or opt in to one site's read-only API.
use std::{
    env,
    process::{Command, ExitCode},
};
fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let mode = args.next();
    let base = mode.as_deref().is_some_and(|m| m.starts_with("live-base-"));
    let site = match mode.as_deref() {
        None => None,
        Some("live-feishu" | "live-base-feishu") => Some("feishu"),
        Some("live-lark" | "live-base-lark") => Some("lark"),
        _ => return ExitCode::FAILURE,
    };
    if args.next().is_some() {
        return ExitCode::FAILURE;
    }
    let path = env::current_dir()
        .unwrap()
        .join("build/release/lark.duckdb_extension");
    let file = path
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace('\'', "''");
    let mut sql = format!("LOAD '{file}'; SELECT IF(count(distinct function_name)=58, 'PASS', error('missing functions')) FROM duckdb_functions() WHERE function_name IN ('lark_sheets','feishu_sheets','read_lark_sheet','read_feishu_sheet','read_lark_sheet_raw','read_feishu_sheet_raw','read_lark_sheet_auto','read_feishu_sheet_auto','write_feishu_sheet','write_lark_sheet','feishu_base_tables','lark_base_tables','feishu_base_fields','lark_base_fields','read_feishu_base','read_lark_base','feishu_base_views','lark_base_views','read_feishu_base_view','read_lark_base_view','read_feishu_base_auto','read_lark_base_auto','read_feishu_base_view_auto','read_lark_base_view_auto','create_feishu_base_records','create_lark_base_records','update_feishu_base_records','update_lark_base_records','search_feishu_base','search_lark_base','search_feishu_base_auto','search_lark_base_auto','preview_feishu_base_upsert','preview_lark_base_upsert','upsert_feishu_base_records','upsert_lark_base_records','unnest_feishu_base','unnest_lark_base','update_feishu_base_complex_records','update_lark_base_complex_records','download_feishu_base_attachment','download_lark_base_attachment','feishu_wiki_spaces','lark_wiki_spaces','feishu_wiki_nodes','lark_wiki_nodes','resolve_feishu_wiki','resolve_lark_wiki','feishu_doc_info','lark_doc_info','read_feishu_doc','read_lark_doc','feishu_doc_blocks','lark_doc_blocks','feishu_doc_cells','lark_doc_cells','feishu_wiki_tree','lark_wiki_tree');");
    if let Some(name) = site {
        let key = name.to_ascii_uppercase();
        let present =
            |suffix: &str| env::var(format!("{key}_{suffix}")).is_ok_and(|v| !v.trim().is_empty());
        if !(present("ACCESS_TOKEN") || present("APP_ID") && present("APP_SECRET")) {
            eprintln!("Missing {key} access token or app credentials");
            return ExitCode::FAILURE;
        }
        let required: &[&str] = if base {
            &["BASE_URL", "BASE_TABLE", "BASE_VIEW"]
        } else {
            &["SHEET_URL", "SHEET_RANGE"]
        };
        for suffix in required {
            let var = format!("{key}_{suffix}");
            if env::var(&var).unwrap_or_default().trim().is_empty() {
                eprintln!("Missing {var}");
                return ExitCode::FAILURE;
            }
        }
        if base {
            let url = format!("getenv('{key}_BASE_URL')");
            let table = format!("getenv('{key}_BASE_TABLE')");
            let view = format!("getenv('{key}_BASE_VIEW')");
            sql.push_str(&format!("SELECT IF(count(*)=1,'PASS',error('table not found')) FROM {name}_base_tables({url}) WHERE table_id={table};
                SELECT IF(count(*)=1,'PASS',error('view not found')) FROM {name}_base_views({url},{table}) WHERE view_id={view};
                SELECT IF(count(*)>0,'PASS',error('empty view')) FROM read_{name}_base_view_auto({url},{table},{view});"));
        } else {
            sql.push_str(&format!("SELECT IF(count(*)>0, 'PASS', error('no sheets')) FROM {name}_sheets(getenv('{key}_SHEET_URL')); SELECT IF(count(*)>0, 'PASS', error('no rows')) FROM read_{name}_sheet(getenv('{key}_SHEET_URL'), getenv('{key}_SHEET_RANGE'));"));
        }
    }
    let output = Command::new(env::var_os("DUCKDB").unwrap_or_else(|| "duckdb".into()))
        .args(["-unsigned", "-batch", "-list", "-noheader", "-c", &sql])
        .output()
        .expect("DuckDB CLI required");
    let expected = if base {
        4
    } else if site.is_some() {
        3
    } else {
        1
    };
    if !output.status.success()
        || !String::from_utf8_lossy(&output.stdout)
            .lines()
            .eq(std::iter::repeat_n("PASS", expected))
    {
        eprintln!("Release check failed. Check the CLI, platform and, for live tests, authorization and range. CLI output withheld.");
        return ExitCode::FAILURE;
    }
    println!("PASS release checks ({expected})");
    ExitCode::SUCCESS
}
