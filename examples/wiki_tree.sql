-- Use a numeric space ID from feishu_wiki_spaces(). For international Lark
-- use lark_wiki_tree with the same arguments. Materialize once per inventory.
CREATE OR REPLACE TEMP TABLE example_tree AS
SELECT * FROM feishu_wiki_tree('123', 16, 10000);

SELECT depth::INTEGER AS level_no, title_path, token_path, obj_type, node_type
FROM example_tree ORDER BY token_path;

-- Every placement of an object that appears more than once.
SELECT obj_type, obj_token, title_path, resource_count::INTEGER AS placements
FROM example_tree WHERE resource_count::INTEGER > 1 ORDER BY obj_type, obj_token;

-- One placement per modern document, preferring an original when visible.
SELECT node_token, obj_token, title_path FROM example_tree WHERE obj_type = 'docx'
QUALIFY row_number() OVER (PARTITION BY obj_type, obj_token
    ORDER BY CASE WHEN node_type = 'origin' THEN 0 ELSE 1 END, node_token) = 1;
