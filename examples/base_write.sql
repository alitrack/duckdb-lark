-- Branch build loaded. Host sets FEISHU_BASE_WRITE_URL, FEISHU_BASE_WRITE_TABLE,
-- FEISHU_BASE_WRITE_MODE=create and a fresh FEISHU_BASE_BATCH_ID (lowercase UUIDv4).
-- Persist the UUID with the input before running. Use a dedicated empty test table.
-- targets.xlsx has text id and numeric target columns. Base has code and amount.
LOAD excel;
CREATE TEMP TABLE incoming AS
SELECT id, target::DECIMAL(12,2) AS amount
FROM read_xlsx('targets.xlsx', header=true, all_varchar=true);
SET VARIABLE batch_payload = (
  SELECT CASE WHEN count(*) BETWEEN 1 AND 100 AND count(DISTINCT id)=count(*)
    AND count(amount)=count(*) AND min(length(trim(id)))>0
    THEN to_json(list({fields: {code: id, amount: amount}} ORDER BY id))::VARCHAR
    ELSE error('Check row count, duplicate IDs and missing values') END FROM incoming
);
CALL create_feishu_base_records(getenv('FEISHU_BASE_WRITE_URL'),
  getenv('FEISHU_BASE_WRITE_TABLE'), getvariable('batch_payload'), getenv('FEISHU_BASE_BATCH_ID'));

-- Separate session for updates. Set mode to update and use a new UUID for new data.
-- CALL update_feishu_base_records(getenv('FEISHU_BASE_WRITE_URL'),
--   getenv('FEISHU_BASE_WRITE_TABLE'), '[{"record_id":"recA","fields":{"amount":88}}]',
--   getenv('FEISHU_BASE_BATCH_ID'));
