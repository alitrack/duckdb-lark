# Sheets connector

Default to reads. A standalone write CALL requires a host-approved document and rectangle. Bind validates input, the first scan issues one PUT and verifies its receipt and GET. Remote effects survive rollback. Read retry policy never replays a PUT.

Accept site-specific HTTPS spreadsheet links and an explicit bounded sheet ID plus A1 rectangle. Keep the two site credentials separate. No URL forwarding, SQL tokens, fallback across sites or implicit URL scans. Read only in trusted sessions. Bind stable spreadsheet column letters, leaving headers as data. Provide worksheet discovery, text and raw JSON reads, and explicit DuckDB casts for typed analysis. Validate chunk coordinates and revisions. Never treat a failed page as empty. Local replay is a separate compile-time test feature with no production endpoint override.

Local release criteria include offline unit tests, real DuckDB SQL against deterministic fixtures, invalid input and failed second chunk, a POS reconciliation, release build, lint and two independent reviews. Live site smoke tests and community distribution are separate milestones.
