# DuckDB for Lark and Feishu

[中文](README_cn.md) · Read-only by default · MIT

The community release v0.1.0 supports ordinary spreadsheets. To use Sheets on a supported DuckDB platform, run `INSTALL lark FROM community; LOAD lark;`.

**Base preview** requires a local build of this branch. Start a fresh DuckDB session with `duckdb -unsigned` and load the trusted local binary using `LOAD '/absolute/path/to/build/release/lark.duckdb_extension';`. Do not load both builds in the same session.

## Native builds

Initialize the pinned DuckDB tools with `git submodule update --init`, then run `make configure` before `make check e2e`. Use Python 3 with venv for the upstream build scripts. Reconfigure after switching platforms. The standard output is `build/release/lark.duckdb_extension`. On macOS, use an absolute path in LOAD. The manual Native checks workflow targets Linux x64, Apple Silicon and Windows x64. It does not publish artifacts.

Optional live checks use DuckDB CLI 2.0.1. Choose one credential mode below and set `FEISHU_SHEET_URL` and `FEISHU_SHEET_RANGE` (e.g. `tab!A1:B2`) in a trusted environment and run `make live-feishu`. For `make live-lark` replace the prefix with `LARK_`. These checks require nonempty sheet discovery and a readable range. They suppress CLI output and do not check cell contents.


Use a current stable Rust toolchain, Make and the DuckDB CLI. Run `make check e2e` to lint, run unit tests, build the release library and test a **separate** fixture library against an in-process loopback HTTP server. Fixture builds use synthetic tokens only. `make release` builds the native unsigned file. Only use `duckdb -unsigned` in a trusted local session with artifacts you trust.

## Base record writes (branch preview)

Use a dedicated trusted process. All SQL in that process can act as the host. Writes are disabled unless `FEISHU_BASE_WRITE_URL` identifies the target Base, `FEISHU_BASE_WRITE_TABLE` matches the table ID and `FEISHU_BASE_WRITE_MODE` is exactly `create` or `update`. Grant document access, `base:record:read` and the corresponding `base:record:create` or `base:record:update`. Use `LARK_` and replace `feishu` with `lark` for the international site. Unset write settings after use. Sheets settings do not enable Base writes.

Run a standalone `CALL create_feishu_base_records(url, table_id, payload, client_token)` or `CALL update_feishu_base_records(url, table_id, payload, client_token)`. Pass a JSON string containing 1–100 objects. Create takes `[ {"fields":{"code":"001","amount":80}} ]`. Update requires a distinct `record_id` alongside `fields` in each object. Only supplied fields are checked. See the [Excel import and update example](examples/base_write.sql).

Payload and encoded request are each limited to 1 MiB. Each record accepts 1–512 distinct field names with boolean, nonempty text or plain numeric values (up to 15 digits after removing trailing fractional zeros). Empty values, formula-like text starting with `=`, nested values, nulls and deletion are unsupported. Use text cells for IDs. Test against a small disposable table first.

Persist a fresh lowercase UUIDv4 per logical batch with the exact payload. Each executed scan sends at most one mutation with this `client_token`, then calls `batch_get` to check returned IDs and values. The result is `verified_records` and a JSON string `record_ids` in receipt order. Verification assumes the mutation receipt follows input order. A reordered receipt or a server-side value conversion may fail verification after a successful write. On any uncertain outcome inspect the table before retrying. Preserve the same UUID for the same request. There is no local deduplication or exactly-once guarantee. Re-execution and `EXPLAIN ANALYZE` can write again. SQL rollback cannot undo remote changes.

## Base (Bitable) reading preview

Use a direct `/base/` link and a host-provided `FEISHU_ACCESS_TOKEN` or `LARK_ACCESS_TOKEN` with read access to the Base and the corresponding table, field and record APIs. A fixed token takes precedence and is never refreshed. Alternatively supply `FEISHU_APP_ID` and `FEISHU_APP_SECRET` (or the Lark equivalents). App mode requests `base:table:read`, `base:field:read`, `base:view:read` or `base:record:read` separately on demand. Grant the permissions used by your queries and share the document with the identity. The Sheets scope setting does not affect Base. SQL users share the host identity. Only query trusted documents in trusted sessions.

```sql
SELECT * FROM feishu_base_tables('https://team.feishu.cn/base/example');
SELECT * FROM feishu_base_fields('https://team.feishu.cn/base/example', 'tblA');
SELECT record_id, fields->>'编号' AS sku, fields->>'$.tags[1]' AS tag
FROM read_feishu_base('https://team.feishu.cn/base/example', 'tblA');
```

For Lark, use `lark_base_tables`, `lark_base_fields` and `read_lark_base` with a `larksuite.com` link. Replace the example link and table ID with your own. The explicit table ID selects the table. Link query parameters are ignored. Resolve Wiki links first with the Wiki functions below. Raw outputs are VARCHAR. Tables return `table_id, name, revision`, fields return `field_id, field_name, field_type`, and records return `record_id, fields` with the field map as JSON text. See [the Sheets join](examples/base.sql).

Use `feishu_base_views(url, table_id)` to list `view_id`, `view_name` and `view_type`. Pass a view ID explicitly to `read_feishu_base_view(url, table_id, view_id)` for JSON records. The client sends `view_id` on every page. A view is not an access control boundary. Replace `feishu` with `lark` for the international site.

```sql
SELECT * FROM feishu_base_views('https://team.feishu.cn/base/example', 'tblA');
SELECT * FROM read_feishu_base_auto('https://team.feishu.cn/base/example', 'tblA');
SELECT * FROM read_feishu_base_view_auto('https://team.feishu.cn/base/example', 'tblA', 'vewA');
```

Only `_auto` functions fetch data during binding, even for `DESCRIBE` and `LIMIT 0`. Base auto reads table fields and records, including the record ID as the first column. It maps numbers to DOUBLE, checkboxes to BOOLEAN, dates and creation/modification timestamps to BIGINT milliseconds. Other fields use VARCHAR, with arrays and objects encoded as JSON. Missing values become NULL. Names use the Sheets header rules with `record_id` reserved. Unknown fields and incompatible values fail. Use raw JSON and explicit DECIMAL casts for exact amounts. Limits are 512 fields, one million output cells including IDs and 32 MiB of serialized record fields plus IDs. These are payload limits, not memory guarantees.

After `make e2e`, set the host credentials and `FEISHU_BASE_URL`, `FEISHU_BASE_TABLE`, `FEISHU_BASE_VIEW` for a small nonempty view. Run `build/smoke live-base-feishu` from the repository root to verify discovery and typed reading without printing results. For Lark use `LARK_` and `live-base-lark`.

Scans request 100 items per page, up to 1,000 pages and 12 MiB per response. Missing items, a missing `has_more` flag, a missing required cursor, duplicate IDs, repeated cursors and inconsistent reported totals abort the scan. Materialize before reporting because concurrent edits can still change values across pages. Base coverage uses HTTP fixtures, with live tenants unverified.

### Server-side record search

`search_feishu_base(url, table_id, options)` returns `record_id` and `fields` JSON text. `search_feishu_base_auto` reads field metadata and returns typed columns after `record_id`, in the requested order. Use `search_lark_base` and `search_lark_base_auto` for Lark. Grant `base:record:read` and, for typed searches, `base:field:read`. Only the explicit options are sent to the server. SQL `WHERE`, projections and `ORDER BY` still run in DuckDB.

```sql
SELECT record_id, "金额", "编号"
FROM search_feishu_base_auto('https://team.feishu.cn/base/example', 'tblA',
  '{"field_names":["金额","编号"],
    "filter":{"conjunction":"and","conditions":[
      {"field_name":"状态","operator":"is","value":["已付"]}]},
    "sort":[{"field_name":"金额","desc":true}]}')
ORDER BY "金额" DESC;
```

Pass a nonempty JSON object up to 64 KiB. Supported [Bitable v1 search](https://open.feishu.cn/document/uAjLw4CM/ukTMukTMukTM/reference/bitable-v1/app-table-record/search) options are optional individually.

- `field_names` selects 1–512 unique names. Extra response fields fail the query. With no projection, typed search uses the table schema. Complex values including rich text arrays remain JSON text.
- `filter` accepts one `and` or `or` group of 1–50 conditions. Use `field_name`, `operator` and a nonempty string array `value` for `is`, `isNot`, `contains`, `doesNotContain`, `isGreater`, `isGreaterEqual`, `isLess`, `isLessEqual`, `like` or `in`. Omit values or supply `[]` for `isEmpty` and `isNotEmpty`. Availability depends on field type. Nested groups are unsupported.
- `sort` accepts 1–10 distinct fields with a required boolean `desc`. Use SQL `ORDER BY` for final output order.
- `view_id` can accompany `field_names`. Combining a view with a filter or sort fails because the service would ignore the view. URL query parameters do not scope the search.

Search sends the same read-only POST body on every page and retry. It shares the GET retry limits. Keep sensitive filter values out of SQL history.

[Incremental local mirror](examples/base_incremental.sql) uses a publisher-maintained, globally increasing numeric `revision_no` and a dedicated DuckDB database per source. It re-reads ties and merges by record ID. Late lower revisions and remote deletes require reconciliation. Run in a persistent database with the branch loaded and `FEISHU_BASE_URL` and `FEISHU_BASE_TABLE` set. Roll back the local transaction on failure.

### Resume a local mirror after interruption

[Checkpoint SQL](examples/base_checkpoint.sql) runs one window per invocation with the branch build and DuckDB CLI (tested on 2.0.1). Use a fresh persistent database per source and identity, one writer, fixed permissions and a stable source during pagination. It creates `sync_records` and `sync_progress` independently of the earlier `base_mirror` example. Keep `revision_no`, `code` and `amount` in the source. The publisher must assign positive global integer revisions (up to 15 digits), advance them on every change, and certify a complete upper bound. Never guess this bound from local time. Late lower revisions need a full scan.

Set `BASE_SYNC_SITE` (`feishu` or `lark`), `BASE_SYNC_URL` (direct Base URL), `BASE_SYNC_TABLE` (table ID), `BASE_SYNC_MODE` (`delta` or `full`) and `BASE_SYNC_THROUGH` (sealed revision). With host authentication configured, run from the checkout using a trusted local build.

```sh
duckdb -unsigned -bail mirror.duckdb -cmd "LOAD './build/release/lark.duckdb_extension'" < examples/base_checkpoint.sql
```

`delta` includes both boundaries. The checkpoint advances even for empty windows and commits atomically with the records. Retry the same window after failure, starting from its first page. `full` reads all visible rows without a revision filter. Use a bound covering the entire scan. Inspect `SELECT * FROM sync_records WHERE missing` for possible deletions or visibility changes. No rows are deleted. Reappearing rows clear the flag. Source URL, site or table changes are rejected. The source identifier does not track permission changes.

## Sheets credentials

Inject environment variables through your host secret manager. Replace `FEISHU_` with `LARK_` for Lark. Grant the app or user access to the document as well as Sheets API permissions.

- A nonblank `FEISHU_ACCESS_TOKEN` takes precedence. Supply a short-lived tenant or user token without the Bearer prefix. This mode never renews or falls back to app credentials.
- For a custom app, unset the token and supply `FEISHU_APP_ID` and `FEISHU_APP_SECRET`. `FEISHU_SHEETS_SCOPE` defaults to `sheets:spreadsheet:readonly`. If the app has only the broader Sheets grant, explicitly set `sheets:spreadsheet`. This requests a broader token. Writes still require an explicit target.

The [OAuth client credentials flow](https://open.feishu.cn/document/uAjLw4CM/ukTMukTMukTM/authentication-management/access-token/tenant_access_token) uses fixed accounts hosts. Each site has one Sheets cache slot and six separate Base slots, one media slot, one Wiki slot and one Docs slot. Each populated slot retains app credentials and its token in process memory. Requests renew on demand before expiry (10% margin rounded down, capped at 60 seconds). HTTP 401 or API code 99991663 allows one reissue per JSON GET. HTTP 403 fails immediately. Restart the host to remove cached credentials after rotation. This C API build does not register a DuckDB `CREATE SECRET` type.

 SQL users share that process identity. Never load this build into a multi-user, untrusted SQL or restricted environment. HTTP uses fixed API hosts, no redirects or proxies. Document URLs may be logged in SQL history.

```sql
LOAD './build/lark.duckdb_extension';
FROM lark_sheets('https://team.larksuite.com/sheets/TOKEN');
FROM feishu_sheets('https://team.feishu.cn/sheets/TOKEN');
-- Replace tab with the returned sheet_id. Row 1 is a header here.
CREATE TEMP TABLE targets AS
SELECT A AS store_id, B::DECIMAL(18,2) AS target
FROM read_feishu_sheet('https://team.feishu.cn/sheets/TOKEN', 'tab!A2:B20');
```

Use `read_lark_sheet` for Lark. Both functions return VARCHAR columns named by their actual A1 letters. The first row is data. Use explicit casts for analysis. The `_raw` suffix on either reader requests Formula rendering and returns each non-null cell as JSON text. Regular reads request UnformattedValue. Source precision, formula evaluation and missing trailing cells depend on the API. No guarantee of restoring formatted IDs or cross-sheet formulas.

## Header and type inference

Use `read_feishu_sheet_auto(url, 'tab!A1:F20')` or `read_lark_sheet_auto(url, '@Sales!A1:F20')`. Both accept a sheet ID or an exact title prefixed with `@`. Include a bounded range. The first row always supplies names. Whitespace is trimmed, blanks use column letters, and ASCII case-insensitive collisions get `_2`, `_3`, etc. Headers with NUL or over 1024 trimmed bytes fail.

Auto readers fetch the full rectangle during binding, even for DESCRIBE or LIMIT 0. They retain one snapshot per binding. Rebind prepared queries to see changes. The 32 MiB budget counts serialized non-null cells, not total memory. Use regular readers for streaming or headerless data.

Types are BIGINT, DOUBLE, BOOLEAN, DATE (strict YYYY-MM-DD text) or VARCHAR. Mixed incompatible columns and all-null columns become VARCHAR. Numeric strings retain leading zeros. For exact money use the regular reader and cast to DECIMAL. Dates sent as serial numbers remain numeric.

[Excel comparison](examples/excel.sql) joins a single snapshot to a local workbook with `excel`, `rusty_sheet` and `sheetreader`. Install the last two from community. Run in a fresh directory with a shared-string `targets.xlsx` and no existing `comparison.xlsx`. On Linux DuckDB 2.0.1, `sheetreader` rejected inline strings exported by `excel`. Use explicit reader functions. Keep third-party extensions in trusted environments.

## Opt-in overwrite of a single range

**This replaces existing data.** Use a trusted, dedicated DuckDB process and a disposable output range. Set `FEISHU_WRITE_URL` to an allowed spreadsheet link and `FEISHU_WRITE_RANGE` to the exact sheet ID rectangle, e.g. `tab!A1:B2`. Supply an editable document and an authorized token, or set `FEISHU_SHEETS_SCOPE` to `sheets:spreadsheet` for app mode. Use the `LARK_` equivalents and `write_lark_sheet` for Lark. Unset both destination variables when done. These checks match document ID and exact range and cannot isolate untrusted SQL users.

Use `CALL write_feishu_sheet(url, area, payload)` once as a standalone statement. [Excel example](examples/writeback.sql) builds the third VARCHAR from an ordered query. The outer JSON array contains rows, with exactly one nonempty text or decimal value per cell. No nulls, booleans, nested cells, leading `=` after trimming, NUL, or exponent notation. Numbers allow 15 digits including the leading zero, excluding trailing fractional zeros. Use text for IDs. Maximum 5,000 rows, 100 columns, 50,000 characters per text cell and 1 MiB each for input JSON and encoded request. No append or splitting.

Each executed table scan can write, including `EXPLAIN ANALYZE` or repeated execution. Never embed in joins or views. Plain binding does no I/O. DuckDB rollback cannot undo a remote change. There is no concurrent edit protection or automatic PUT retry. Success returns `updated_cells` and `revision` after receipt validation and an unformatted GET matching revision, coordinates and values. A timeout, conversion, concurrent edit or verification failure may leave the destination changed. Inspect it before any retry. Keep sensitive values out of query text and logs. Write tests use local fixtures only.

[Feishu PUT](https://open.feishu.cn/document/server-docs/docs/sheets-v3/data-operation/write-data-to-a-single-range) · [Lark PUT](https://open.larksuite.com/document/server-docs/docs/sheets-v3/data-operation/write-data-to-a-single-range)

## Sheets limits

Pass an HTTPS `/sheets/` link and `sheetID!A1:B10` with uppercase columns. Limits per scan are 512 columns, one million cells, column XFD and row 10000000. Each request covers at most 500 rows or 20000 cells. HTTP 413 and responses exceeding a 12 MiB local guard trigger row splitting. Other API errors fail explicitly. GET requests retry HTTP 429 at most twice. Short rows are padded with NULL. Missing rows, empty or changed ranges, or changed revisions abort the scan. A stable revision cannot guarantee snapshot isolation. Use a completed temporary table before publishing a report. Feishu reads have been tested with a short-lived token. Automated renewal uses local replay tests. Live Lark validation is pending.

References: [Feishu](https://open.feishu.cn/document/server-docs/docs/sheets-v3/data-operation/reading-a-single-range), [Lark](https://open.larksuite.com/document/server-docs/docs/sheets-v3/data-operation/reading-a-single-range).

## Business-key upsert (branch preview)

[Preview an order batch](examples/base_upsert.sql) with `preview_feishu_base_upsert(url, table_id, key, payload)` or `preview_lark_base_upsert`. Use the create format without record IDs (1–100 rows, 1 MiB input and per request). The result includes `create_count`, `update_count`, `skip_count`, a `plan_id` and JSON `actions` in input order. Preview reads field definitions and all visible records. Use an identity with full table visibility and read permissions for both resources. The scan accepts up to 512 fields and 32 MiB of record IDs and field JSON. Both sides require unique, exact, case-sensitive text keys without surrounding whitespace. Only scalar text, number and checkbox fields are supported. Rich text keys are rejected.

For execution, set `FEISHU_BASE_WRITE_URL`, `FEISHU_BASE_WRITE_TABLE`, `FEISHU_BASE_WRITE_MODE=upsert` and `FEISHU_BASE_WRITE_KEY` to the approved target, mode and key column. Use the `LARK_` prefix for Lark. Allow record update and create as needed. Call `upsert_feishu_base_records` or `upsert_lark_base_records` with the same four arguments followed by the preview ID and two fresh, distinct lowercase UUIDv4 strings (create token, update token). The ID checks the target, ordered input, actions and matched IDs and submitted fields on a fresh scan. It grants no permissions. Only changed non-key fields are patched. Updates are verified before creates, with one request per nonempty group plus readback. No deletes.

Use a single writer. Hidden rows and concurrent changes after checking can cause duplicates or lost updates. The API offers no transaction across these calls. On error inspect the destination and preview again before deciding how to proceed. Never blindly replay a mutation.

## Expand complex Base fields (branch preview)

`unnest_feishu_base(url, table_id, field_name)` and `unnest_lark_base(url, table_id, field_name)` return one row per item in one exact field. Each row has `record_id`, one-based `item_index` and `item_json` (the serialized element). Missing fields, nulls and empty arrays yield zero rows. Use a left join on `record_id` to retain their parents. Aggregate separate expansions before joining to avoid multiplying rows. [SQL examples](examples/base_items.sql)

| Field type | Additional columns |
|---|---|
| Text (1), string or text segments | `text`, `segment_type`, `link` |
| Multi-select (4) | `label` |
| People (11) | `user_id`, `name`, `en_name`, `email`, `avatar_url` |
| URL (15) | `text`, `link` |
| Attachments (17) | `file_token`, `name`, `mime_type`, `size_bytes`, `url`, `tmp_url` |
| Links (18, 21) | `linked_record_id` |

`item_index` and `size_bytes` are BIGINT. Other columns are VARCHAR. User IDs come from the returned `id`. Links accept arrays of IDs or objects with `record_id`, or an object containing a `link_record_ids` array. Unsupported shapes can fail the query. Use the raw reader for complete cell JSON. Treat people and file metadata as sensitive. Expansion does not open URLs or download files.

Each call reads field metadata and all visible records at bind time, including for `DESCRIBE` and `LIMIT 0`. Requires field and record read scopes. Input IDs plus field JSON and expanded values each have a separate 32 MiB limit (strings in bytes, other output cells counted as eight bytes). At most one million output cells. Memory use can be higher. These expansion functions are read-only.

## Update structured Base fields (branch preview)

`update_feishu_base_complex_records(url, table_id, payload, client_token)` and `update_lark_base_complex_records(...)` update existing records with multi-select (4), people (11), URL (15) and link (18/21) values. [SQL example](examples/base_complex_write.sql)

The payload is a JSON array of 1–100 `{"record_id": "...", "fields": {...}}` objects with unique record IDs and 1–512 structured fields per record. Input and encoded request are each limited to 1 MiB. Values must be arrays or objects; scalar fields use `update_*_base_records`. Field names must match the table schema.

| Field type | Value |
|---|---|
| Multi-select (4) | string array, up to 1000 unique option names |
| People (11) | `[{"id": "..."}]`, up to 1000 unique IDs (ASCII letters, digits, `_` or `-`, at most 128 bytes) |
| URL (15) | `{"text": "...", "link": "..."}` with both non-empty |
| Link (18, 21) | record ID array or `{"link_record_ids": [...]}`, up to 500 unique IDs |

An empty array clears multi-select, people and link values. The extension reads field definitions first (`base:field:read`) and rejects unknown fields, unsupported types, malformed values and duplicates before sending the update. Unknown multi-select labels may create new options on the remote table. Duplex links can also change the peer table's backlink field.

Execution requires `<SITE>_BASE_WRITE_URL`, `<SITE>_BASE_WRITE_TABLE` and `<SITE>_BASE_WRITE_MODE=complex-update` (use `LARK_` for Lark). `base:record:update` is needed for the write and `base:record:read` for readback. The update is sent at most once with the supplied lowercase UUIDv4 client token; the following `batch_get` is not retried automatically. Readback compares people, multi-select and links as sets and URL values exactly. Attachments, rich text, deletes and scalar mixing are not included. Never replay after an uncertain failure.

Use the default `open_id` for people. Field and option names are limited to 1024 bytes each and the table to 512 fields. URL text and address each allow up to 50,000 characters and reject a leading `=` after whitespace. Use HTTP(S) addresses without credentials or whitespace. Clearing requires an explicit empty list or null on readback. A missing field or a partial link list marked `has_more` fails verification even if the update succeeded. Inspect the destination before retrying.

## Download one attachment

Use `download_feishu_base_attachment(file_token, size_bytes)` or `download_lark_base_attachment(file_token, size_bytes)` after [inspecting metadata](examples/base_attachment.sql). The host must allow exactly that file token via `FEISHU_BASE_ATTACHMENT_TOKEN` or `LARK_BASE_ATTACHMENT_TOKEN`. Unset by default. This grants access to one media object across the trusted process, without checking table membership. Do not expose the process to untrusted SQL.

The [media API](https://open.feishu.cn/document/server-docs/docs/drive-v1/media/download) needs download permission. Managed OAuth requests `docs:document.media:download` and retries once on HTTP 401. Use an ASCII alphanumeric token (1–128 bytes) and the exact byte count (0–16 MiB). The scan returns one row (`size_bytes BIGINT`, `content BLOB`) in memory. It only uses the fixed site endpoint. Redirects, partial or encoded responses, missing Content-Disposition and size mismatches fail. No disk writes, uploads or advanced-permission `extra` parameters. Respect the service limit of 5 requests per second across callers.

## Wiki discovery (branch build)

[SQL examples](examples/wiki.sql) use `feishu_wiki_spaces()`, `feishu_wiki_nodes(space_id, parent_node_token)` and `resolve_feishu_wiki(url)`. International equivalents are `lark_wiki_spaces()`, `lark_wiki_nodes(...)` and `resolve_lark_wiki(url)`. Managed OAuth requests `wiki:wiki:readonly` in its own cache slot per site. Results depend on the caller’s membership and visibility.

Use a numeric space ID as text and `''` for the root. Each call lists one level. Resolve an HTTPS `/wiki/<node_token>` link on the matching site. Query and fragment are ignored. All columns are VARCHAR, including `has_child` and `raw_json`. For shortcuts, use `obj_type` and `obj_token` to select the underlying resource. Reading it requires separate Sheets or Base access. Use the tree functions below for recursive traversal. The `my_library` alias and Wiki writes are unsupported.

[Spaces](https://open.feishu.cn/document/server-docs/docs/wiki-v2/space/list) and [nodes](https://open.larksuite.com/document/server-docs/docs/wiki-v2/space-node/list) request 50 items per page. Limits are 1,000 pages per scan, 4,096 bytes per cursor and 12 MiB per response. Invalid pagination and duplicate IDs fail the scan.

## Read modern Docs (branch build)

Use `feishu_doc_info(url)` for title, document ID, revision and metadata JSON, `read_feishu_doc(url)` for plain text, and `feishu_doc_blocks(url)` for one row per block. Lark equivalents are `lark_doc_info`, `read_lark_doc` and `lark_doc_blocks`. All accept matching HTTPS `/docx/` links or `/wiki/` links resolving to `docx`. Legacy `/doc/` and writes are unsupported. Managed OAuth requests `docx:document:readonly`, plus `wiki:wiki:readonly` for Wiki links. The caller needs access to both resources.

[Examples](examples/docs.sql) extract text runs from paragraphs, headings and lists. All result columns are VARCHAR. Cast `block_index` to BIGINT for one-based API order. `parent_id`, `children` (JSON array if present) and `raw_json` preserve the structure. Each block scan reads [metadata](https://open.feishu.cn/document/server-docs/docs/docs/docx-v1/document/get) and pins its revision across [pages](https://open.feishu.cn/document/server-docs/docs/docs/docx-v1/document/list). Concurrent edits can require historical access. An unavailable revision fails the scan. [Plain text](https://open.larksuite.com/document/server-docs/docs/docs/docx-v1/document/raw_content) is a separate, unversioned read. Limits per scan are 100 blocks per page, 1,000 pages, 4,096 bytes per cursor and 12 MiB per response.

### Embedded Docs tables

`feishu_doc_cells(url)` and `lark_doc_cells(url)` accept the same links and permissions as the block readers. They return one VARCHAR row per physical cell of native Docs tables (block 31), including empty cells. Embedded Sheets (30) are separate. The [SQL example](examples/doc_cells.sql) pivots cells into columns without guessing headers or converting codes to numbers.

Group by `document_id`, `revision_id` and `table_id`. Cast `row_no` and `column_no` to integers for one-based [row-major order](https://open.feishu.cn/document/ukTMukTMukTM/uUDN04SN0QjL1QDN/document-docx/docx-v1/faq). `cell_id` and `child_ids` identify the cell and its direct blocks. `cell_text` joins ordinary text runs in child order with newlines between blocks. Check `text_partial` for non-text elements, unsupported blocks and nested content. Use the block reader for rich content. `merge_json` preserves the corresponding merge entry when supplied. Spans are not expanded or interpreted.

The scan buffers a single revision before returning rows. Above 32 MiB of serialized block JSON, mismatched dimensions, missing or reused cell references, inconsistent parents or nonempty merge arrays of the wrong length cause errors.

### Recursive Wiki inventory

`feishu_wiki_tree(space_id, max_depth, max_nodes)` and `lark_wiki_tree(...)` list one visible space breadth first using the same Wiki identity as the one-level reader. Pass the numeric space ID as VARCHAR, depth 1–64 (top level is 1) and 1–10,000 nodes including shortcuts. The [example](examples/wiki_tree.sql) materializes once and selects one placement per document.

The nine node columns are followed by `depth`, `title_path`, `token_path` and `resource_count`, all VARCHAR. Both paths are JSON arrays including the node itself. Missing titles remain null. `resource_count` counts all placements with the same `(obj_type, obj_token)` in this scan. Only `has_child` nodes are expanded by their own node token. Shortcut targets are never followed into another space.

The scan gathers all rows before returning data. It fails on repeated node tokens (including cycles), missing `has_child`, a child flag at the depth limit, excess nodes, more than 1,000 listing pages across the tree, or a 32 MiB output budget (UTF-8 field lengths plus five bytes per count). Positive SQL LIMIT does not reduce traversal. Production scans pause 610 ms between listing pages to accommodate the [Feishu quota](https://open.feishu.cn/document/server-docs/docs/wiki-v2/space-node/list). Coordinate quotas across callers. Results reflect visible nodes during traversal. Concurrent edits can change the inventory.

### Incremental Wiki text mirror

[Run the Rust example](examples/wiki_mirror.rs) from this trusted checkout with a local release build and DuckDB CLI 2.0.1. It loads the unsigned branch binary. Supply Wiki and Docs read credentials in the host environment. Set `WIKI_SITE` to `feishu` or `lark`, replace the numeric space ID and choose a stable non-secret identity label. Use an absolute path to a new, private database and a single writer per site, space and identity. The label is operator supplied and cannot verify credentials.
```sh
rustc --edition=2021 examples/wiki_mirror.rs -o build/wiki_mirror
export WIKI_SITE=feishu WIKI_SPACE=123 WIKI_PROFILE=team-reader
build/wiki_mirror "$HOME/team.duckdb"
```

```sql
SELECT document_id, revision_id, title, content FROM wiki_mirror_current;
SELECT document_id, status, reason FROM wiki_jobs WHERE status IN ('failed','pending');
SELECT title_path, document_id FROM wiki_inventory JOIN wiki_mirror_current
  ON obj_token=document_id WHERE obj_type='docx';
```

Each run transactionally replaces `wiki_inventory` and `wiki_jobs` after a complete tree scan. A failed scan leaves the previous run visible. Each distinct `docx` object gets a separate DuckDB CLI process and transaction. A matching revision skips the body. Changed documents use metadata → raw text → metadata. A revision mismatch or regression fails that document. This detects observed changes but cannot guarantee an atomic remote snapshot. Reruns rescan the tree and check revisions again, including completed documents. Allow for process startup, separate authentication and a 650 ms pause per document.

Exit 0 means success, 2 means partial failure, 1 means a run error. `wiki_mirror_current` exposes only successful jobs from the last committed inventory, possibly a partial set. `wiki_cache` retains the last good plain text even after failures, permission changes or removal. Protect the file and manage retention separately. Failure categories are best effort. No remote writes.
