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
        let mut stmt = self.0.prepare(&format!(
            "SELECT {SUMMARY}, NULL FROM jobs ORDER BY (ended IS NULL) DESC, rowid DESC LIMIT 40"
        ))?;
        Ok(stmt.query_map([], read)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn project_jobs(&self, project: &str) -> Result<Vec<Job>> {
        let mut stmt = self.0.prepare(&format!(
            "SELECT {SUMMARY}, NULL FROM jobs WHERE project=? ORDER BY (ended IS NULL) DESC, rowid DESC LIMIT 40"
        ))?;
        Ok(stmt
            .query_map([project], read)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get(&self, id: &str) -> Result<Option<Job>> {
        let mut job = lookup(&self.0, id)?;
        if let Some(row) = &mut job
            && row.task == Task::Ci
            && row.output.is_some()
        {
            let steps: Option<String> = self
                .0
                .query_row("SELECT steps FROM job_steps WHERE job_id=?", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            row.pipeline = steps.and_then(|s| serde_json::from_str(&s).ok());
        }
        Ok(job)
    }

    pub(super) fn latest_tests(&self, project: &str) -> Result<Vec<Job>> {
        let mut jobs = Vec::new();
        // One indexed seek per supported test runner. Even a long series of
        // map jobs must not hide an older verification of this checkout.
        let tx = self.0.unchecked_transaction()?;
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
