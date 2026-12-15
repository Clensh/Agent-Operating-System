//! Never expose pointers to internal state. Removing an ID stops new calls.
//! Active callers finish on their own Arc without holding the registry lock.
use super::{MAX_MIB, MIB, Reference, Separator};
use std::{
    collections::BTreeMap,
    panic::catch_unwind,
    sync::{Arc, Mutex},
};

struct Entry {
    reference: Reference,
    rows: Vec<u32>,
    limit: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Json,
    Records,
}

impl Entry {
    fn kind(&self) -> Kind {
        match self.reference {
            Reference::Json(_) => Kind::Json,
            Reference::Records(_) => Kind::Records,
        }
    }

    fn root(&self, index: u32) -> Option<usize> {
        if self.rows.is_empty() {
            return (index == 0).then_some(0);
        }
        Some(*self.rows.get(index.checked_sub(1)? as usize)? as usize)
    }
}

struct Registry {
    next: u64,
    live: BTreeMap<u64, Arc<Entry>>,
}

static REFERENCES: Mutex<Registry> = Mutex::new(Registry {
    next: 1,
    live: BTreeMap::new(),
});

// Callers must uphold the input contract of the exported functions.
unsafe fn open(
    data: *const u8,
    len: usize,
    max_mib: u32,
    count: u32,
    separator: Option<Separator>,
) -> u64 {
    if data.is_null()
        || !(1..=MAX_MIB).contains(&u64::from(max_mib))
        || !(1..=max_mib as usize * MIB).contains(&len)
    {
        return 0;
    }
    catch_unwind(|| {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).ok()?;
        // SAFETY: The range is bounded and readable until this call returns.
        // Only the copy enters the registry.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
        let reference = Reference::build(bytes, u64::from(max_mib), separator).ok()?;
        let mut rows = Vec::new();
        if count > 0 {
            let positions = reference.sequence(count).ok()?;
            rows.try_reserve_exact(count as usize).ok()?;
            rows.extend(positions);
        }
        let entry = Arc::new(Entry {
            reference,
            rows,
            limit: max_mib as usize * MIB,
        });
        let mut registry = REFERENCES.lock().ok()?;
        let id = registry.next;
        registry.next = id.checked_add(1)?;
        registry.live.insert(id, entry);
        Some(id)
    })
    .ok()
    .flatten()
    .unwrap_or(0)
}

unsafe fn check(kind: Kind, handle: u64, index: u32, data: *const u8, len: usize) -> usize {
    if data.is_null() || len > MAX_MIB as usize * MIB {
        return usize::MAX;
    }
    catch_unwind(|| {
        let entry = REFERENCES.lock().ok()?.live.get(&handle)?.clone();
        if entry.kind() != kind || len > entry.limit {
            return None;
        }
        let root = entry.root(index)?;
        // SAFETY: The caller guarantees a readable immutable range. Reject
        // invalid handles and lengths before borrowing it for this call.
        let actual = unsafe { std::slice::from_raw_parts(data, len) };
        entry.reference.check(root, actual).ok()
    })
    .ok()
    .flatten()
    .unwrap_or(usize::MAX)
}

fn close(kind: Kind, handle: u64) -> i32 {
    catch_unwind(|| {
        let removed = {
            let mut registry = REFERENCES.lock().ok()?;
            if registry.live.get(&handle)?.kind() != kind {
                return None;
            }
            registry.live.remove(&handle)?
        };
        drop(removed);
        Some(0)
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}

/// Compile a JSON document or an array of exactly count documents.
///
/// # Safety
/// Supply one initialized, readable, immutable allocation for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_json_open_v1(
    data: *const u8,
    len: usize,
    max_mib: u32,
    count: u32,
) -> u64 {
    // SAFETY: Same input contract as open.
    unsafe { open(data, len, max_mib, count, None) }
}

/// Compare one document or sequence entry, returning zero only on success.
///
/// # Safety
/// Supply one initialized, readable, immutable allocation for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_json_check_v1(
    handle: u64,
    index: u32,
    data: *const u8,
    len: usize,
) -> usize {
    // SAFETY: Same input contract as check.
    unsafe { check(Kind::Json, handle, index, data, len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn aos_json_close_v1(handle: u64) -> i32 {
    close(Kind::Json, handle)
}

/// Compile a nonempty collection terminated by LF or NUL.
///
/// # Safety
/// Supply one initialized, readable, immutable allocation for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_records_open_v1(
    data: *const u8,
    len: usize,
    max_mib: u32,
    delimiter: u32,
) -> u64 {
    let separator = match delimiter {
        0 => Separator::Nul,
        10 => Separator::Lf,
        _ => return 0,
    };
    // SAFETY: Same input contract as open.
    unsafe { open(data, len, max_mib, 0, Some(separator)) }
}

/// Compare unordered records, returning zero only for equal multiplicities.
///
/// # Safety
/// Supply one initialized, readable, immutable allocation for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aos_records_check_v1(handle: u64, data: *const u8, len: usize) -> usize {
    // SAFETY: Same input contract as check.
    unsafe { check(Kind::Records, handle, 0, data, len) }
}

#[unsafe(no_mangle)]
pub extern "C" fn aos_records_close_v1(handle: u64) -> i32 {
    close(Kind::Records, handle)
}
