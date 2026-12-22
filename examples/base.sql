-- Replace both links, table ID and sheet range. The host token needs read
-- permissions on both documents. The sheet header contains 编号 and 实销.
SELECT b.record_id, s.实销
FROM read_feishu_base('https://team.feishu.cn/base/example', 'tblA') AS b
JOIN read_feishu_sheet_auto('https://team.feishu.cn/sheets/example', 'tab!A1:B3') AS s
  ON (b.fields->>'编号') = s.编号
ORDER BY b.record_id;
