//! Shared execution loop for interactive plans and CI. The priority order must
//! remain topological so a blocked branch can finish in one pass.
use super::{
    Budget, Plan, Pool,
    admission::{Allocation, ThreadPlan},
    recovery::Holds,
};
use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{
    future::{Future, poll_fn},
    task::Poll,
    time::{Duration, Instant},
};

mod idle;

#[cfg(test)]
mod tests;

pub(super) enum Samples {
    Read(fn() -> Budget),
    Pools(crate::system::QuietIo),
}

impl Samples {
    fn read(&mut self) -> (Budget, bool) {
        match self {
            Self::Read(read) => (read(), false),
            Self::Pools(io) => Budget::pools(io),
        }
    }
}

pub(super) struct Scheduler<'a> {
    plan: &'a Plan,
    pool: Pool<'a>,
    sample: Samples,
    deps: Vec<Vec<usize>>,
    pub order: Vec<usize>,
    pub threads: ThreadPlan,
}

impl<'a> Scheduler<'a> {
    pub fn new(plan: &'a Plan, deps: Vec<Vec<usize>>, sample: fn() -> Budget) -> Result<Self> {
        Self::with_samples(plan, deps, Samples::Read(sample))
    }

    pub fn with_samples(
        plan: &'a Plan,
        deps: Vec<Vec<usize>>,
        mut sample: Samples,
    ) -> Result<Self> {
        Ok(Self {
            plan,
            pool: Pool::new(plan, sample.read().0)?,
            sample,
            deps,
            order: (0..plan.steps.len()).collect(),
            threads: ThreadPlan::default(),
        })
    }

    pub fn preview(self) -> Result<Value> {
        self.pool
            .ordered_preview(&self.deps, &self.order, &self.threads)
    }

    pub async fn run<F: Future<Output = Result<Value>>>(
        self,
        start: impl Fn(usize, Instant, Allocation) -> F,
    ) -> Result<Value> {
        self.run_observed(None, &Holds::default(), start, |_, _| {}, || None)
            .await
    }

    pub async fn run_observed<F: Future<Output = Result<Value>>>(
        self,
        waiting_since: Option<Instant>,
        holds: &Holds,
        start: impl Fn(usize, Instant, Allocation) -> F,
        mut observe: impl FnMut(&[Value], usize),
        mut released: impl FnMut() -> Option<(usize, usize)>,
    ) -> Result<Value> {
        let Self {
            plan,
            mut pool,
            mut sample,
            deps,
            order,
            threads,
        } = self;
        let mut last_sample = Instant::now();
        let begin = waiting_since.unwrap_or(last_sample);
        let deadline = begin + Duration::from_millis(plan.timeout_ms.unwrap_or(120000));
        let mut out = vec![Value::Null; plan.steps.len()];
        let mut started = vec![false; out.len()];
        let mut running = FuturesUnordered::new();
        let mut peak = 0;
        let mut grant = None;
        let mut evidence = idle::Evidence::default();
        let mut pending = Vec::with_capacity(pool.limit);
        let mut recovery = holds.recovery();
        loop {
            let mut quiet = false;
            if recovery.resample()
                || grant.is_some()
                || (last_sample.elapsed() >= Duration::from_millis(100) && started.contains(&false))
            {
                let (now, cleared) = sample.read();
                pool.refresh(now);
                quiet = cleared;
                last_sample = Instant::now();
            }
            let mut deferred = false;
            let mut remaining = order.as_slice();
            while let Some((&i, rest)) = remaining.split_first() {
                remaining = rest;
                if pool.active.len() >= pool.limit {
                    break;
                }
                pool.before(i, &pending, &threads);
                if started[i] || deps[i].iter().any(|&p| out[p].is_null()) {
                    continue;
                }
                let step = &plan.steps[i];
                let blocked = deps[i].iter().find(|&&p| out[p]["ok"] != true);
                if let Some(&j) = blocked {
                    out[i] = json!({"id":step.id,"ok":false,"skipped":true,"blocked_by":plan.steps[j].id});
                } else if Instant::now() >= deadline {
                    out[i] = json!({"id":step.id,"ok":false,"skipped":true,"reason":"Plan deadline reached"});
                } else if pool.fits(step) {
                    // Keep the remaining short checks together. Serializing
                    // them would undo the benefit of the returned slot.
                    if let Some(checks) = pool.checks_before_build(i, rest, &threads) {
                        remaining = checks;
                        continue;
                    }
                    pool.active.push(i);
                    pending.push(i);
                } else if !pool.active.is_empty() {
                    continue;
                } else if peak > 0 && recovery.available() {
                    // Pool::new already checked that every step fits alone.
                    // Give cheaper independent work a chance before waiting.
                    deferred = true;
                    continue;
                } else {
                    out[i] = json!({
                        "id":step.id,"ok":false,"skipped":true,
                        "reason":format!("Available resources fell below the requested budget ({})",pool.headroom())
                    });
                }
                started[i] = true;
            }
            let recovered = pool.distribute_live(&pending, &threads.targets, quiet);
            let waiting = idle::Waiting {
                evidence,
                targets: &threads.targets,
                order: &order,
                deps: &deps,
                results: &out,
                deadline,
            };
            let overlap = waiting.apply(grant.take(), &mut pool, &mut started, &mut pending);
            for i in pending.drain(..) {
                let mut allocation = pool.allocation(i);
                allocation.overlap_cpu_percent = overlap;
                let ci = !threads.targets.is_empty();
                let limited_by = pool.worker_limit(i, &threads.targets);
                let future = start(i, deadline, allocation);
                running.push(async move {
                    let start = Instant::now();
                    let mut page = match future.await {
                        Ok(data) => data,
                        Err(err) => json!({"ok":false,"reason":format!("{err:#}")}),
                    };
                    if page.get("elapsed_ms").is_none() {
                        page["elapsed_ms"] = json!(start.elapsed().as_millis());
                    }
                    page["id"] = json!(plan.steps[i].id);
                    page["threads"] = json!(allocation.threads);
                    if let Some(percent) = allocation.overlap_cpu_percent {
                        page["overlap_cpu_percent"] = json!(percent);
                    }
                    if recovered == Some(i) && page["worker_pool"].is_object() {
                        page["worker_pool"]["io_recovered"] = json!(true);
                    }
                    if let Some(reason) = limited_by
                        && page["worker_pool"].is_object()
                    {
                        page["worker_pool"]["limited_by"] = json!(reason);
                    }
                    if ci {
                        page["start_offset_us"] = json!(start.duration_since(begin).as_micros());
                        page["reserved_mib"] = json!(allocation.memory_mib);
                    }
                    (i, page)
                });
            }
            peak = peak.max(running.len());
            if running.is_empty() {
                if !deferred {
                    break;
                }
                if !recovery.resample() {
                    observe(&out, 0);
                }
                recovery.pause(deadline).await;
                continue;
            }
            recovery.resumed();
            observe(&out, running.len());
            let watch = waiting.watch(&pool, &started);
            let retry = watch.is_none()
                && Instant::now() < deadline
                && order.iter().any(|&i| {
                    !started[i]
                        && deps[i].iter().all(|&p| out[p]["ok"] == true)
                        && pool.held_by_live_pressure(&plan.steps[i])
                });
            // A suite can report extra slots during a poll without a
            // timer, channel or wakeup. Drain those reports even when
            // another command finishes in the same poll.
            let next = poll_fn(|cx| {
                let next = running.poll_next_unpin(cx);
                let mut changed = false;
                while let Some((i, remaining)) = released() {
                    changed |= pool.release_groups(i, remaining);
                }
                if next.is_pending() && changed && started.contains(&false) {
                    Poll::Ready(None)
                } else {
                    next
                }
            });
            let (finished, measured) = if retry {
                match tokio::time::timeout(Duration::from_millis(125), next).await {
                    Ok(done) => (done, None),
                    Err(_) => (None, None),
                }
            } else {
                idle::wait(next, watch).await
            };
            grant = measured;
            if let Some((index, page)) = finished {
                pool.active.retain(|&i| i != index);
                evidence.finish(&page, pool.active.is_empty());
                out[index] = page;
            }
        }
        ensure!(
            out.iter().all(|v| !v.is_null()),
            "incomplete dependency order"
        );
        let mut page = json!({
            "ok":out.iter().all(|item|item["ok"]==true), "steps":out,
            "parallelism":pool.limit.max(peak),"peak_parallelism":peak,"elapsed_ms":begin.elapsed().as_millis()
        });
        let waited = holds.elapsed();
        if !waited.is_zero() {
            page["recovery_wait_ms"] = json!(waited.as_millis());
        }
        Ok(page)
    }
}
