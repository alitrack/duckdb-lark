-- Load the branch build. First inspect metadata in a trusted session.
SELECT record_id, file_token, name, size_bytes, mime_type
FROM unnest_feishu_base('https://team.feishu.cn/base/demo', 'tblDemo', '附件');

-- In a new trusted process allow just the selected file_token via
-- FEISHU_BASE_ATTACHMENT_TOKEN. Replace 123 with its exact size_bytes.
SELECT size_bytes, octet_length(content) AS received_bytes
FROM download_feishu_base_attachment(getenv('FEISHU_BASE_ATTACHMENT_TOKEN'), 123);
-- International site: use unnest_lark_base, download_lark_base_attachment
-- and LARK_BASE_ATTACHMENT_TOKEN with the corresponding Lark URL.
