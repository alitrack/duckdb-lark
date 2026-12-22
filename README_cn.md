# DuckDB 飞书与 Lark 扩展

社区版 v0.1.0 支持普通电子表格，默认只读。可在受支持的平台运行 `INSTALL lark FROM community; LOAD lark;`。

**多维表格预览需要编译本分支**。请在新会话中加载本地构建，避免与社区版同时加载。使用 Rust、Make、Python 3（含 venv，供官方构建脚本使用）和 DuckDB CLI。先执行 `git submodule update --init` 和 `make configure`，再运行 `make check e2e` 可编译并离线验收。`build/lark.duckdb_extension` 是本地未签名产物，仅在可信会话用 `duckdb -unsigned` 加载。`build/fixtures/` 专供模拟测试。

标准产物为 `build/release/lark.duckdb_extension`。macOS 加载请用绝对路径。GitHub 上的 Native checks 仅手动触发，覆盖 Linux x64、macOS ARM64 和 Windows x64 的构建配置。

真实验收使用 DuckDB CLI 2.0.1。按下文配置凭据，另设 `FEISHU_SHEET_URL`、`FEISHU_SHEET_RANGE`（如 `tab!A1:B2`），运行 `make live-feishu`。海外站使用 `LARK_` 前缀和 `make live-lark`。只检查能否发现工作表并读取非空行集，不核对单元格内容，隐藏 CLI 输出。

## 多维表格只读预览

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

每站在进程内存中分别缓存电子表格和四种多维表格权限对应的应用凭据与令牌。请求时按有效期的 10% 提前续期，取整秒，最多提前 60 秒。HTTP 401 或接口码 99991663 触发一次重新取令牌和重试，403 直接报错。轮换凭据后重启宿主清空缓存。当前 C API 版本没有注册 `CREATE SECRET` 类型。所有 SQL 共享进程身份，禁止用于不可信或多租户 SQL。链接可能进入 SQL 历史。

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
