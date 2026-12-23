-- One publisher-sealed window per run. Use a dedicated persistent database.
-- Load the branch build and run with -bail. See README for the source contract.
BEGIN TRANSACTION;
SET VARIABLE sync_site = CASE getenv('BASE_SYNC_SITE')
    WHEN 'feishu' THEN 'feishu' WHEN 'lark' THEN 'lark' ELSE error('invalid site') END;
SET VARIABLE sync_full = CASE getenv('BASE_SYNC_MODE')
    WHEN 'full' THEN true WHEN 'delta' THEN false ELSE error('invalid mode') END;
SET VARIABLE sync_end = CASE WHEN regexp_full_match(getenv('BASE_SYNC_THROUGH'), '[1-9][0-9]{0,14}')
    THEN getenv('BASE_SYNC_THROUGH')::BIGINT ELSE error('invalid sealed revision') END;
SET VARIABLE sync_source = sha256(to_json([getvariable('sync_site'), getenv('BASE_SYNC_URL'),
                                         getenv('BASE_SYNC_TABLE')])::VARCHAR);
CREATE TABLE IF NOT EXISTS sync_progress (
    singleton BOOLEAN PRIMARY KEY CHECK(singleton), source_id VARCHAR NOT NULL,
    through_revision BIGINT NOT NULL
);
INSERT INTO sync_progress SELECT true, getvariable('sync_source'), 0
WHERE NOT EXISTS (FROM sync_progress);
SET VARIABLE sync_start = (SELECT CASE
    WHEN source_id <> getvariable('sync_source') THEN error('source mismatch')
    WHEN through_revision > getvariable('sync_end') THEN error('checkpoint regression')
    ELSE greatest(1, through_revision) END FROM sync_progress);
CREATE TABLE IF NOT EXISTS sync_records (
    record_id VARCHAR PRIMARY KEY, revision_no BIGINT NOT NULL,
    fields JSON NOT NULL, missing BOOLEAN NOT NULL
);
-- Full reconciliation must not filter out newer rows. Reject an unsealed scan below.
SET VARIABLE sync_body = CASE WHEN getvariable('sync_full') THEN
    to_json({field_names: ['revision_no', 'code', 'amount']})::VARCHAR
ELSE to_json({field_names: ['revision_no', 'code', 'amount'],
    filter: {conjunction: 'and', conditions: [
        {field_name: 'revision_no', operator: 'isGreaterEqual', value: [getvariable('sync_start')::VARCHAR]},
        {field_name: 'revision_no', operator: 'isLessEqual', value: [getvariable('sync_end')::VARCHAR]}
    ]}})::VARCHAR END;
-- Only the validated site literal enters SQL text. Keep host input in arguments.
CREATE TEMP TABLE sync_batch AS
SELECT record_id, CASE WHEN json_type(fields, '$.revision_no') IN ('BIGINT','UBIGINT','DOUBLE')
         AND regexp_full_match(fields->>'revision_no', '[1-9][0-9]{0,14}([.]0+)?')
       THEN (fields->>'revision_no')::BIGINT ELSE error('invalid revision_no') END AS revision_no,
       fields::JSON AS fields
FROM query('FROM search_' || getvariable('sync_site') || '_base(
    getenv(''BASE_SYNC_URL''), getenv(''BASE_SYNC_TABLE''), getvariable(''sync_body''))');
SELECT CASE WHEN count(*) > 0 THEN error('outside window') END
FROM sync_batch WHERE revision_no > getvariable('sync_end')
    OR (NOT getvariable('sync_full') AND revision_no < getvariable('sync_start'));
SELECT CASE WHEN count(*) > 0 THEN error('revision regression') END
FROM sync_batch b JOIN sync_records r USING(record_id) WHERE b.revision_no < r.revision_no;
MERGE INTO sync_records r USING sync_batch b ON r.record_id = b.record_id
WHEN MATCHED THEN UPDATE SET fields = b.fields, revision_no = b.revision_no, missing = false
WHEN NOT MATCHED THEN INSERT VALUES (b.record_id, b.revision_no, b.fields, false)
WHEN NOT MATCHED BY SOURCE AND getvariable('sync_full') THEN UPDATE SET missing = true;
UPDATE sync_progress SET through_revision = getvariable('sync_end');
DROP TABLE sync_batch;
COMMIT;
SELECT through_revision, (SELECT count(*) FROM sync_records WHERE NOT missing) AS visible,
       (SELECT count(*) FROM sync_records WHERE missing) AS missing_candidates FROM sync_progress;
