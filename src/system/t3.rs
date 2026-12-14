//! T3 state is owned by upstream. This adapter reads only a few counts from
//! the pinned projection schema. Unknown layouts always inhibit maintenance.
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{path::Path, time::Duration};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Activity {
    pub threads: i64,
    pub active: i64,
    pub sessions: i64,
}

pub fn activity(home: &Path) -> rusqlite::Result<Activity> {
    let db = Connection::open_with_flags(
        home.join(".t3/userdata/statev2.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    db.execute_batch("PRAGMA query_only=ON;PRAGMA trusted_schema=OFF;")?;
    db.query_row("SELECT
        (SELECT count(*) FROM orchestration_v2_projection_threads WHERE archived_at IS NULL AND deleted_at IS NULL),
        (SELECT count(*) FROM orchestration_v2_projection_runs WHERE completed_at IS NULL),
        (SELECT count(*) FROM projection_thread_sessions WHERE active_turn_id IS NOT NULL)",
        [], |r| Ok(Activity{threads:r.get(0)?,active:r.get(1)?,sessions:r.get(2)?}))
}
