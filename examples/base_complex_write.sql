-- Run after loading the branch build. Replace the URL, record ID and field names.
-- Host sets FEISHU_BASE_WRITE_URL, FEISHU_BASE_WRITE_TABLE and
-- FEISHU_BASE_WRITE_MODE=complex-update plus a fresh FEISHU_BASE_BATCH_ID.
-- Use LARK_ variables and update_lark_base_complex_records for larksuite.com.
SET VARIABLE complex_payload = '[{"record_id":"recA","fields":{"标签":["蓝","红"],"负责人":[{"id":"ou_1"}],"官网":{"text":"主页","link":"https://example.org"},"关联":{"link_record_ids":["recB"]}}}]';
CALL update_feishu_base_complex_records(
  getenv('FEISHU_BASE_WRITE_URL'), getenv('FEISHU_BASE_WRITE_TABLE'),
  getvariable('complex_payload'), getenv('FEISHU_BASE_BATCH_ID')
);
