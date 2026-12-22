-- Run after loading the branch build. Replace the example URL and table.
-- For Excel, replace the VALUES query with SELECT code, amount FROM read_xlsx(...).
-- Store code as text in the source to keep leading zeros.
SET VARIABLE incoming = (
  SELECT to_json(list(struct_pack(fields := struct_pack(code := code, amount := amount)) ORDER BY code))::VARCHAR
  FROM (VALUES ('001', 10), ('002', 20), ('003', 30)) AS src(code, amount)
);
CREATE OR REPLACE TEMP TABLE proposed AS
SELECT * FROM preview_feishu_base_upsert(
  'https://team.feishu.cn/base/demo', 'tbl', 'code', getvariable('incoming'));
FROM proposed;

-- Inspect the counts and actions first. Run the following separately once approved.
-- SET VARIABLE approved = (SELECT plan_id FROM proposed);
-- CALL upsert_feishu_base_records('https://team.feishu.cn/base/demo', 'tbl', 'code',
--   getvariable('incoming'), getvariable('approved'), uuid()::VARCHAR, uuid()::VARCHAR);
