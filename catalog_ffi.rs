//! Bulk C++ read access to a validated generation. Strings are UTF-8 spans,
//! copied into a single arena so the writer lock can be released before return.
use crate::{cache::Store, profile};
use std::{path::Path, ptr, slice};

#[repr(C)]
pub struct Input {
    data: *const u16,
    units: usize,
}
impl Input {
    unsafe fn string(&self) -> Option<String> {
        if self.units == 0 || self.units > 32767 || self.data.is_null() {
            return None;
        }
        let s = unsafe { slice::from_raw_parts(self.data, self.units) };
        if s.contains(&0) {
            return None;
        }
        String::from_utf16(s).ok()
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Span {
    offset: usize,
    len: usize,
}
#[repr(C)]
pub struct Source {
    name: Span,
    root: Span,
    rebuilt: usize,
}
#[repr(C)]
pub struct Row {
    key: Span,
    relative: Span,
    source: usize,
    size: u64,
    modified: u64,
    flags: usize,
}
#[repr(C)]
#[derive(Default)]
pub struct ArchiveStats {
    containers: usize,
    parsed: usize,
    published: usize,
}
struct Owned {
    arena: Vec<u8>,
    sources: Vec<Source>,
    rows: Vec<Row>,
}
#[repr(C)]
pub struct CatalogView {
    owner: *mut Owned,
    text: *const u8,
    sources: *const Source,
    source_count: usize,
    rows: *const Row,
    row_count: usize,
}
fn add(arena: &mut Vec<u8>, s: &str) -> Span {
    let offset = arena.len();
    arena.extend_from_slice(s.as_bytes());
    Span {
        offset,
        len: s.len(),
    }
}

fn load(
    args: &[String],
    workers: usize,
    archives: bool,
    stats: Option<&mut ArchiveStats>,
    all_archives: bool,
) -> std::io::Result<Owned> {
    let instance = std::path::absolute(&args[0])?;
    let data = std::path::absolute(&args[2])?;
    let (origins, mut store, profiles) = if args.len() == 6 {
        let mods = std::path::absolute(&args[4])?;
        let overwrite = std::path::absolute(&args[5])?;
        let roots = crate::profile_at(&instance, &mods, &overwrite, &args[1], &data)?;
        let db = Store::open_layout(Path::new(&args[3]), &instance, &data, &[&mods, &overwrite])?;
        (roots, db, instance)
    } else {
        (
            profile(&instance, &args[1], &data)?,
            Store::open(Path::new(&args[3]), &instance, &data)?,
            instance.join("profiles"),
        )
    };
    let catalog = store.update(&origins, workers, None, false)?;
    let mut arena = Vec::with_capacity(catalog.records.len() * 96);
    let mut sources = Vec::with_capacity(origins.len());
    for (i, o) in origins.iter().enumerate() {
        sources.push(Source {
            name: add(&mut arena, &o.name),
            root: add(&mut arena, &o.root.to_string_lossy()),
            rebuilt: usize::from(catalog.rebuilt.binary_search(&i).is_ok()),
        });
    }
    let mut rows = Vec::with_capacity(catalog.records.len());
    if archives {
        let merged = crate::overlay::Overlay::update(
            &catalog,
            &origins,
            &profiles.join(&args[1]),
            all_archives,
            false,
        )?;
        if let Some(stats) = stats {
            stats.containers = merged.containers.len();
            stats.parsed = merged.parsed.len();
            stats.published = usize::from(merged.published);
        }
        let names: Vec<_> = merged
            .containers
            .iter()
            .map(|c| add(&mut arena, c.name()))
            .collect();
        let mut loose = catalog.records.iter().filter(|r| !r.directory);
        rows.reserve(merged.entries.len());
        for group in merged.groups() {
            let key = add(&mut arena, &group[0].key);
            for (j, e) in group.iter().enumerate() {
                let winner = usize::from(j + 1 == group.len()) << 1;
                let source = e.origin(&merged.containers);
                if let Some(i) = e.archive() {
                    let a = &merged.containers[i];
                    rows.push(Row {
                        key,
                        relative: names[i],
                        source,
                        size: u64::MAX,
                        modified: a.modified,
                        flags: winner | 4 | (a.order << 32),
                    });
                } else {
                    let r = loose
                        .next()
                        .ok_or_else(|| std::io::Error::other("missing loose provider"))?;
                    if r.origin != source || r.key.as_ref() != e.key.as_ref() {
                        return Err(std::io::Error::other("invalid loose provider"));
                    }
                    rows.push(Row {
                        key,
                        relative: add(&mut arena, &r.relative),
                        source,
                        size: r.size,
                        modified: r.modified,
                        flags: winner,
                    });
                }
            }
        }
        return Ok(Owned {
            arena,
            sources,
            rows,
        });
    }
    for group in catalog.groups() {
        let key = add(&mut arena, &group[0].key);
        for (i, r) in group.iter().enumerate() {
            rows.push(Row {
                key,
                relative: add(&mut arena, &r.relative),
                source: r.origin,
                size: r.size,
                modified: r.modified,
                flags: usize::from(r.directory) | (usize::from(i + 1 == group.len()) << 1),
            });
        }
    }
    Ok(Owned {
        arena,
        sources,
        rows,
    })
}

/// # Safety
/// args references four valid UTF-16 slices (instance, profile, Data, cache).
/// out must be writable and unowned. Release the returned view exactly once.
#[no_mangle]
pub unsafe extern "C" fn mo2_catalog_v2(
    args: *const Input,
    workers: usize,
    out: *mut CatalogView,
) -> i32 {
    unsafe { build_view(args, 4, workers, out, false, None, false) }
}
/// # Safety
/// Same input and output contract as mo2_catalog_v2. Returns file providers
/// including archive members. Release with mo2_catalog_free_v2.
#[no_mangle]
pub unsafe extern "C" fn mo2_conflicts_v3(
    args: *const Input,
    workers: usize,
    out: *mut CatalogView,
) -> i32 {
    unsafe { build_view(args, 4, workers, out, true, None, false) }
}
/// Sandbox game policy: index every top-level container in the enabled roots.
/// # Safety
/// Same contract as mo2_conflicts_v3, with separate writable statistics storage.
#[no_mangle]
pub unsafe extern "C" fn mo2_sandbox_v5(
    args: *const Input,
    workers: usize,
    out: *mut CatalogView,
    stats: *mut ArchiveStats,
) -> i32 {
    if stats.is_null() {
        return -1;
    }
    let mut counts = ArchiveStats::default();
    let result = unsafe { build_view(args, 4, workers, out, true, Some(&mut counts), true) };
    unsafe { stats.write(counts) };
    result
}
/// Index only active archives in the supplied game's saved profile.
/// # Safety
/// Same input, lifetime and output contract as mo2_sandbox_v5.
#[no_mangle]
pub unsafe extern "C" fn mo2_profile_v6(
    args: *const Input,
    workers: usize,
    out: *mut CatalogView,
    stats: *mut ArchiveStats,
) -> i32 {
    if stats.is_null() {
        return -1;
    }
    let mut counts = ArchiveStats::default();
    let rc = unsafe { build_view(args, 4, workers, out, true, Some(&mut counts), false) };
    unsafe { stats.write(counts) };
    rc
}
/// Resolved profile directory, profile name, Data, private cache, mods and overwrite.
/// Modes 0, 1 and 2 select loose files, profile archives or the sandbox fixture.
/// # Safety
/// Pass six valid UTF-16 inputs, an empty view and writable statistics storage.
/// Release successful views with mo2_catalog_free_v2.
#[no_mangle]
pub unsafe extern "C" fn mo2_layout_v7(
    args: *const Input,
    workers: usize,
    out: *mut CatalogView,
    stats: *mut ArchiveStats,
    mode: usize,
) -> i32 {
    if stats.is_null() || mode > 2 {
        return -1;
    }
    let mut counts = ArchiveStats::default();
    let rc = unsafe {
        build_view(
            args,
            6,
            workers,
            out,
            mode != 0,
            Some(&mut counts),
            mode == 2,
        )
    };
    unsafe { stats.write(counts) };
    rc
}

unsafe fn build_view(
    args: *const Input,
    count: usize,
    workers: usize,
    out: *mut CatalogView,
    archives: bool,
    stats: Option<&mut ArchiveStats>,
    all_archives: bool,
) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe { ptr::write_bytes(out, 0, 1) };
    if args.is_null() || !(1..=64).contains(&workers) {
        return -1;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let args = unsafe { slice::from_raw_parts(args, count) };
        let Some(strings) = args
            .iter()
            .map(|s| unsafe { s.string() })
            .collect::<Option<Vec<_>>>()
        else {
            return -1;
        };
        let Ok(owner) = load(&strings, workers, archives, stats, all_archives) else {
            return 1;
        };
        let owner = Box::new(owner);
        let view = CatalogView {
            text: owner.arena.as_ptr(),
            sources: owner.sources.as_ptr(),
            source_count: owner.sources.len(),
            rows: owner.rows.as_ptr(),
            row_count: owner.rows.len(),
            owner: Box::into_raw(owner),
        };
        unsafe { out.write(view) };
        0
    }))
    .unwrap_or(-2)
}

/// # Safety
/// Pass the original view from mo2_catalog_v2. All slices expire at release.
#[no_mangle]
pub unsafe extern "C" fn mo2_catalog_free_v2(out: *mut CatalogView) {
    if let Some(view) = unsafe { out.as_mut() } {
        if !view.owner.is_null() {
            drop(unsafe { Box::from_raw(view.owner) });
            unsafe { ptr::write_bytes(view, 0, 1) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn independent_desktop_layouts() {
        let root = std::env::temp_dir().join(format!(
            "mo2-fresh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        for folder in [
            "custom profiles/Default",
            "files/A",
            "writes",
            "game",
            "cache",
            "files/cache",
            "alternate/Default",
        ] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("custom profiles/Default/modlist.txt"), "+A").unwrap();
        fs::write(root.join("alternate/Default/modlist.txt"), "").unwrap();
        fs::write(root.join("files/A/a.txt"), "test").unwrap();
        let mut args: Vec<_> = [
            "custom profiles",
            "Default",
            "game",
            "cache",
            "files",
            "writes",
        ]
        .iter()
        .map(|s| root.join(s).display().to_string())
        .collect();
        args[1] = "Default".into();
        assert_eq!(load(&args, 2, false, None, false).unwrap().rows.len(), 1);
        args[0] = root.join("alternate").display().to_string();
        assert!(load(&args, 2, false, None, false).unwrap().rows.is_empty());
        args[3] = root.join("files/cache").display().to_string();
        assert!(load(&args, 2, false, None, false).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
