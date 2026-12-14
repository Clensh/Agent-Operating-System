//! Bounded history and input evidence. Archived output is never part of a list.
use super::{Job, Store, Task};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row};
pub(super) const SUMMARY: &str = "id, project, task, state, created, started, ended,
    (SELECT expected FROM job_inputs WHERE job_id = jobs.id),
    (SELECT verified FROM job_inputs WHERE job_id = jobs.id), elapsed_ms";

pub(super) fn read(row: &Row) -> rusqlite::Result<Job> {
    let kind: String = row.get(2)?;
    Ok(Job {
        id: row.get(0)?,
        project: row.get(1)?,
        task: serde_json::from_value(kind.into()).unwrap_or(Task::Unsupported),
        state: row.get(3)?,
        created: row.get(4)?,
        started: row.get(5)?,
        ended: row.get(6)?,
        expected_sha256: row.get(7)?,
        verified_sha256: row.get(8)?,
        elapsed_ms: row.get(9)?,
        pipeline: None,
        usage: None,
        output: row.get(10)?,
    })
}

pub(super) fn lookup(conn: &Connection, id: &str) -> Result<Option<Job>> {
    Ok(conn
        .query_row(
            &format!("SELECT {SUMMARY}, output FROM jobs WHERE id=?"),
            [id],
            read,
        )
        .optional()?)
}

impl Store {
    pub fn recent(&self) -> Result<Vec<Job>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SUMMARY}, NULL FROM jobs ORDER BY (ended IS NULL) DESC, rowid DESC LIMIT 40"
        ))?;
        Ok(stmt.query_map([], read)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn project_jobs(&self, project: &str) -> Result<Vec<Job>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {SUMMARY}, NULL FROM jobs WHERE project=? ORDER BY (ended IS NULL) DESC, rowid DESC LIMIT 40"
        ))?;
        Ok(stmt
            .query_map([project], read)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get(&self, id: &str) -> Result<Option<Job>> {
        let mut job = lookup(&self.conn, id)?;
        if let Some(row) = &mut job
            && row.task == Task::Ci
            && row.output.is_some()
        {
            // A read-only client can open a queue from before the usage column.
            let query = if self.conn.column_exists(None, "job_steps", "usage")? {
                "SELECT steps,usage FROM job_steps WHERE job_id=?"
            } else {
                "SELECT steps,NULL FROM job_steps WHERE job_id=?"
            };
            if let Some((steps, usage)) = self
                .conn
                .query_row(query, [id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .optional()?
            {
                row.pipeline = serde_json::from_str(&steps).ok();
                row.usage = usage.and_then(|s| serde_json::from_str(&s).ok());
            }
        }
        Ok(job)
    }

    pub(super) fn latest_tests(&self, project: &str) -> Result<Vec<Job>> {
        let mut jobs = Vec::new();
        // One indexed seek per supported test runner. Even a long series of
        // map jobs must not hide an older verification of this checkout.
        let tx = self.conn.unchecked_transaction()?;
        let mut stmt = tx.prepare(&format!(
            "SELECT {}, NULL FROM jobs
            WHERE project=? AND task=? ORDER BY rowid DESC LIMIT 1",
            SUMMARY
        ))?;
        for name in super::CHECKS
            .iter()
            .map(|c| c.name)
            .chain([Task::Ci.name()])
        {
            if let Some(job) = stmt.query_map((project, name), read)?.next() {
                jobs.push(job?);
            }
        }
        Ok(jobs)
    }
}
