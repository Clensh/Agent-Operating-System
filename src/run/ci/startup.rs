//! A queue decision and the first execution sample can see different
//! headroom. Retry only before the first launch, never after a test starts.
use super::{Budget, Paths, Request, Scheduler, files, manifest, matches, prepare};
use crate::run::Pool;
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    time::{Duration, Instant},
};

impl Request {
    pub(super) fn recheck(
        &self,
        root: &Path,
        builds: Option<&prepare::Builds>,
        expected: Option<&str>,
    ) -> Result<()> {
        ensure!(
            manifest::read(root).is_ok_and(|s| files::digest(&s) == self.pipeline.hash),
            "CI manifest changed during execution"
        );
        ensure!(
            builds.is_none_or(|b| b.unchanged(root)),
            "Prepared inputs or the compiler changed during execution"
        );
        ensure!(
            expected.is_none_or(|hash| matches(root, hash)),
            "Git inputs changed during execution"
        );
        Ok(())
    }

    pub(super) async fn admit(
        &self,
        root: &Path,
        paths: &Paths,
        builds: Option<&prepare::Builds>,
        expected: Option<&str>,
    ) -> Result<(Scheduler<'_>, Option<Instant>)> {
        let wait = self.pipeline.capacity_wait_ms;
        let mut failure = match self.scheduler(Budget::ci) {
            Ok(ready) => return Ok((ready, None)),
            Err(e) if wait == 0 => return Err(e),
            Err(e) => e,
        };
        let started = Instant::now();
        let plan = &self.pipeline.plan;
        let ms = wait.min(plan.timeout_ms.unwrap_or(super::DEFAULT_TEST_MS));
        let end = started + Duration::from_millis(ms);
        // Never launch with this theoretical budget. It only rules out
        // requests which cannot fit even without competing work.
        if Pool::new(plan, Budget::ci_ceiling(false)).is_err() {
            return Err(failure).context("CI request exceeds the host or service limit");
        }
        let mut delay = Duration::from_millis(20.min(ms.div_ceil(2)));
        loop {
            let time_left = end.saturating_duration_since(Instant::now());
            tokio::time::sleep(delay.min(time_left)).await;
            if Instant::now() >= end {
                return Err(failure)
                    .with_context(|| format!("CI capacity wait expired after {ms} ms"));
            }
            ensure!(paths.mode().ci, "CI is disabled on this host");
            ensure!(!paths.draining(), "maintenance pending");
            match Pool::new(plan, Budget::ci()) {
                Ok(_) => {
                    self.recheck(root, builds, expected)
                        .context("rechecking inputs after capacity wait")?;
                    ensure!(
                        !paths.draining() && paths.mode().ci,
                        "CI is no longer available"
                    );
                    // Reading Git and compiler state can itself take time.
                    // Make the launch decision on a fresh sample.
                    match self.scheduler(Budget::ci) {
                        Ok(ready) if Instant::now() < end => return Ok((ready, Some(started))),
                        Ok(_) => anyhow::bail!("CI capacity wait expired after {ms} ms"),
                        Err(e) => failure = e,
                    }
                }
                Err(e) => failure = e,
            }
            delay = (delay * 2).min(Duration::from_millis(200));
        }
    }
}
