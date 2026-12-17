-- Store::open installs this schema and any additive migrations atomically.
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL,
    task TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued'
        CHECK(state IN ('queued','running','stopping','failed','passed','interrupted','cancelled')),
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    started INTEGER,
    ended INTEGER,
    output TEXT,
    elapsed_ms INTEGER,
    CHECK ((ended IS NULL) = (state IN ('queued', 'running', 'stopping')))
) STRICT;
CREATE INDEX IF NOT EXISTS jobs_waiting ON jobs(state) WHERE ended IS NULL;
CREATE INDEX IF NOT EXISTS jobs_state ON jobs(state);

-- Detailed steps follow the same retention window as the corresponding logs.
CREATE TABLE IF NOT EXISTS job_steps (
    job_id TEXT PRIMARY KEY REFERENCES jobs(id),
    steps TEXT NOT NULL,
    usage TEXT
) STRICT, WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS prune_steps AFTER UPDATE OF output ON jobs
WHEN OLD.output IS NOT NULL AND NEW.output IS NULL AND OLD.task='ci'
BEGIN
    DELETE FROM job_steps WHERE job_id=OLD.id;
END;

-- A consumed grant stays consumed through a restart. No bearer bytes on disk.
CREATE TABLE IF NOT EXISTS consumed_grants (
    digest BLOB PRIMARY KEY CHECK(length(digest) = 32),
    expires INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS consumed_grants_expires ON consumed_grants(expires);

-- Additive, so existing queues need no table copy or rewritten history.
CREATE TABLE IF NOT EXISTS job_inputs (
    job_id TEXT PRIMARY KEY REFERENCES jobs(id),
    expected TEXT,
    verified TEXT
) STRICT, WITHOUT ROWID;
-- Keep blocked work visible after any number of newer light jobs.
CREATE INDEX IF NOT EXISTS jobs_active_first ON jobs((ended IS NULL));
CREATE INDEX IF NOT EXISTS jobs_project ON jobs(project, (ended IS NULL));
CREATE INDEX IF NOT EXISTS jobs_checks ON jobs(project, task);
-- Compaction scans retained logs rather than all historical request IDs.
CREATE INDEX IF NOT EXISTS jobs_log ON jobs(ended)
    WHERE ended IS NOT NULL AND output IS NOT NULL;
