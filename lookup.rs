//! Per-directory cache used by the opt-in MO2 source patch.
//! The C++ side already supplies canonical, lower-case UTF-16 names.
use std::{collections::HashMap, slice, sync::RwLock};

type Lookup = RwLock<HashMap<Box<[u16]>, u32>>;
const MISS: u32 = u32::MAX;

#[no_mangle]
pub extern "C" fn mo2_lookup_new_v1() -> *mut Lookup {
    Box::into_raw(Box::new(Lookup::default()))
}

/// # Safety
/// The live handle must come from mo2_lookup_new_v1 and have no remaining users.
#[no_mangle]
pub unsafe extern "C" fn mo2_lookup_drop_v1(handle: *mut Lookup) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

/// # Safety
/// Pass a live handle and a readable UTF-16 slice valid for the call.
/// op: 0 find, 1 insert unless present, 2 erase, 3 clear. UINT_MAX is reserved.
#[no_mangle]
pub unsafe extern "C" fn mo2_lookup_v1(
    handle: *const Lookup,
    op: u32,
    name: *const u16,
    len: usize,
    id: u32,
) -> u32 {
    let Some(map) = (unsafe { handle.as_ref() }) else {
        return MISS;
    };
    if op == 3 {
        map.write().unwrap_or_else(|e| e.into_inner()).clear();
        return MISS;
    }
    if name.is_null() || len > isize::MAX as usize / 2 {
        return MISS;
    }
    let key = unsafe { slice::from_raw_parts(name, len) };
    match op {
        0 => map
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied()
            .unwrap_or(MISS),
        1 if id != MISS => *map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .entry(key.into())
            .or_insert(id),
        2 => map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key)
            .unwrap_or(MISS),
        _ => MISS,
    }
}
