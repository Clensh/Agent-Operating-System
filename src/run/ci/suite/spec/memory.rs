//! Validate all group estimates, including discovered lists, before any
//! fixture or group starts. Only heterogeneous lists need a weighted queue.
use super::{Case, IndexKind, Suite, Target};
use anyhow::{Result, ensure};

pub(in crate::run::ci::suite) struct Reservation {
    pub shared: u64,
    pub group: u64,
    pub index: Option<IndexKind>,
    pub costs: Vec<u64>,
}

impl Reservation {
    pub(super) fn target(&self, max: usize, paid: u64, adaptive: bool) -> Target {
        if self.costs.is_empty() {
            Target::suite(max, paid, self.group, adaptive)
        } else {
            Target::mixed(max, paid, &self.costs, adaptive)
        }
    }
}

impl Suite {
    pub(in crate::run::ci::suite) fn report_memory(
        &self,
        cases: &[Case],
        peak: u64,
        page: &mut serde_json::Value,
    ) {
        if cases.iter().any(|c| c.memory_mib.is_some()) {
            page["peak_group_mib"] = peak.into();
            if let Some(results) = page["results"].as_array_mut() {
                for (row, case) in results.iter_mut().zip(cases) {
                    row["memory_mib"] = case.memory_mib.unwrap_or(self.case_memory_mib).into();
                }
            }
        }
    }

    pub(in crate::run::ci::suite) fn reserve(
        &self,
        cases: &[Case],
        memory: u64,
        scratch: u64,
    ) -> Result<Reservation> {
        let mut budget = Reservation {
            shared: scratch,
            group: self.case_memory_mib,
            index: None,
            costs: Vec::new(),
        };
        let mut stream = 0;
        if let Some(fixture) = &self.fixture
            && let Some(kind) = fixture.index(cases)?
        {
            budget.index = Some(kind);
            let (shared, per_group) = kind.memory(fixture.max_mib);
            budget.shared += shared;
            stream = per_group;
        }
        let limit = memory.saturating_sub(budget.shared);
        ensure!(
            self.case_memory_mib <= limit,
            "memory_mib must cover the fixture index, scratch_mib and one case"
        );
        for (i, case) in cases.iter().enumerate() {
            let buffer = match self.fixture.as_ref().and_then(|f| f.access(case).index()) {
                Some(_) => stream,
                None => 0,
            };
            let estimate = case.memory_mib.unwrap_or(self.case_memory_mib);
            ensure!(
                (1..=limit.saturating_sub(buffer)).contains(&estimate),
                "memory_mib for group {} must fit with shared data and its comparison stream",
                case.id
            );
            let cost = estimate + buffer;
            // Allocate once, and only at the first difference. Ordinary
            // suites need a single division to check their memory limit.
            if i == 0 {
                budget.group = cost;
            } else if cost != budget.group || !budget.costs.is_empty() {
                if budget.costs.is_empty() {
                    budget.costs.reserve_exact(cases.len());
                    budget.costs.resize(i, budget.group);
                }
                budget.costs.push(cost);
                budget.group = budget.group.min(cost);
            }
        }
        Ok(budget)
    }
}
