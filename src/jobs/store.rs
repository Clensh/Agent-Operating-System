use super::{
    Job, Report, Submit, Task,
    history::{SUMMARY, lookup, read},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{path::Path, sync::LazyLock, time::Duration};

// The durable worker may claim only the exact CI request it inspected.
// Direct, synchronous claim callers already decide whether builds can run.
enum Pipelines<'a> {
    AsBuilds,
    Checked(Option<&'a str>),
}

pub struct Store {
    pub(super) conn: Connection,
    pub(super) cancellations: tokio::sync::Notify,
    pub(super) has_usage: bool,
}

const CAPACITY: i64 = 32;
const WRITE_SETTINGS: &str = "PRAGMA trusted_schema = OFF; PRAGMA synchronous = FULL;";
const READ_SETTINGS: &str = "PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.execute_batch(WRITE_SETTINGS)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA journal_size_limit = 1048576;
             PRAGMA wal_autocheckpoint = 128;",
        )?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("schema.sql"))?;
        // Old jobs have second-resolution wall times only. Preserve them as-is.
        if !tx.column_exists(None, "jobs", "elapsed_ms")? {
            tx.execute_batch("ALTER TABLE jobs ADD COLUMN elapsed_ms INTEGER;")?;
        }
        if !tx.column_exists(None, "job_steps", "usage")? {
            tx.execute_batch("ALTER TABLE job_steps ADD COLUMN usage TEXT;")?;
        }
        tx.commit()?;
        Ok(Self {
            conn,
            cancellations: tokio::sync::Notify::new(),
            has_usage: true,
        })
    }

    pub(crate) fn open_readonly(path: &Path) -> Result<Self> {
        Self::attach(path, false)
    }

    /// A client must never silently create an unserviced queue.
    pub(super) fn attach(path: &Path, write: bool) -> Result<Self> {
        let flags = if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.execute_batch(if write { WRITE_SETTINGS } else { READ_SETTINGS })?;
        let has_usage = conn.column_exists(None, "job_steps", "usage")?;
        Ok(Self {
            conn,
            cancellations: tokio::sync::Notify::new(),
            has_usage,
        })
    }

    /// External worker writes bump data_version. The connection's own
    /// submissions and cancels are covered by total_changes.
    pub fn revision(&self) -> Result<u64> {
        let other: u32 = self
            .conn
            .prepare_cached("PRAGMA data_version")?
            .query_row([], |row| row.get(0))?;
        Ok(self.conn.total_changes().wrapping_add(other as u64))
    }

    pub(crate) fn consume_grant(&mut self, digest: [u8; 32], expires: u64) -> Result<bool> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.prepare_cached("DELETE FROM consumed_grants WHERE expires <= unixepoch()")?
            .execute([])?;
        let inserted = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO consumed_grants(digest, expires)
             SELECT ?, ?2 WHERE ?2 > unixepoch() AND (SELECT count(*) FROM consumed_grants) < 512",
            )?
            .execute(params![digest, i64::try_from(expires)?])?;
        tx.commit()?;
        Ok(inserted == 1)
    }

    /// The request ID and its immutable intent are checked under the same write
    /// lock as admission. Losing an HTTP response cannot double-submit a test.
    pub fn submit(&mut self, req: &Submit) -> Result<Job> {
        req.validate()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(job) = lookup(&tx, &req.id)? {
            ensure!(
                job.task == req.task
                    && job.project == req.project
                    && job.expected_sha256 == req.expected_sha256,
                "request id conflict"
            );
            return Ok(job);
        }
        let count: i64 = tx
            .prepare_cached("SELECT count(*) FROM jobs WHERE ended IS NULL")?
            .query_row([], |r| r.get(0))?;
        ensure!(count < CAPACITY, "queue full");
        let created: i64 = tx
            .prepare_cached(
                "INSERT INTO jobs(id, project, task) VALUES(?, ?, ?) RETURNING created",
            )?
            .query_row(params![req.id, req.project, req.task.name()], |r| r.get(0))?;
        if let Some(hash) = &req.expected_sha256 {
            tx.prepare_cached("INSERT INTO job_inputs(job_id,expected) VALUES(?,?)")?
                .execute(params![req.id, hash])?;
        }
        tx.commit()?;
        Ok(Job {
            id: req.id.clone(),
            project: req.project.clone(),
            task: req.task,
            state: "queued".to_owned(),
            created,
            started: None,
            ended: None,
            elapsed_ms: None,
            pipeline: None,
            usage: None,
            output: None,
            expected_sha256: req.expected_sha256.clone(),
            verified_sha256: None,
        })
    }

    pub(super) fn waiting(&self) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE ended IS NULL AND state='queued')",
        )?;
        Ok(stmt.query_row([], |r| r.get(0))?)
    }

    pub fn claim(&mut self, heavy: bool) -> Result<Option<Job>> {
        self.claim_allowed(heavy, heavy, 1, Pipelines::AsBuilds)
    }

    pub fn claim_eligible(&mut self, metrics: &crate::system::Metrics) -> Result<Option<Job>> {
        self.claim_allowed(
            metrics.restriction().is_none(),
            metrics.script_restriction().is_none(),
            1,
            Pipelines::AsBuilds,
        )
    }

    pub(super) fn queued_pipeline(&self) -> Result<Option<(String, String, i64)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id,project,unixepoch()-created FROM jobs
            WHERE ended IS NULL AND state='queued' AND task='ci' ORDER BY rowid LIMIT 1",
        )?;
        Ok(stmt
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?)
    }

    pub(super) fn claim_for_worker(
        &mut self,
        metrics: &crate::system::Metrics,
        limit: usize,
        pipeline: Option<&str>,
    ) -> Result<Option<Job>> {
        self.claim_allowed(
            metrics.restriction().is_none(),
            metrics.script_restriction().is_none(),
            limit,
            Pipelines::Checked(pipeline.filter(|_| metrics.ci_restriction().is_none())),
        )
    }

    fn claim_allowed(
        &mut self,
        builds: bool,
        scripts: bool,
        limit: usize,
        pipelines: Pipelines<'_>,
    ) -> Result<Option<Job>> {
        let (unfiltered, pipeline) = match pipelines {
            Pipelines::AsBuilds => (true, None),
            Pipelines::Checked(id) => (false, id),
        };
        static CLAIM: LazyLock<String> = LazyLock::new(|| {
            // The placeholders follow the runner catalog so a new script
            // cannot be left out of the low-memory admission path.
            let scripts = (8..8 + Task::SCRIPTS.len())
                .map(|slot| format!("?{slot}"))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "UPDATE jobs SET state='running', started=unixepoch()
            WHERE rowid=(SELECT q.rowid FROM jobs q
              WHERE q.ended IS NULL AND q.state='queued' AND ((?1 AND (q.task<>'ci' OR ?7)) OR q.task IN (?2,?3)
                OR (?4 AND q.task IN ({scripts})) OR (q.task='ci' AND q.id=?6))
                AND NOT EXISTS (SELECT 1 FROM jobs b WHERE b.ended IS NULL AND b.state IN ('running','stopping')
                  AND (q.task='ci' OR b.task='ci' OR b.project=q.project))
                AND ((?1=0 AND ?6 IS NULL) OR NOT EXISTS (SELECT 1 FROM jobs prior WHERE prior.ended IS NULL AND prior.state='queued'
                  AND prior.task='ci' AND prior.rowid < q.rowid))
              ORDER BY q.rowid LIMIT 1)
            AND (SELECT COUNT(*) FROM jobs WHERE ended IS NULL AND state IN ('running','stopping')) < ?5
            RETURNING {SUMMARY}, output"
            )
        });
        // Numbered parameters go first. The script list starts at slot eight.
        let fixed: [&dyn rusqlite::ToSql; 7] = [
            &builds,
            &Task::Map.name(),
            &Task::CheckDiff.name(),
            &scripts,
            &(limit as i64),
            &pipeline,
            &unfiltered,
        ];
        let scripts = Task::SCRIPTS.map(Task::name);
        let bindings = fixed
            .into_iter()
            .chain(scripts.iter().map(|name| name as &dyn rusqlite::ToSql));
        Ok(self
            .conn
            .prepare_cached(&CLAIM)?
            .query_row(rusqlite::params_from_iter(bindings), read)
            .optional()?)
    }

    pub fn cancel(&self, id: &str) -> Result<bool> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE jobs SET
            state=CASE state WHEN 'queued' THEN 'cancelled' ELSE 'stopping' END,
            ended=CASE state WHEN 'queued' THEN unixepoch() END
            WHERE id=? AND ended IS NULL AND state IN ('queued','running')",
        )?;
        let changed = stmt.execute([id])? == 1;
        if changed {
            self.cancellations.notify_waiters();
        }
        Ok(changed)
    }

    pub fn stopping(&self, id: &str) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT state='stopping' FROM jobs WHERE id=?")?;
        Ok(stmt.query_row([id], |r| r.get(0))?)
    }

    pub fn finish(&mut self, id: &str, result: &Report) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx
            .prepare_cached(
                "UPDATE jobs SET ended=unixepoch(), output=?, elapsed_ms=?,
            state=CASE state WHEN 'stopping' THEN 'cancelled' WHEN 'running' THEN ? END
            WHERE id=? AND ended IS NULL AND state IN ('running','stopping')",
            )?
            .execute(params![
                result.output,
                result.elapsed_ms,
                if result.ok { "passed" } else { "failed" },
                id
            ])?;
        ensure!(n == 1, "job no longer running");
        if let Some(steps) = &result.pipeline {
            tx.prepare_cached("INSERT INTO job_steps(job_id,steps,usage) VALUES(?,?,?)")?
                .execute(params![
                    id,
                    steps.to_string(),
                    result.usage.as_ref().map(ToString::to_string)
                ])?;
        }
        if let Some(hash) = &result.verified {
            tx.prepare_cached(
                "INSERT INTO job_inputs(job_id, verified)
                SELECT id, ? FROM jobs WHERE id=? AND state='passed'
                ON CONFLICT(job_id) DO UPDATE SET verified=excluded.verified",
            )?
            .execute(params![hash, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Only call while holding the exclusive worker lease and after systemd
    /// has reaped the previous service cgroup. Never replay a claimed command.
    pub fn recover(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE jobs SET ended=unixepoch(),state='interrupted',
        output='Worker stopped. Check the workspace before retrying.'
        WHERE ended IS NULL AND state IN ('running','stopping')",
            [],
        )?)
    }

    pub fn compact(&self) -> Result<()> {
        // Keep IDs for idempotency. Walk jobs_log backwards in index order
        // (ended DESC, rowid DESC) to prune older logs without a temp B-tree sort.
        self.conn
            .prepare_cached(
                "UPDATE jobs SET output=NULL WHERE rowid IN
          (SELECT rowid FROM jobs INDEXED BY jobs_log WHERE ended IS NOT NULL
          AND output IS NOT NULL ORDER BY ended DESC, rowid DESC LIMIT -1 OFFSET 200)",
            )?
            .execute([])?;
        Ok(())
    }
}
