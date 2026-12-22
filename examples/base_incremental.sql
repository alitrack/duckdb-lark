-- Run with the branch extension loaded. Use a dedicated DuckDB database per source.
-- Host settings FEISHU_BASE_URL and FEISHU_BASE_TABLE identify one fixed table.
-- Source contract: revision_no is a positive integer Number field maintained by
-- the publisher. Every change advances the global version. No late lower versions.
-- This example cannot observe hard deletes. Reconcile periodically with a full scan.
BEGIN TRANSACTION;
CREATE TABLE IF NOT EXISTS base_mirror (
    record_id VARCHAR PRIMARY KEY,
    revision_no BIGINT NOT NULL,
    fields JSON NOT NULL
);
-- Include ties at the high-water mark so a repeated batch is safe.
SET VARIABLE base_floor = (SELECT coalesce(max(revision_no), 1) FROM base_mirror);
SET VARIABLE base_query = to_json({
    field_names: ['revision_no', 'code', 'amount'],
    filter: {conjunction: 'and', conditions: [{
        field_name: 'revision_no', operator: 'isGreaterEqual',
        value: [getvariable('base_floor')::VARCHAR]
    }]}
})::VARCHAR;
CREATE TEMP TABLE base_incoming AS
SELECT record_id,
       CASE WHEN json_type(fields, '$.revision_no') IN ('BIGINT','UBIGINT','DOUBLE')
                 AND regexp_full_match(fields->>'revision_no', '[1-9][0-9]{0,14}([.]0+)?')
            THEN (fields->>'revision_no')::BIGINT
            ELSE error('Expected a positive integer revision_no up to 15 digits') END AS revision_no,
       fields::JSON AS fields
FROM search_feishu_base(getenv('FEISHU_BASE_URL'), getenv('FEISHU_BASE_TABLE'),
                        getvariable('base_query'));
MERGE INTO base_mirror AS dst USING base_incoming AS src ON dst.record_id = src.record_id
WHEN MATCHED AND src.revision_no > dst.revision_no THEN
    UPDATE SET fields = src.fields, revision_no = src.revision_no
WHEN NOT MATCHED THEN INSERT (record_id, revision_no, fields)
    VALUES (src.record_id, src.revision_no, src.fields);
DROP TABLE base_incoming;
COMMIT;
SELECT count(*) AS records, max(revision_no) AS latest_version FROM base_mirror;
