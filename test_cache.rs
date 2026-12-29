use mo2_scan::{cache::Store, profile, Origin};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Test(PathBuf);
impl Test {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let t = Self(std::env::temp_dir().join(format!(
            "idx2-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&t.0).unwrap();
        for d in [
            "Cache",
            "Data",
            "MO/profiles/P",
            "MO/mods/A/sub",
            "MO/mods/B/sub",
            "MO/overwrite",
        ] {
            fs::create_dir_all(t.0.join(d)).unwrap();
        }
        t.write("MO/mods/A/sub/X", "abc");
        t.write("MO/mods/B/sub/x", "xyz");
        t.list("+A\n+B");
        t
    }
    fn write(&self, p: &str, data: &str) {
        fs::write(self.0.join(p), data).unwrap();
    }
    fn list(&self, s: &str) {
        self.write("MO/profiles/P/modlist.txt", s);
    }
    fn origins(&self) -> Vec<Origin> {
        profile(&self.0.join("MO"), "P", &self.0.join("Data")).unwrap()
    }
    fn store(&self) -> Store {
        Store::open(
            &self.0.join("Cache"),
            &self.0.join("MO"),
            &self.0.join("Data"),
        )
        .unwrap()
    }
    fn warm(&self) {
        // Freshly created NTFS directory times may settle during the first enumeration.
        for _ in 0..5 {
            if !self
                .store()
                .update(&self.origins(), 3, None, false)
                .unwrap()
                .published
            {
                return;
            }
        }
        panic!("cache failed to converge");
    }
}
impl Drop for Test {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn reuse_across_opens_and_force_one() {
    let t = Test::new();
    t.warm();
    let mut store = t.store();
    let path = store.path().to_owned();
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let c = store.update(&t.origins(), 4, None, false).unwrap();
    assert!(c.rebuilt.is_empty() && !c.published);
    assert_eq!(c.lookup("SUB/x").len(), 2);
    assert_eq!(before, fs::metadata(&path).unwrap().modified().unwrap());
    assert_eq!(
        store
            .update(&t.origins(), 2, Some(2), false)
            .unwrap()
            .rebuilt,
        [2]
    );
    assert_eq!(
        store.update(&t.origins(), 2, None, true).unwrap().rebuilt,
        [0, 1, 2, 3]
    );
}

#[test]
fn nested_change_add_rename_delete() {
    let t = Test::new();
    t.warm();
    let mut s = t.store();
    let roots = t.origins();
    let path = t.0.join("MO/mods/A/sub/X");
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(before - std::time::Duration::from_secs(60))
        .unwrap();
    drop(file);
    assert_eq!(s.update(&roots, 3, None, false).unwrap().rebuilt, [2]);
    t.write("MO/mods/A/sub/X", "new contents");
    t.write("MO/mods/A/sub/extra", "more");
    let c = s.update(&roots, 3, None, false).unwrap();
    assert_eq!(c.rebuilt, [2]);
    assert_eq!(c.lookup("sub/x").last().unwrap().size, 12);
    assert_eq!(c.lookup("sub/extra").len(), 1);
    fs::rename(&path, t.0.join("MO/mods/A/sub/other")).unwrap();
    fs::remove_file(t.0.join("MO/mods/A/sub/extra")).unwrap();
    let c = s.update(&roots, 3, None, false).unwrap();
    assert_eq!(c.rebuilt, [2]);
    assert_eq!(c.lookup("sub/x").last().unwrap().origin, 1);
    assert_eq!(c.lookup("sub/other")[0].origin, 2);
    assert!(c.lookup("sub/extra").is_empty());
}

#[test]
fn reorder_then_disable_and_restore() {
    let t = Test::new();
    t.warm();
    let mut s = t.store();
    t.list("+B\n+A");
    let c = s.update(&t.origins(), 3, None, false).unwrap();
    assert!(c.rebuilt.is_empty() && c.published);
    assert_eq!(c.reordered.len(), 2);
    assert_eq!(c.lookup("sub/x").last().unwrap().relative, "sub\\x");
    t.list("-B\n+A");
    let c = s.update(&t.origins(), 3, None, false).unwrap();
    assert_eq!(c.removed.len(), 1);
    assert_eq!(c.lookup("sub/x").len(), 1);
    t.list("+A\n+B");
    assert_eq!(s.update(&t.origins(), 3, None, false).unwrap().rebuilt, [1]);
}

#[test]
fn corruption_rebuild_and_failed_scan_rollback() {
    let t = Test::new();
    t.warm();
    let mut s = t.store();
    let p = s.path().to_owned();
    let valid = fs::read(&p).unwrap();
    fs::rename(t.0.join("MO/mods/B"), t.0.join("MO/mods/Moved")).unwrap();
    assert!(s.update(&t.origins(), 4, None, false).is_err());
    assert_eq!(fs::read(&p).unwrap(), valid);
    fs::rename(t.0.join("MO/mods/Moved"), t.0.join("MO/mods/B")).unwrap();
    let mut flipped = valid.clone();
    *flipped.last_mut().unwrap() ^= 1;
    for bad in [vec![], valid[..10].to_vec(), flipped] {
        fs::write(&p, bad).unwrap();
        assert_eq!(
            s.update(&t.origins(), 3, None, false)
                .unwrap()
                .rebuilt
                .len(),
            4
        );
        assert!(s.recovered);
    }
}

#[test]
fn reject_input_cache_and_concurrent_writers() {
    let t = Test::new();
    let mo = t.0.join("MO");
    let data = t.0.join("Data");
    for bad in [mo.clone(), mo.join("mods/A"), data.clone()] {
        assert!(Store::open(&bad, &mo, &data).is_err());
    }
    let first = t.store();
    assert!(Store::open(&t.0.join("Cache"), &mo, &data).is_err());
    drop(first);
    let _next = t.store();
}
