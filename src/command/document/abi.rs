//! Native test clients own a numeric handle rather than a pointer to Rust
//! state. A concurrent close prevents future lookups, while comparisons
//! that already hold an Arc can finish without a lock.
use super::{MAX_MIB, MIB, Plan, WINDOW};
use std::{
    collections::BTreeMap,
    panic::catch_unwind,
    sync::{Arc, Mutex},
    time::Instant,
};

struct Reference {
    plan: Plan,
    rows: Vec<u32>,
}

struct Registry {
    next: u64,
    live: BTreeMap<u64, Arc<Reference>>,
}

static REFERENCES: Mutex<Registry> = Mutex::new(Registry {
    next: 1,
    live: BTreeMap::new(),
});

/// Compile one document (count zero) or a sequence of exactly count documents.
///
/// # Safety
/// For a non-null pointer and a permitted length, the caller must provide
/// one initialized, readable, immutable allocation until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_json_open_v1(
    data: *const u8,
    len: usize,
    max_mib: u32,
    count: u32,
) -> u64 {
    if data.is_null()
        || !(1..=MAX_MIB).contains(&u64::from(max_mib))
        || !(1..=max_mib as usize * MIB).contains(&len)
    {
        return 0;
    }
    catch_unwind(|| {
        let deadline = Instant::now() + WINDOW;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        // SAFETY: Length is bounded and the caller guarantees the input
        // is readable for the call. The registry owns only copied data.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
        let plan = Plan::build(bytes, u64::from(max_mib), deadline).ok()?;
        let mut rows = Vec::new();
        if count > 0 {
            let positions = plan.sequence(count).ok()?;
            rows.try_reserve_exact(count as usize).ok()?;
            rows.extend(positions);
        }
        if Instant::now() >= deadline {
            return None;
        }
        let reference = Arc::new(Reference { plan, rows });
        let mut registry = REFERENCES.lock().ok()?;
        let id = registry.next;
        registry.next = id.checked_add(1)?;
        registry.live.insert(id, reference);
        Some(id)
    })
    .ok()
    .flatten()
    .unwrap_or(0)
}

/// Return zero for equality, a one-based byte position for a difference,
/// or SIZE_MAX for a caller error, expired check or unknown handle.
///
/// # Safety
/// For a non-null pointer and a permitted length, the caller must provide
/// one initialized, readable, immutable allocation until this call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_json_check_v1(
    handle: u64,
    index: u32,
    data: *const u8,
    len: usize,
) -> usize {
    if data.is_null() || len > MAX_MIB as usize * MIB {
        return usize::MAX;
    }
    catch_unwind(|| {
        let record = REFERENCES.lock().ok()?.live.get(&handle)?.clone();
        let plan = &record.plan;
        if len > plan.limit {
            return None;
        }
        let root = if index == 0 && record.rows.is_empty() {
            0
        } else {
            *record.rows.get(index.checked_sub(1)? as usize)? as usize
        };
        // SAFETY: Null and oversized buffers were rejected above. The
        // borrowed input cannot escape the comparison.
        let actual = unsafe { std::slice::from_raw_parts(data, len) };
        let deadline = Instant::now() + WINDOW;
        let result = plan.compare_at(root, actual, deadline);
        (Instant::now() < deadline).then(|| result.err().map_or(0, |i| i + 1))
    })
    .ok()
    .flatten()
    .unwrap_or(usize::MAX)
}

#[unsafe(no_mangle)]
pub extern "C" fn aos_json_close_v1(handle: u64) -> i32 {
    catch_unwind(|| {
        let removed = REFERENCES.lock().ok()?.live.remove(&handle)?;
        drop(removed);
        Some(0)
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}
