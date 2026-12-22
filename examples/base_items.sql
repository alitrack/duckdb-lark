-- Load the branch build and substitute the URL, table ID and exact field names.
SET VARIABLE source_url = 'https://team.feishu.cn/base/cn';
SET VARIABLE source_table = 'tblComplex';

-- Each function call scans the visible records. Materialize frequently reused results.
SELECT user_id, count(DISTINCT record_id) AS assignments
FROM unnest_feishu_base(getvariable('source_url'), getvariable('source_table'), '人员')
GROUP BY user_id ORDER BY user_id;

SELECT label, count(DISTINCT record_id) AS records
FROM unnest_feishu_base(getvariable('source_url'), getvariable('source_table'), '标签')
GROUP BY label ORDER BY records DESC, label;

SELECT record_id, sum(size_bytes) AS total_bytes
FROM unnest_feishu_base(getvariable('source_url'), getvariable('source_table'), '附件')
GROUP BY record_id;

SELECT record_id, string_agg(text, '' ORDER BY item_index) AS note
FROM unnest_feishu_base(getvariable('source_url'), getvariable('source_table'), '备注')
GROUP BY record_id ORDER BY record_id;
