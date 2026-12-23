-- Replace the link. A matching /wiki/ link resolving to docx also works.
-- For Lark use lark_doc_cells('https://team.larksuite.com/docx/D').
CREATE OR REPLACE TEMP TABLE example_cells AS
SELECT document_id, revision_id, table_id, row_no::INTEGER AS r, column_no::INTEGER AS c,
       cell_id, cell_text, text_partial::BOOLEAN AS partial_text, merge_json, child_ids
FROM feishu_doc_cells('https://team.feishu.cn/docx/D');

-- Inspect exceptions before using the values for analysis.
SELECT table_id, r, c, cell_text, partial_text, merge_json
FROM example_cells ORDER BY table_id, r, c;

-- One result row per original table row. Keep IDs and leading zeroes.
PIVOT example_cells ON c USING first(cell_text)
GROUP BY document_id, revision_id, table_id, r
ORDER BY table_id, r;
