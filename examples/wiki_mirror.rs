// Compile with rustc --edition=2021 examples/wiki_mirror.rs -o build/wiki_mirror
// Run from the repository root, with one trusted writer per dedicated database.
use std::{
    env,
    path::Path,
    process::{Command, ExitCode},
    time::Duration,
};

const INVENTORY: &str = r#"
BEGIN;
CREATE TABLE IF NOT EXISTS wiki_source(singleton BOOLEAN PRIMARY KEY CHECK(singleton), source_id VARCHAR NOT NULL, batch UUID NOT NULL);
SET VARIABLE src=sha256(to_json([getenv('WIKI_SITE'),getenv('WIKI_SPACE'),getenv('WIKI_PROFILE')])::VARCHAR);
SELECT error('source mismatch') FROM wiki_source WHERE source_id<>getvariable('src');
INSERT OR REPLACE INTO wiki_source VALUES(true,getvariable('src'),uuid());
CREATE OR REPLACE TABLE wiki_inventory AS
SELECT * FROM SITE_wiki_tree(getenv('WIKI_SPACE'),64,10000);
CREATE TABLE IF NOT EXISTS wiki_cache(document_id VARCHAR PRIMARY KEY,revision_id UBIGINT NOT NULL,title VARCHAR NOT NULL,content VARCHAR NOT NULL);
CREATE OR REPLACE TABLE wiki_jobs AS
SELECT DISTINCT obj_token AS document_id,'pending' AS status,NULL::VARCHAR AS reason FROM wiki_inventory WHERE obj_type='docx';
CREATE OR REPLACE VIEW wiki_mirror_current AS
SELECT c.* FROM wiki_cache c JOIN wiki_jobs j USING(document_id) WHERE j.status IN ('updated','unchanged');
COMMIT;
SELECT batch,document_id FROM wiki_source CROSS JOIN wiki_jobs ORDER BY document_id;
"#;
const CHECK: &str = r#"
BEGIN;
SET VARIABLE doc=getenv('WIKI_TARGET');
SELECT error('stale job') WHERE NOT EXISTS (
 SELECT 1 FROM wiki_source CROSS JOIN wiki_jobs WHERE batch=getenv('WIKI_BATCH')::UUID
 AND document_id=getvariable('doc') AND status='pending');
"#;
const FETCH: &str = r#"
SET VARIABLE link='https://HOST/docx/'||getvariable('doc');
CREATE TEMP TABLE before_read AS SELECT document_id,revision_id::UBIGINT AS rev,title
FROM SITE_doc_info(getvariable('link'));
SELECT error('revision regression') FROM before_read JOIN wiki_cache USING(document_id) WHERE rev<revision_id;
SET VARIABLE changed=NOT EXISTS (SELECT 1 FROM before_read JOIN wiki_cache USING(document_id) WHERE rev=revision_id);
-- Choose between fixed SQL strings. Neither titles nor content enter SQL text.
SET VARIABLE body_sql=IF(getvariable('changed'),
 'SELECT content FROM read_SITE_doc(getvariable(''link''))',
 'SELECT NULL::VARCHAR AS content');
CREATE TEMP TABLE body AS FROM query(getvariable('body_sql'));
SET VARIABLE verify_sql=IF(getvariable('changed'),
 'SELECT revision_id::UBIGINT AS rev FROM SITE_doc_info(getvariable(''link''))',
 'SELECT rev FROM before_read');
CREATE TEMP TABLE after_read AS FROM query(getvariable('verify_sql'));
SELECT error('revision changed') WHERE (SELECT count(*) FROM before_read JOIN after_read USING(rev) CROSS JOIN body)<>1;
INSERT OR REPLACE INTO wiki_cache SELECT document_id,rev,title,content FROM before_read CROSS JOIN body WHERE getvariable('changed');
UPDATE wiki_cache SET title=before_read.title FROM before_read WHERE wiki_cache.document_id=before_read.document_id AND NOT getvariable('changed') AND wiki_cache.title<>before_read.title;
UPDATE wiki_jobs SET status=IF(getvariable('changed'),'updated','unchanged') WHERE document_id=getvariable('doc');
COMMIT;
"#;
const FAIL: &str =
    "UPDATE wiki_jobs SET status='failed',reason=getenv('WIKI_REASON') WHERE document_id=getvariable('doc'); COMMIT;";

fn cli(db: &Path, sql: &str) -> Command {
    let mut c = Command::new(env::var_os("DUCKDB").unwrap_or_else(|| "duckdb".into()));
    let file = if cfg!(feature = "fixtures") {
        "fixtures"
    } else {
        "release"
    };
    c.arg(db).args([
        "-no-agent",
        "-batch",
        "-bail",
        "-unsigned",
        "-list",
        "-noheader",
        "-init",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
        "-c",
        &format!("LOAD './build/{file}/lark.duckdb_extension'; {sql}"),
    ]);
    c
}
fn run(db: &Path) -> Result<usize, &'static str> {
    let site = env::var("WIKI_SITE").unwrap_or_default();
    let host = match site.as_str() {
        "feishu" => "feishu.cn",
        "lark" => "larksuite.com",
        _ => return Err("invalid WIKI_SITE"),
    };
    if env::var("WIKI_PROFILE")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return Err("set WIKI_PROFILE to a stable non-secret identity label");
    }
    let output = cli(db, &INVENTORY.replace("SITE_", &format!("{site}_")))
        .output()
        .map_err(|_| "cannot start DuckDB")?;
    if !output.status.success() {
        return Err("inventory failed; check source, permissions, database and branch build");
    }
    let jobs = String::from_utf8(output.stdout).map_err(|_| "invalid job list")?;
    let fetch = format!("{CHECK}{FETCH}")
        .replace("HOST", host)
        .replace("SITE", &site);
    let mut failures = 0;
    for line in jobs.lines() {
        let (batch, id) = line.split_once('|').ok_or("invalid job")?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("invalid document id");
        }
        let attempt = |sql: &str, reason: &str| {
            cli(db, sql)
                .env("WIKI_TARGET", id)
                .env("WIKI_REASON", reason)
                .env("WIKI_BATCH", batch)
                .output()
                .map_err(|_| "cannot run DuckDB")
        };
        let result = attempt(&fetch, "")?;
        if !result.status.success() {
            // Persist only an allowlisted category, never CLI output or API text.
            let message = String::from_utf8_lossy(&result.stderr);
            let reason = [
                "revision changed",
                "revision regression",
                "access denied",
                "response too large",
            ]
            .into_iter()
            .find(|x| message.contains(x))
            .unwrap_or("read or storage error");
            if !attempt(&format!("{CHECK}{FAIL}"), reason)?.status.success() {
                return Err("could not checkpoint failed job");
            }
            failures += 1;
        }
        if !cfg!(feature = "fixtures") {
            std::thread::sleep(Duration::from_millis(650));
        }
    }
    Ok(failures)
}
fn main() -> ExitCode {
    let Some(db) = env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        eprintln!("supply an absolute path to a dedicated database");
        return ExitCode::FAILURE;
    };
    match run(&db) {
        Ok(0) => ExitCode::SUCCESS,
        Ok(n) => {
            eprintln!("{n} failed documents; inspect wiki_jobs");
            ExitCode::from(2)
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
