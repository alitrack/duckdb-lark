# DuckDB 飞书与 Lark 扩展

社区版 v0.1.0 支持普通电子表格，默认只读。可在受支持的平台运行 `INSTALL lark FROM community; LOAD lark;`。

**多维表格预览需要编译本分支**。请在新会话中加载本地构建，避免与社区版同时加载。使用 Rust、Make、Python 3（含 venv，供官方构建脚本使用）和 DuckDB CLI。先执行 `git submodule update --init` 和 `make configure`，再运行 `make check e2e` 可编译并离线验收。`build/lark.duckdb_extension` 是本地未签名产物，仅在可信会话用 `duckdb -unsigned` 加载。`build/fixtures/` 专供模拟测试。

标准产物为 `build/release/lark.duckdb_extension`。macOS 加载请用绝对路径。GitHub 上的 Native checks 仅手动触发，覆盖 Linux x64、macOS ARM64 和 Windows x64 的构建配置。

真实验收使用 DuckDB CLI 2.0.1。按下文配置凭据，另设 `FEISHU_SHEET_URL`、`FEISHU_SHEET_RANGE`（如 `tab!A1:B2`），运行 `make live-feishu`。海外站使用 `LARK_` 前缀和 `make live-lark`。只检查能否发现工作表并读取非空行集，不核对单元格内容，隐藏 CLI 输出。

## 多维表格写入预览

仅在可信专用进程内使用。默认禁写。宿主设置 `FEISHU_BASE_WRITE_URL` 指定文档，`FEISHU_BASE_WRITE_TABLE` 指定表 ID，`FEISHU_BASE_WRITE_MODE` 只允许 `create` 或 `update` 中的一种。需文档授权、`base:record:read` 及对应的 `base:record:create` 或 `base:record:update`。国际站使用 `LARK_` 前缀，函数名里的 `feishu` 改为 `lark`。用完撤销配置。电子表格写入开关独立。

单独执行 `CALL create_feishu_base_records(url, table_id, payload, client_token)` 或 `CALL update_feishu_base_records(url, table_id, payload, client_token)`。新增传入 JSON 字符串 `[ {"fields":{"code":"001","amount":80}} ]`，更新时每条还需在 `fields` 同级指定唯一 `record_id`。参见 [Excel 导入和更新示例](examples/base_write.sql)。

每批 1–100 条，输入和编码后请求均不超过 1 MiB。每条 1–512 个不重名字段，支持非空文本、布尔值和普通数字（去掉小数末尾零后最多 15 位）。暂不接受空值、等号开头的公式文本、复杂字段或删除操作。先用小型测试表验证。

为每批生成小写 UUIDv4，和原始数据一起保存。每次扫描最多发送一次写请求，携带该 `client_token`，随后用 `batch_get` 按 ID 核对提交的字段。成功返回核验行数 `verified_records` 和按回执顺序排列的 ID 数组文本 `record_ids`。写入回执顺序变化、服务端转换字段或读权限不足都可能导致写入成功但核验失败。先查目标表，确认需要重试时复用原批次 UUID 和数据。扩展不做本地去重，重复执行及 `EXPLAIN ANALYZE` 可能再次写入，SQL 回滚无法撤销远端修改。

## 服务端筛选与增量同步

`search_feishu_base(url, table_id, options)` 返回 `record_id` 和 `fields` JSON 文本。`search_feishu_base_auto` 先读字段定义，再按指定顺序返回类型化列，首列为 `record_id`。国际站使用 `search_lark_base` 和 `search_lark_base_auto`。需要 `base:record:read`，自动类型另需 `base:field:read`。只有第三个参数会指定远端筛选、选列和排序，外层 SQL 在 DuckDB 执行。

```sql
SELECT record_id, "金额", "编号"
FROM search_feishu_base_auto('https://team.feishu.cn/base/example', 'tblA',
  '{"field_names":["金额","编号"],
    "filter":{"conjunction":"and","conditions":[
      {"field_name":"状态","operator":"is","value":["已付"]}]},
    "sort":[{"field_name":"金额","desc":true}]}')
ORDER BY "金额" DESC;
```

第三个参数是非空 JSON 对象，最大 64 KiB。`field_names` 可选 1–512 个不重名字段，服务端返回额外字段时报错。富文本数组等复杂值仍保留 JSON。`filter` 支持一组 `and` 或 `or`，含 1–50 个条件，比较值用字符串数组，`isEmpty` 和 `isNotEmpty` 可省略值。`sort` 支持 1–10 个不同字段，必须指定布尔值 `desc`。`view_id` 可配合选列，但服务端会在筛选或排序时忽略视图，所以扩展拒绝这样的组合。链接中的查询参数不会限定视图。只读搜索 POST 与 GET 采用相同重试上限，翻页和重试均保留请求体。筛选值可能进入 SQL 历史。

[增量同步示例](examples/base_incremental.sql) 将远端数据按记录 ID 合并到本地表。每个来源单独使用一个持久化数据库，设置 `FEISHU_BASE_URL`、`FEISHU_BASE_TABLE`。源表需要由发布方维护全局递增的正整数数字字段 `revision_no`。同步时重读上次最大版本，避免漏掉同版本记录。迟到的低版本数据和远端硬删除需要另行全表核对。失败时回滚本地事务。

### 中断后恢复本地镜像

[断点同步 SQL](examples/base_checkpoint.sql) 每次处理一个版本区间，使用分支构建和 DuckDB CLI，已在 2.0.1 测试。每个来源和身份使用独立的新文件数据库，单写入进程，保持权限和分页期间的数据稳定。它独立创建 `sync_records` 和 `sync_progress`，不接管旧示例的 `base_mirror`。源表需有 `revision_no`、`code`、`amount`。发布方必须维护全局递增的正整数版本（最多 15 位），每次变更都更新版本，并确认截至指定上限的数据已全部发布。不能用本机时间猜上限。迟到的低版本记录需要全量核对。

设置 `BASE_SYNC_SITE`（`feishu` 或 `lark`）、`BASE_SYNC_URL`（多维表格直链）、`BASE_SYNC_TABLE`（表 ID）、`BASE_SYNC_MODE`（`delta` 或 `full`）和 `BASE_SYNC_THROUGH`（已发布完整的版本上限）。宿主配置认证后，在仓库目录使用可信本地构建执行。

```sh
duckdb -unsigned -bail mirror.duckdb -cmd "LOAD './build/release/lark.duckdb_extension'" < examples/base_checkpoint.sql
```

`delta` 重读两端边界，空区间也推进进度，数据与进度一起提交。失败后用同一上限重跑，从该区间第一页开始。`full` 不加版本过滤，要求上限覆盖所有可见记录。用 `SELECT * FROM sync_records WHERE missing` 查看可能已删除或不再可见的记录。本地保留原数据，记录重现会清除标记。切换站点、URL 或表会被拒绝，来源标识无法识别权限变化。

## 多维表格读取预览

在可信宿主注入具有目标多维表格及相应接口读取权限的 `FEISHU_ACCESS_TOKEN` 或 `LARK_ACCESS_TOKEN`。同一进程的 SQL 用户共享该身份。短期令牌优先且不会自动续期。也可以只配置 `FEISHU_APP_ID` 和 `FEISHU_APP_SECRET`，国际站改用 `LARK_` 前缀。多维表格按查询需要分别申请 `base:table:read`、`base:field:read`、`base:view:read`、`base:record:read`，应用还需目标文档授权。

用 `feishu_base_tables(url)` 查表名和表 ID，`feishu_base_fields(url, table_id)` 查字段，`read_feishu_base(url, table_id)` 读取记录。国际站使用 `lark_base_tables`、`lark_base_fields` 和 `read_lark_base`。只支持 `/base/` 直链。表 ID 由参数指定，链接中的视图筛选和查询参数会被忽略。原始接口的列都是 VARCHAR。记录返回 `record_id` 和 JSON 文本 `fields`，可用 `fields->>'编号'` 提取字符串并[联查电子表格](examples/base.sql)。

用 `feishu_base_views(url, table_id)` 查询视图，`read_feishu_base_view(url, table_id, view_id)` 每页显式传入视图 ID。视图不能代替访问控制。国际站把函数名里的 `feishu` 换成 `lark`。

`read_feishu_base_auto(url, table_id)` 和 `read_feishu_base_view_auto(url, table_id, view_id)` 按字段定义展开。首列是 `record_id`，重名列加后缀。数字转 DOUBLE，复选框转 BOOLEAN，日期、创建时间和修改时间保留 BIGINT 毫秒。其余为 VARCHAR，复杂值保留 JSON 文本，缺失值返回 NULL。未知字段或类型不兼容会报错。精确金额请用原始接口显式转 DECIMAL。

只有 `_auto` 在绑定时读取字段和记录，`DESCRIBE`、`LIMIT 0` 也会请求数据。上限为 512 个字段、含 ID 在内的 100 万个输出单元格、32 MiB 记录字段 JSON 和 ID。跨页编辑可能造成数据不一致。

运行 `make e2e` 后，配置凭据和 `FEISHU_BASE_URL`、`FEISHU_BASE_TABLE`、`FEISHU_BASE_VIEW`，选一个非空小视图，在仓库根目录执行 `build/smoke live-base-feishu` 可只读验证，输出隐藏。国际站用 `LARK_` 和 `live-base-lark`。

每页请求 100 项，每次扫描最多 1000 页，单次响应上限 12 MiB。超限、重复 ID、游标循环或返回的总数不一致会报错。跨页不保证一致快照。两站均以模拟服务验收，尚未实测线上多维表格。

## 电子表格凭据

通过可信宿主的密钥管理工具注入环境变量。海外站把 `FEISHU_` 替换成 `LARK_`。两站都需要接口权限和目标文档授权。

- 已有短期令牌时，设置 `FEISHU_ACCESS_TOKEN`，省略 Bearer 前缀。非空令牌优先，失效时不会自动换用应用身份。
- 自建应用自动续期时，取消上述变量并设置 `FEISHU_APP_ID` 和 `FEISHU_APP_SECRET`。`FEISHU_SHEETS_SCOPE` 默认只申请 `sheets:spreadsheet:readonly`。仅开通读写权限的应用可显式指定 `sheets:spreadsheet`。这会申请权限更大的令牌，仍需显式指定写入目标才能写表。

每站在进程内存中分别缓存电子表格、知识库、新版云文档、素材下载和六种多维表格权限对应的应用凭据与令牌。请求时按有效期的 10% 提前续期，取整秒，最多提前 60 秒。JSON GET 请求遇到 HTTP 401 或接口码 99991663 触发一次重新取令牌和重试，403 直接报错。轮换凭据后重启宿主清空缓存。当前 C API 版本没有注册 `CREATE SECRET` 类型。所有 SQL 共享进程身份，禁止用于不可信或多租户 SQL。链接可能进入 SQL 历史。

```sql
LOAD './build/lark.duckdb_extension';
FROM feishu_sheets('https://team.feishu.cn/sheets/TOKEN');
-- 用实际 sheet_id 替换 tab。此例跳过第一行表头。
CREATE TEMP TABLE targets AS
SELECT A AS store_id, B::DECIMAL(18,2) AS target
FROM read_feishu_sheet('https://team.feishu.cn/sheets/TOKEN','tab!A2:B20');
```

## 表头、类型与 Excel 联查

`read_feishu_sheet_auto` 和 `read_lark_sheet_auto` 都接受表格链接与范围，如 `tab!A1:F20` 或 `@销售明细!A1:F20`。`@` 后按工作表标题精确匹配。选区首行始终作为表头，去除首尾空白，空列名用实际列字母，重名按 ASCII 忽略大小写追加 `_2`、`_3` 等。去空白后超过 1024 字节或含 NUL 的列名会报错。

新接口在绑定阶段读取并保留整块数据，`DESCRIBE` 和 `LIMIT 0` 也会读取。预编译语句需要重新绑定才能保证刷新。非空单元格序列化后的 JSON 总量上限为 32 MiB，实际内存会更高。按整列推断整数、浮点、布尔、严格的 YYYY-MM-DD 日期文本，混合类型或全空列保留文本。文本编号保留前导零，日期序号保持数值。精确金额建议用旧接口再转 DECIMAL。

[Excel 联查示例](examples/excel.sql) 将云端销售表和同一份 `targets.xlsx` 用三种读取器对照，再导出 `comparison.xlsx`。请在空目录准备使用共享字符串的工作簿，并预装 `excel` 及社区扩展 `rusty_sheet`、`sheetreader`。Linux DuckDB 2.0.1 下 `sheetreader` 无法识别 `excel` 导出的内联字符串。生产查询只需选择一种适配文件的读取器。

## 可选单范围写回

**写入会覆盖原数据。** 请在可信专用进程中指定可覆盖的输出区域。宿主设置 `FEISHU_WRITE_URL` 和 `FEISHU_WRITE_RANGE`，分别限定文档 ID 和精确范围，如 `tab!A1:B2`。需要文档编辑权限及可写令牌，应用模式还须显式设置 `FEISHU_SHEETS_SCOPE` 为 `sheets:spreadsheet`。国际站改用 `LARK_` 前缀和 `write_lark_sheet`。用完取消目标配置。共享进程不能隔离不可信 SQL。

单独执行一次 `CALL write_feishu_sheet(url, area, payload)`。参见 [Excel 写回示例](examples/writeback.sql)。第三个参数是按行排列的二维 JSON 字符串，尺寸须完全匹配。支持非空文本与普通十进制数，数字最多 15 位，计入开头的零，去除小数末尾的零。编号请用文本。拒绝空值、布尔、嵌套单元格、含 NUL 或去除前导空白后以 `=` 开头的文本及科学计数法。上限为 5000 行、100 列、每格 50000 字符，输入和请求体各限 1 MiB。不追加、不拆批。

绑定时不写入，每次实际扫描都可能写入，包括 `EXPLAIN ANALYZE` 和重复执行。勿放进视图或联查。DuckDB 事务回滚无法撤销外部写入，也没有并发覆盖保护。PUT 不自动重试。核对回执并按相同版本逐格读回后返回 `updated_cells`、`revision`。超时、格式转换、并发编辑或验证失败时远端可能已经改变，请先核对目标再决定是否重试。避免将敏感值写入 SQL 文本或日志。写入目前仅通过模拟服务验收。

## 传统接口

海外使用 `lark_sheets` 和 `read_lark_sheet`。读取函数加 `_raw` 请求公式并返回单元格 JSON 文本。一般模式返回未格式化值的文本，列名沿用原列字母，类型转换由 SQL 显式完成。每次最多 512 列、100 万格。短行尾部补 NULL，整行缺失、版本变化或范围不符会中止。请先完成临时表再发布报表。飞书短期令牌读取已做真实租户验证，自动续期使用本地回放，海外站待实测。不保证跨请求事务快照。详见 [英文文档](README.md)。

## 按业务主键新增或更新（分支预览）

用 `preview_feishu_base_upsert(url, table_id, key, payload)` 或 `preview_lark_base_upsert` [预览订单变更](examples/base_upsert.sql)。输入沿用新增记录格式，不带记录 ID，每批 1–100 条，输入和每个请求体各限 1 MiB。返回 `create_count`、`update_count`、`skip_count`、`plan_id` 和按输入顺序排列的 JSON `actions`。预览需要字段和记录读取权限，会扫描整张可见表。请使用能看到全表的身份。最多 512 个字段，记录 ID 与字段 JSON 合计最多 32 MiB。两侧主键必须是唯一的非空文本，区分大小写，拒绝首尾空白及富文本主键。仅支持标量文本、数字和复选框。

执行时配置 `FEISHU_BASE_WRITE_URL`、`FEISHU_BASE_WRITE_TABLE`、`FEISHU_BASE_WRITE_MODE=upsert` 和 `FEISHU_BASE_WRITE_KEY`，最后一项填主键列名。国际站换用 `LARK_` 前缀。按需授予更新和新增权限。调用 `upsert_feishu_base_records` 或 `upsert_lark_base_records`，在原四个参数后追加预览 ID 和两个新的、互异的小写 UUIDv4，依次用于新增、更新。执行时重新扫描，核对目标、输入及顺序、操作和匹配记录的 ID 与涉及的字段。预览 ID 不授予权限。只更新变化的非主键列，先更新并读回核验，再新增并读回核验。每组最多一次变更请求，不删除记录。

请确保只有一个写入方。隐藏行、检查后的并发变更都可能造成重复或覆盖。跨请求没有事务保证。失败后先核对目标表，再重新预览，避免盲目重试。

## 展开多维表格复杂字段（分支预览）

`unnest_feishu_base(url, table_id, field_name)` 和 `unnest_lark_base(url, table_id, field_name)` 按字段名精确匹配，一次展开一列，每个元素返回一行。公共列为原记录 `record_id`、从 1 开始的 `item_index` 和元素序列化结果 `item_json`。字段缺失、null 和空数组返回零行。要保留父记录，可按 `record_id` 左连接。多个多值字段建议先分别聚合再关联，避免重复计数。[SQL 示例](examples/base_items.sql)

| 字段类型 | 额外列 |
|---|---|
| 文本（1），字符串或文本片段 | `text`、`segment_type`、`link` |
| 多选（4） | `label` |
| 人员（11） | `user_id`、`name`、`en_name`、`email`、`avatar_url` |
| 超链接（15） | `text`、`link` |
| 附件（17） | `file_token`、`name`、`mime_type`、`size_bytes`、`url`、`tmp_url` |
| 单向和双向关联（18、21） | `linked_record_id` |

`item_index` 和 `size_bytes` 为 BIGINT，其余列为 VARCHAR。`user_id` 取自返回的 `id`。关联支持 ID 数组、含 `record_id` 的对象数组或包含 `link_record_ids` 数组的对象。部分富文本及其他结构可能不兼容，可用原始读取函数获取完整单元格 JSON。人员和附件信息可能敏感，展开函数不访问返回的链接或下载文件。

每次调用在绑定时读取字段定义和全部可见记录，`DESCRIBE` 和 `LIMIT 0` 也会读取，需要字段与记录读取权限。输入 ID 加字段 JSON、展开后的输出值各限 32 MiB，字符串按字节计，其他输出格各计 8 字节。最多输出 100 万格，实际内存占用可能更高。展开函数只读，更新使用下方独立接口。

## 更新多维表格复杂字段（分支预览）

`update_feishu_base_complex_records(url, table_id, payload, client_token)` 和 `update_lark_base_complex_records(...)` 用于更新已有记录的多选（4）、人员（11）、超链接（15）和关联（18/21）字段。[SQL 示例](examples/base_complex_write.sql)

输入为 1–100 条 `{"record_id": "...", "fields": {...}}` 的 JSON 数组，记录 ID 不得重复，每条 1–512 个结构化字段。输入和编码后的请求体各限 1 MiB。值只能是数组或对象；普通标量字段仍使用 `update_*_base_records`。字段名须与表结构匹配。

| 字段类型 | 写入值 |
|---|---|
| 多选（4） | 字符串数组，最多 1000 个不重复选项 |
| 人员（11） | `[{"id": "..."}]`，最多 1000 个不重复 ID（ASCII 字母、数字、下划线或连字符，最多 128 字节） |
| 超链接（15） | `{"text": "...", "link": "..."}`，两项均非空 |
| 关联（18、21） | 记录 ID 数组或 `{"link_record_ids": [...]}`，最多 500 个不重复 ID |

空数组可清空多选、人员和关联字段。扩展先读取字段定义（需要 `base:field:read`），在发送更新前拒绝未知字段、不支持的类型、畸形取值和重复项。多选中不存在的选项名可能在远端自动创建新选项。双向关联还可能更新对方表的反向关联字段。

执行需要 `<SITE>_BASE_WRITE_URL`、`<SITE>_BASE_WRITE_TABLE` 和 `<SITE>_BASE_WRITE_MODE=complex-update`（国际站使用 `LARK_` 前缀）。写入需 `base:record:update`，读回核验需 `base:record:read`。更新使用所给的小写 UUIDv4 客户端令牌至多发送一次，随后的 `batch_get` 不会自动重试。多选、人员和关联按集合核对，超链接逐项核对。暂不支持附件、富文本、删除及与标量字段混写。失败后先检查目标表，不要盲目重放。

人员使用默认的 `open_id`。字段名、选项名各限 1024 字节，整表最多 512 个字段。超链接文本和地址各限 50000 字符，拒绝去除前导空白后以 `=` 开头的值。地址仅接受不含凭据和空白的 HTTP(S) 链接。清空后须明确读回空列表或 null。读回缺列或关联结果标记 `has_more=true` 均报核验失败，此时远端可能已经更新，请先检查目标表。

## 下载单个附件

先[查询附件元数据](examples/base_attachment.sql)，再调用 `download_feishu_base_attachment(file_token, size_bytes)` 或 `download_lark_base_attachment(file_token, size_bytes)`。宿主必须通过 `FEISHU_BASE_ATTACHMENT_TOKEN` 或 `LARK_BASE_ATTACHMENT_TOKEN` 放行一个完全匹配的文件标识，默认关闭。授权范围为整个可信进程内的这一个素材，不检查它属于哪张表。不要向不可信 SQL 开放进程。

[素材接口](https://open.feishu.cn/document/server-docs/docs/drive-v1/media/download)要求有下载权限。托管 OAuth 请求 `docs:document.media:download`，HTTP 401 时只刷新重试一次。标识限 1–128 个 ASCII 字母或数字，须给出准确字节数，允许 0–16 MiB。扫描时只请求固定站点，返回一行 `size_bytes BIGINT` 和 `content BLOB`，内容保存在内存中。重定向、分段响应、带内容编码、缺少 Content-Disposition 或大小不符都会报错。不写磁盘，不上传，不支持高级权限要求的 `extra` 参数。调用方合计请遵守每秒 5 次的服务限制。

## Wiki 知识库发现（开发分支）

[SQL 示例](examples/wiki.sql) 使用 `feishu_wiki_spaces()` 列出可见空间，`feishu_wiki_nodes(space_id, parent_node_token)` 列出一层节点，`resolve_feishu_wiki(url)` 解析链接。国际站对应 `lark_wiki_spaces()`、`lark_wiki_nodes(...)`、`resolve_lark_wiki(url)`。托管 OAuth 请求 `wiki:wiki:readonly`，每站独立缓存。可见范围取决于调用身份和空间权限。

空间 ID 传数字字符串，根目录的父节点传 `''`。解析函数只接受对应站点的 HTTPS `/wiki/<node_token>` 链接，忽略查询参数和片段。所有列均为 VARCHAR，包括 `has_child` 和 `raw_json`。快捷方式通过 `obj_type` 和 `obj_token` 定位底层资源，读取仍需对应的电子表格或多维表格权限。递归遍历见下方目录树函数。暂不支持 `my_library` 别名和知识库写入。

[空间](https://open.feishu.cn/document/server-docs/docs/wiki-v2/space/list)和[节点](https://open.feishu.cn/document/server-docs/docs/wiki-v2/space-node/list)每页请求 50 条，每次扫描最多 1000 页，游标最多 4096 字节，每次响应最多 12 MiB。分页异常或 ID 重复时报错。

## 读取新版云文档（开发分支）

`feishu_doc_info(url)` 返回标题、文档 ID、版本和元数据 JSON，`read_feishu_doc(url)` 返回纯文本，`feishu_doc_blocks(url)` 每行返回一个块。国际站对应 `lark_doc_info`、`read_lark_doc`、`lark_doc_blocks`。接受本站 HTTPS `/docx/` 直链和指向 `docx` 的 `/wiki/` 链接。不支持旧版 `/doc/` 或写入。托管 OAuth 请求 `docx:document:readonly`，知识库链接还需 `wiki:wiki:readonly` 和相应资源的访问权限。

[示例](examples/docs.sql) 提取段落、标题和列表中的普通文字。列类型均为 VARCHAR，按 `block_index::BIGINT` 排序可恢复从 1 开始的接口返回顺序。`parent_id`、`children`（有值时为 JSON 数组）和 `raw_json` 保留结构。块扫描先读取[元数据](https://open.feishu.cn/document/server-docs/docs/docs/docx-v1/document/get)，再按同一版本[分页](https://open.feishu.cn/document/server-docs/docs/docs/docx-v1/document/list)。并发编辑可能导致需要历史版本权限，版本不可读时查询报错。[纯文本](https://open.feishu.cn/document/server-docs/docs/docs/docx-v1/document/raw_content) 独立读取，无法指定版本。每页 100 块，每次扫描最多 1000 页，游标最多 4096 字节，单次响应最多 12 MiB。

### 文档内嵌表格

`feishu_doc_cells(url)` 和 `lark_doc_cells(url)` 沿用块读取函数的链接与权限。原生表格（块类型 31）每个物理单元格返回一行，包括空单元格，所有列为 VARCHAR。内嵌电子表格（类型 30）需单独读取。[SQL 示例](examples/doc_cells.sql) 用 PIVOT 还原宽表，保留前导零，不自动推断表头。

按 `document_id`、`revision_id`、`table_id` 区分表格。`row_no` 和 `column_no` 从 1 开始，按[先行后列](https://open.feishu.cn/document/ukTMukTMukTM/uUDN04SN0QjL1QDN/document-docx/docx-v1/faq)排列，排序时转整数。`cell_id` 和 `child_ids` 标识单元格及直接子块。`cell_text` 按子块顺序拼接普通文字，块之间插入换行。非文本元素、不支持的块和嵌套内容会标记 `text_partial`，富文本请查原始块。`merge_json` 保留接口按位置返回的合并信息，不展开或填充合并区域。

扫描先缓存同一版本的所有块。序列化后的块 JSON 合计超过 32 MiB、行列数与格子数不符、单元格引用缺失或重复、父节点不符、非空合并数组长度不符均报错。

### 递归列出知识库目录

`feishu_wiki_tree(space_id, max_depth, max_nodes)` 和 `lark_wiki_tree(...)` 从一个空间的根目录逐层读取可见节点，沿用单层读取的 Wiki 权限。空间 ID 传数字字符串，深度上限为 1–64（第一级为 1），节点上限为 1–10000，快捷方式也计入。[示例](examples/wiki_tree.sql) 一次读取后复用结果，每份新版文档只选一个入口。

在原有九列后增加 `depth`、`title_path`、`token_path`、`resource_count`，所有列均为 VARCHAR。两条路径都是包含当前节点的 JSON 数组，缺失标题保留为 null。`resource_count` 统计本次扫描中相同 `(obj_type, obj_token)` 的出现次数。仅按 `has_child` 和节点自身标识展开，不跨空间追踪快捷方式目标。

完整收集后才返回数据。节点标识重复（含循环）、缺少 `has_child`、达到深度上限仍有子节点、节点超限、全树超过 1000 页或输出预算超过 32 MiB（各字段 UTF-8 字节数加每行预留 5 字节计数）均报错。正数 LIMIT 不减少遍历请求。正式构建每次翻页或更换父节点前等待 610 毫秒，参考[飞书频率限制](https://open.feishu.cn/document/server-docs/docs/wiki-v2/space-node/list)，并发调用方需协调总配额。结果受权限和遍历期间目录变更影响。

### 知识库正文增量镜像

在可信仓库根目录使用本地 Release 构建及 DuckDB CLI 2.0.1 运行 [Rust 示例](examples/wiki_mirror.rs)。程序加载分支的未签名扩展。宿主提供 Wiki 与 Docs 读取凭据。`WIKI_SITE` 可选 `feishu` 或 `lark`，替换数字空间 ID 和非敏感身份标签。每个站点、空间、身份使用单独的新数据库，传入绝对路径，限制文件访问权限，只运行一个写入进程。身份标签由操作者维护，无法验证实际凭据。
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

每次完整扫描后，在同一事务中替换 `wiki_inventory` 目录和 `wiki_jobs` 任务清单。扫描失败时保留上次结果。按 `docx` 底层对象去重，每篇独立启动 DuckDB CLI 并提交事务。版本相同只查元数据。下载正文前后各读一次元数据，版本不一致或倒退则记为失败。这能发现两次读取之间可见的版本变化，无法保证远端原子快照。中断后重跑会重新遍历目录并复查版本，已保存且版本未变的正文不会重复下载。每篇有进程启动、独立认证和 650 毫秒等待开销。

退出码 0 表示成功，2 表示部分文档失败，1 表示运行错误。`wiki_mirror_current` 只展示最近一次成功提交目录中已采集或确认未变的文档，可能只有部分结果。`wiki_cache` 保留上次成功的纯文本，包括失败、权限变化或已移出目录的文档，需自行管理文件权限和保留期限。失败原因按已知错误分类。全程只读远端。
