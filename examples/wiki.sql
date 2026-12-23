-- Run discovery first. Replace the tenant, space ID and tokens with your own.
SELECT space_id, name FROM feishu_wiki_spaces();
SELECT title, node_token, has_child FROM feishu_wiki_nodes('123', '');
SELECT title, obj_type, obj_token FROM feishu_wiki_nodes('123', 'Parent1');

-- Wiki shortcut to a spreadsheet. Use the object token, not the node token.
SET VARIABLE wiki_sheet = (SELECT CASE WHEN obj_type = 'sheet'
    THEN 'https://team.feishu.cn/sheets/' || obj_token ELSE error('expected sheet') END
    FROM resolve_feishu_wiki('https://team.feishu.cn/wiki/SheetNode'));
SELECT sheet_id, title FROM feishu_sheets(getvariable('wiki_sheet'));

-- Wiki shortcut to a Base on the international site.
SET VARIABLE wiki_base = (SELECT CASE WHEN obj_type = 'bitable'
    THEN 'https://team.larksuite.com/base/' || obj_token ELSE error('expected bitable') END
    FROM resolve_lark_wiki('https://team.larksuite.com/wiki/BaseNode'));
SELECT table_id, name FROM lark_base_tables(getvariable('wiki_base'));
