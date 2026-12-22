-- Run only with a dedicated, disposable two-column destination.
-- The host explicitly allows one URL and one exact rectangle for overwriting.
-- The workbook must have text id and numeric target columns. No header is written.
LOAD excel;
SET VARIABLE export_rows = (
    SELECT to_json(list(json_array(id, target) ORDER BY id))::VARCHAR
    FROM read_xlsx('targets.xlsx', header=true)
);
CALL write_feishu_sheet(getenv('FEISHU_WRITE_URL'), getenv('FEISHU_WRITE_RANGE'),
                        getvariable('export_rows'));
