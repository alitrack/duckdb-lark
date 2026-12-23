-- Replace sample links with accessible documents. Each scan is independent.
SELECT document_id, title, revision_id
FROM feishu_doc_info('https://team.feishu.cn/docx/D');

SELECT content FROM read_lark_doc('https://team.larksuite.com/wiki/N');

-- Materialize once to reuse a single document revision.
CREATE OR REPLACE TEMP TABLE example_doc_blocks AS
FROM feishu_doc_blocks('https://team.feishu.cn/docx/D');
SELECT block_index, block_id, parent_id, block_type, children
FROM example_doc_blocks ORDER BY block_index::BIGINT;

-- Plain text runs only. Keep raw_json for mentions, equations and formatting.
WITH mapped AS (
    SELECT block_index::BIGINT AS pos, block_id, block_type::INTEGER AS kind,
           raw_json::JSON AS payload FROM example_doc_blocks
), parts AS (
    SELECT *, CASE WHEN kind = 2 THEN 'text'
                   WHEN kind BETWEEN 3 AND 11 THEN 'heading' || (kind - 2)
                   WHEN kind = 12 THEN 'bullet' WHEN kind = 13 THEN 'ordered' END AS part
    FROM mapped WHERE kind BETWEEN 2 AND 13
)
SELECT pos, block_id, part,
       string_agg(e.value->>'$.text_run.content', '' ORDER BY e.key::INTEGER) AS plain_runs
FROM parts LEFT JOIN LATERAL json_each(payload, '$.' || part || '.elements') e ON true
GROUP BY pos, block_id, part ORDER BY pos;
