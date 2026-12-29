use mo2_scan::{profile, Index};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "mo2-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        let f = Self(p);
        for d in [
            "profiles/Test",
            "mods/Low",
            "mods/High",
            "mods/Off",
            "overwrite",
            "game",
        ] {
            fs::create_dir_all(f.0.join(d)).unwrap();
        }
        f.write(
            "profiles/Test/modlist.txt",
            "\u{feff}# profile\r\n+High\r\n-Off\r\n+Off\r\n*Low\r\n",
        );
        for d in ["game", "mods/Low", "mods/High", "mods/Off", "overwrite"] {
            f.write(&format!("{d}/Textures/Asset.dds"), d);
        }
        f
    }
    fn write(&self, name: &str, data: &str) {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    fn build(&self, workers: usize) -> std::io::Result<Index> {
        Index::build(profile(&self.0, "Test", &self.0.join("game"))?, workers)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn stable_priority_and_case() {
    let f = Fixture::new();
    let x = f.build(1).unwrap();
    let y = f.build(8).unwrap();
    assert_eq!(x.files(), y.files());
    assert_eq!(directory_chains(&x), directory_chains(&y));
    let chain = x.lookup("TEXTURES/asset.DDS").unwrap();
    assert_eq!(
        chain
            .iter()
            .map(|p| x.origins()[p.origin].name.as_str())
            .collect::<Vec<_>>(),
        ["Data", "Low", "High", "Overwrite"]
    );
    assert_eq!(chain.last().unwrap().size, 9);
}

#[test]
fn cleanup_only_at_root() {
    let f = Fixture::new();
    for path in [
        "FOMOD/x/y.txt",
        "MEta.ini",
        "readME.txt",
        "z/meta.ini",
        "z/fomod/α😀.txt",
        "x.mohidden",
        "test.bsa",
    ] {
        f.write(&format!("mods/High/{path}"), "");
    }
    fs::create_dir(f.0.join("mods/High/empty")).unwrap();
    let x = f.build(2).unwrap();
    for k in ["fomod/x/y.txt", "meta.ini", "readme.txt"] {
        assert!(x.lookup(k).is_none());
    }
    for k in ["z/meta.ini", "z/fomod/Α😀.txt", "x.mohidden", "test.bsa"] {
        assert!(x.lookup(k).is_some());
    }
    assert!(x.dirs().contains_key("empty"));
    assert!(!x.dirs().contains_key("fomod"));
}

#[test]
fn refresh_removes_stale_rows_and_preserves_lower_priorities() {
    let f = Fixture::new();
    let mut x = f.build(3).unwrap();
    fs::remove_dir_all(f.0.join("overwrite/Textures")).unwrap();
    f.write("overwrite/new/a.txt", "new");
    x.refresh(3).unwrap();
    assert_eq!(
        x.lookup("textures/asset.dds")
            .unwrap()
            .last()
            .unwrap()
            .origin,
        2
    );
    assert_eq!(x.lookup("new/a.txt").unwrap()[0].size, 3);
    f.write("mods/Low/new/a.txt", "lower");
    x.refresh(1).unwrap();
    let fresh = f.build(1).unwrap();
    assert_eq!(x.files(), fresh.files());
    assert_eq!(directory_chains(&x), directory_chains(&fresh));
}

#[test]
fn failed_refresh_is_transactional() {
    let f = Fixture::new();
    let mut x = f.build(4).unwrap();
    let before = x.files().clone();
    fs::rename(f.0.join("mods/High"), f.0.join("mods/Moved")).unwrap();
    assert!(x.refresh(2).is_err());
    assert!(x.refresh(999).is_err());
    assert_eq!(before, *x.files());
    assert!(f.build(1).is_err());
}

#[test]
fn rejects_path_escape_and_bad_thread_count() {
    let f = Fixture::new();
    assert!(f.build(0).is_err());
    assert!(profile(&f.0, "..", &f.0).is_err());
    f.write("profiles/Test/modlist.txt", "+../game");
    assert!(f.build(4).is_err());
}

// NTFS can publish parent directory timestamp changes after a file closes.
// Compare directory identity and priority; file metadata is compared in full.
fn directory_chains(index: &Index) -> std::collections::BTreeMap<&str, Vec<(usize, &str)>> {
    index
        .dirs()
        .iter()
        .map(|(key, v)| {
            (
                key.as_ref(),
                v.iter().map(|p| (p.origin, p.relative.as_ref())).collect(),
            )
        })
        .collect()
}
