-- DuckDB CLI. Set FEISHU_SHEET_URL and FEISHU_SHEET_RANGE in the trusted host.
-- Source header: 编号, 实销. Local workbook headers: id, target. Keep IDs as text.
-- Load lark from its absolute path before running this script.
LOAD excel;
LOAD rusty_sheet;
LOAD sheetreader;
CREATE TEMP TABLE sales_snapshot AS
SELECT 编号 AS id, 实销::DECIMAL(18,2) AS amount
FROM read_feishu_sheet_auto(getenv('FEISHU_SHEET_URL'), getenv('FEISHU_SHEET_RANGE'));

-- Read the same shared-string workbook three ways to compare interoperability.
-- In a normal report, keep only the reader you need.
CREATE TEMP TABLE comparison AS
WITH targets AS (
    SELECT 'excel' AS reader, id, target FROM read_xlsx('targets.xlsx', header=true)
    UNION ALL SELECT 'rusty_sheet', id, target FROM read_sheet('targets.xlsx')
    UNION ALL SELECT 'sheetreader', id, target FROM sheetreader('targets.xlsx')
)
SELECT reader, id, amount, target::DECIMAL(18,2) AS goal,
       amount - target::DECIMAL(18,2) AS delta
FROM sales_snapshot JOIN targets USING (id);
COPY (FROM comparison ORDER BY reader, id) TO 'comparison.xlsx' (FORMAT xlsx, HEADER true);
