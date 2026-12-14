use super::{Job, Submit, Task};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use std::{path::Path, time::Duration};

pub struct Store(Connection);

const SUMMARY: &str = "id, project, task, state, created, started, ended";
const CAPACITY: i64 = 32;

fn read(row: &Row) -> rusqlite::Result<Job> {
    let kind: String = row.get(2)?;
    Ok(Job {
        id: row.get(0)?,
        project: row.get(1)?,
        task: kind.parse().map_err(|_| rusqlite::Error::InvalidQuery)?,
        state: row.get(3)?,
        created: row.get(4)?,
        started: row.get(5)?,
        ended: row.get(6)?,
        output: row.get(7)?,
    })
}

fn lookup(conn: &Connection, id: &str) -> Result<Option<Job>> {
    Ok(conn
        .query_row(
            &format!("SELECT {SUMMARY}, output FROM jobs WHERE id=?"),
            [id],
            read,
        )
        .optional()?)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(2))?;
        conn.execute_batch(include_str!("schema.sql"))?;
        Ok(Self(conn))
    }

    /// External worker writes bump data_version. The connection's own
    /// submissions and cancels are covered by total_changes.
    pub fn revision(&self) -> Result<u64> {
        let other: u32 = self
            .0
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(self.0.total_changes().wrapping_add(other as u64))
    }

    pub(crate) fn consume_grant(&mut self, digest: [u8; 32], expires: u64) -> Result<bool> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM consumed_grants WHERE expires <= unixepoch()",
            [],
        )?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO consumed_grants(digest, expires)
             SELECT ?, ?2 WHERE ?2 > unixepoch() AND (SELECT count(*) FROM consumed_grants) < 512",
            params![digest, i64::try_from(expires)?],
        )?;
        tx.commit()?;
        Ok(inserted == 1)
    }

    /// The request ID and its immutable intent are checked under the same write
    /// lock as admission. Losing an HTTP response cannot double-submit a test.
    pub fn submit(&mut self, req: &Submit) -> Result<Job> {
        ensure!(uuid::Uuid::try_parse(&req.id).is_ok(), "invalid request id");
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(job) = lookup(&tx, &req.id)? {
            ensure!(
                job.task == req.task && job.project == req.project,
                "request id conflict"
            );
            return Ok(job);
        }
        let count: i64 =
            tx.query_row("SELECT count(*) FROM jobs WHERE ended IS NULL", [], |r| {
                r.get(0)
            })?;
        ensure!(count < CAPACITY, "queue full");
        tx.execute(
            "INSERT INTO jobs(id, project, task) VALUES(?, ?, ?)",
            params![req.id, req.project, req.task.name()],
        )?;
        let job = lookup(&tx, &req.id)?.expect("just inserted");
        tx.commit()?;
        Ok(job)
    }

    pub fn recent(&self) -> Result<Vec<Job>> {
        let mut stmt = self.0.prepare(&format!(
            "SELECT {SUMMARY}, NULL FROM jobs ORDER BY rowid DESC LIMIT 40"
        ))?;
        Ok(stmt.query_map([], read)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get(&self, id: &str) -> Result<Option<Job>> {
        lookup(&self.0, id)
    }

    pub fn claim(&mut self, heavy: bool) -> Result<Option<Job>> {
        let sql = format!("UPDATE jobs SET state='running', started=unixepoch()
            WHERE rowid=(SELECT rowid FROM jobs WHERE state='queued' AND (? OR task IN (?,?))
            ORDER BY rowid LIMIT 1) AND NOT EXISTS(SELECT 1 FROM jobs WHERE state IN ('running','stopping'))
            RETURNING {SUMMARY}, output");
        Ok(self
            .0
            .query_row(
                &sql,
                params![heavy, Task::Map.name(), Task::CheckDiff.name()],
                read,
            )
            .optional()?)
    }

    pub fn cancel(&self, id: &str) -> Result<bool> {
        Ok(self.0.execute(
            "UPDATE jobs SET
            state=CASE state WHEN 'queued' THEN 'cancelled' ELSE 'stopping' END,
            ended=CASE state WHEN 'queued' THEN unixepoch() END
            WHERE id=? AND state IN ('queued','running')",
            [id],
        )? == 1)
    }

    pub fn stopping(&self, id: &str) -> Result<bool> {
        Ok(self
            .0
            .query_row("SELECT state='stopping' FROM jobs WHERE id=?", [id], |r| {
                r.get(0)
            })?)
    }

    pub fn finish(&self, id: &str, success: bool, output: &str) -> Result<()> {
        let n = self.0.execute(
            "UPDATE jobs SET ended=unixepoch(), output=?,
            state=CASE state WHEN 'stopping' THEN 'cancelled' WHEN 'running' THEN ? END
            WHERE id=? AND state IN ('running','stopping')",
            params![output, if success { "passed" } else { "failed" }, id],
        )?;
        ensure!(n == 1, "job no longer running");
        Ok(())
    }

    /// Only call while holding the exclusive worker lease and after systemd
    /// has reaped the previous service cgroup. Never replay a claimed command.
    pub fn recover(&self) -> Result<usize> {
        Ok(self.0.execute(
            "UPDATE jobs SET ended=unixepoch(),state='interrupted',
        output='Worker stopped. Check the workspace before retrying.'
        WHERE state IN ('running','stopping')",
            [],
        )?)
    }

    pub fn compact(&self) -> Result<()> {
        // Keep IDs for idempotency even after dropping older logs.
        self.0.execute("UPDATE jobs SET output=NULL WHERE rowid IN
          (SELECT rowid FROM jobs WHERE ended IS NOT NULL AND output IS NOT NULL ORDER BY rowid DESC LIMIT -1 OFFSET 200)", [])?;
        Ok(())
    }
}
