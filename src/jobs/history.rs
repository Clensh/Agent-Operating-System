//! Bounded history and input evidence. Archived output is never part of a list.
use super::{Job, Store, Task};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row};
pub(super) const SUMMARY: &str = "id, project, task, state, created, started, ended,
    (SELECT expected FROM job_inputs WHERE job_id = jobs.id),
    (SELECT verified FROM job_inputs WHERE job_id = jobs.id), elapsed_ms";

const LOOKUP_SQL: &str = "SELECT jobs.id, jobs.project, jobs.task, jobs.state, jobs.created,
    jobs.started, jobs.ended, ji.expected, ji.verified, jobs.elapsed_ms, jobs.output
    FROM jobs LEFT JOIN job_inputs ji ON ji.job_id = jobs.id WHERE jobs.id=?";

const RECENT_SQL: &str = "SELECT jobs.id, jobs.project, jobs.task, jobs.state, jobs.created,
    jobs.started, jobs.ended, ji.expected, ji.verified, jobs.elapsed_ms, NULL
    FROM jobs LEFT JOIN job_inputs ji ON ji.job_id = jobs.id
    ORDER BY (jobs.ended IS NULL) DESC, jobs.rowid DESC LIMIT 40";

const PROJECT_JOBS_SQL: &str = "SELECT jobs.id, jobs.project, jobs.task, jobs.state, jobs.created,
    jobs.started, jobs.ended, ji.expected, ji.verified, jobs.elapsed_ms, NULL
    FROM jobs LEFT JOIN job_inputs ji ON ji.job_id = jobs.id
    WHERE jobs.project=? ORDER BY (jobs.ended IS NULL) DESC, jobs.rowid DESC LIMIT 40";

const LATEST_TEST_SQL: &str = "SELECT jobs.id, jobs.project, jobs.task, jobs.state, jobs.created,
    jobs.started, jobs.ended, ji.expected, ji.verified, jobs.elapsed_ms, NULL
    FROM jobs LEFT JOIN job_inputs ji ON ji.job_id = jobs.id
    WHERE jobs.project=? AND jobs.task=? ORDER BY jobs.rowid DESC LIMIT 1";

pub(super) fn read(row: &Row) -> rusqlite::Result<Job> {
    let task = Task::parse(row.get_ref(2)?.as_str()?);
    Ok(Job {
        id: row.get(0)?,
        project: row.get(1)?,
        task,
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
    Ok(conn.query_row(LOOKUP_SQL, [id], read).optional()?)
}

impl Store {
    pub fn recent(&self) -> Result<Vec<Job>> {
        let mut stmt = self.conn.prepare(RECENT_SQL)?;
        Ok(stmt.query_map([], read)?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn project_jobs(&self, project: &str) -> Result<Vec<Job>> {
        let mut stmt = self.conn.prepare(PROJECT_JOBS_SQL)?;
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
            let query = if self.has_usage {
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
        let mut stmt = tx.prepare(LATEST_TEST_SQL)?;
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
