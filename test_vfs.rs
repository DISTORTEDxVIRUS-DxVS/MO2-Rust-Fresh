use mo2_scan::vfs::{profile_mounts, Backend, Mount, Rules, Session};
use std::{
    fs, io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
#[derive(Default)]
struct Sink {
    clears: usize,
    calls: Vec<Mount>,
    fail: bool,
}
impl Backend for Sink {
    fn clear(&mut self) -> io::Result<()> {
        self.clears += 1;
        self.calls.clear();
        Ok(())
    }
    fn link(&mut self, m: &Mount) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("test failure"));
        }
        self.calls.push(m.clone());
        Ok(())
    }
}
struct Setup(PathBuf);
impl Setup {
    fn new() -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "mo2-routes-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        for sub in [
            "profiles/P",
            "mods/A/tex",
            "mods/B/tex",
            "overwrite",
            "Data",
        ] {
            fs::create_dir_all(p.join(sub)).unwrap();
        }
        fs::write(p.join("profiles/P/modlist.txt"), "+B\n+A\n-Disabled").unwrap();
        fs::write(p.join("mods/A/tex/one"), "A").unwrap();
        fs::write(p.join("mods/B/tex/one"), "B").unwrap();
        Self(p)
    }
    fn mounts(&self) -> Vec<Mount> {
        profile_mounts(&self.0, "P", &self.0.join("Data"), "Overwrite").unwrap()
    }
    fn apply(&self, s: &mut Session, b: &mut Sink) -> &'static str {
        s.update(b, self.mounts(), Rules::from_instance(&self.0).unwrap(), 2)
            .unwrap()
            .mode
    }
}
impl Drop for Setup {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn priority_and_fallback() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    assert_eq!(f.apply(&mut s, &mut b), "full");
    assert_eq!(b.calls.len(), 3);
    let key = f.0.join("Data/TEX/ONE");
    assert_eq!(s.resolve(&key).unwrap().source, f.0.join("mods/B/tex/one"));
    fs::write(f.0.join("mods/B/tex/one"), "edited").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "reuse");
    fs::remove_file(f.0.join("mods/B/tex/one")).unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "patch");
    assert_eq!(s.resolve(&key).unwrap().source, f.0.join("mods/A/tex/one"));
    assert_eq!(b.clears, 1);
    fs::remove_file(f.0.join("mods/A/tex/one")).unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    assert!(s.resolve(&key).is_none());
    assert_eq!(b.clears, 2);
}

#[test]
fn skip_rules_and_containers() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    f.apply(&mut s, &mut b);
    fs::create_dir(f.0.join("mods/B/tex/.Git")).unwrap();
    fs::write(f.0.join("mods/B/tex/.Git/stuff"), "x").unwrap();
    fs::write(f.0.join("mods/B/tex/one.MOHIDDEN"), "x").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "reuse");
    fs::write(f.0.join("mods/A/Main.ba2"), "asset").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "patch");
    assert!(s.resolve(&f.0.join("Data/Main.ba2")).is_some());
    assert!(s.resolve(&f.0.join("Data/tex/.git/stuff")).is_none());
    fs::write(
        f.0.join("ModOrganizer.ini"),
        "[Settings]\nskip_directories=.git, tex\nskip_file_suffixes=.BA2, .mohidden",
    )
    .unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    assert!(s.resolve(&f.0.join("Data/Main.ba2")).is_none());
    assert!(s.resolve(&f.0.join("Data/tex/one")).is_none());
}

#[test]
fn output_target_and_new_directory() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    f.apply(&mut s, &mut b);
    let data = f.0.join("Data");
    assert_eq!(s.resolve(&data).unwrap().source, f.0.join("overwrite"));
    assert!(profile_mounts(&f.0, "P", &data, "Disabled").is_err());
    let custom = profile_mounts(&f.0, "P", &data, "A").unwrap();
    assert_eq!(
        s.update(&mut b, custom, Rules::default(), 3).unwrap().mode,
        "full"
    );
    assert_eq!(s.resolve(&data).unwrap().source, f.0.join("mods/A"));
    assert_eq!(
        s.resolve(&data.join("tex/one")).unwrap().source,
        f.0.join("mods/B/tex/one")
    );
    f.apply(&mut s, &mut b);
    fs::create_dir(f.0.join("mods/B/newdir")).unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    fs::write(f.0.join("mods/B/newdir/native.DLL"), "placeholder").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
}

#[test]
fn explicit_file_mapping_and_reset() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    let mut mounts = f.mounts();
    let dst = f.0.join("Data/tex/one");
    let src = f.0.join("profiles/P/modlist.txt");
    mounts.push(Mount {
        source: src.clone(),
        target: dst.clone(),
        directory: false,
        create: false,
    });
    s.update(&mut b, mounts, Rules::default(), 3).unwrap();
    assert_eq!(s.resolve(&dst).unwrap().source, src);
    assert_eq!(f.apply(&mut s, &mut b), "patch");
    s.invalidate();
    assert_eq!(f.apply(&mut s, &mut b), "full");
}

#[test]
fn fail_and_recover() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    f.apply(&mut s, &mut b);
    fs::write(f.0.join("mods/A/tex/new"), "entry").unwrap();
    b.fail = true;
    assert!(s.update(&mut b, f.mounts(), Rules::default(), 2).is_err());
    assert!(s.routes().next().is_none());
    assert!(b.calls.is_empty());
    b.fail = false;
    assert_eq!(f.apply(&mut s, &mut b), "full");
    let clears = b.clears;
    fs::rename(f.0.join("mods/A"), f.0.join("removed")).unwrap();
    assert!(s.update(&mut b, f.mounts(), Rules::default(), 2).is_err());
    assert_eq!(b.clears, clears);
}

#[test]
fn collision_rejected_before_backend_mutation() {
    let f = Setup::new();
    let (mut s, mut b) = (Session::default(), Sink::default());
    fs::write(f.0.join("overwrite/tex"), "file").unwrap();
    assert!(s.update(&mut b, f.mounts(), Rules::default(), 2).is_err());
    assert_eq!(b.clears, 0);
}

#[test]
fn parallel_cold_plan_matches_replanned_unicode_and_retargeted_mounts() {
    let f = Setup::new();
    let mut mounts = f.mounts();
    for m in &mounts[..2] {
        fs::write(m.source.join("tex/\u{00c9}.dds"), "ok").unwrap();
    }
    let mut s = Session::default();
    let mut b = Sink::default();
    let first = s
        .update(&mut b, mounts.clone(), Rules::default(), 8)
        .unwrap();
    assert_eq!((first.files, first.directories), (2, 2));
    assert_eq!(b.calls, mounts);
    let file = f.0.join("Data/tex/\u{00e9}.DDS");
    assert!(s
        .resolve(&file)
        .unwrap()
        .source
        .starts_with(&mounts[1].source));
    mounts.swap(0, 1);
    let changed = s
        .update(&mut b, mounts.clone(), Rules::default(), 1)
        .unwrap();
    assert_eq!((changed.files, changed.directories), (2, 2));
    assert!(s
        .resolve(&file)
        .unwrap()
        .source
        .starts_with(&mounts[1].source));
    for m in &mut mounts {
        m.target = f.0.join("other");
    }
    assert_eq!(
        s.update(&mut b, mounts.clone(), Rules::default(), 4)
            .unwrap()
            .mode,
        "full"
    );
    assert!(s.resolve(&file).is_none());
    let mut cold = Session::default();
    cold.update(&mut b, mounts, Rules::default(), 4).unwrap();
    for r in cold.routes() {
        assert_eq!(s.resolve(&r.target).as_ref(), Some(&r));
    }
}

#[test]
fn fresh_snapshots_reach_only_full_ordered_deployments() {
    #[derive(Default)]
    struct Reader {
        seen: Vec<PathBuf>,
        hidden: usize,
        files: usize,
        fail: bool,
    }
    impl Backend for Reader {
        fn clear(&mut self) -> io::Result<()> {
            self.seen.clear();
            Ok(())
        }
        fn link(&mut self, m: &Mount) -> io::Result<()> {
            assert!(!m.directory);
            self.files += 1;
            Ok(())
        }
        fn link_scanned(
            &mut self,
            m: &Mount,
            scan: Option<&mo2_scan::walk::Snapshot>,
        ) -> io::Result<()> {
            if !m.directory {
                assert!(scan.is_none());
                return self.link(m);
            }
            let mut nesting = 0;
            for (e, raw) in scan.unwrap().entries() {
                if e.kind == 1 {
                    nesting += 1
                }
                if e.kind == 2 {
                    nesting -= 1
                }
                assert!(nesting >= 0);
                if String::from_utf16(raw).unwrap() == "x.mohidden" {
                    self.hidden += 1
                }
            }
            assert_eq!(nesting, 0);
            self.seen.push(m.source.clone());
            if self.fail && self.seen.len() == 2 {
                return Err(io::Error::other("test"));
            }
            Ok(())
        }
    }
    let f = Setup::new();
    let mut session = Session::default();
    let mut r = Reader::default();
    fs::write(f.0.join("mods/A/tex/x.mohidden"), "hidden").unwrap();
    let mut mounts = f.mounts();
    mounts.push(Mount {
        source: f.0.join("profiles/P/modlist.txt"),
        target: f.0.join("Data/list.txt"),
        directory: false,
        create: false,
    });
    let update = |s: &mut Session, r: &mut Reader| s.update(r, mounts.clone(), Rules::default(), 3);
    r.fail = true;
    assert!(update(&mut session, &mut r).is_err());
    assert!(r.seen.is_empty() && session.routes().next().is_none());
    r.fail = false;
    r.hidden = 0;
    assert_eq!(update(&mut session, &mut r).unwrap().mode, "full");
    assert_eq!(
        r.seen,
        mounts[..3]
            .iter()
            .map(|m| m.source.clone())
            .collect::<Vec<_>>()
    );
    assert!(session.resolve(&f.0.join("Data/tex/x.mohidden")).is_none());
    assert_eq!(update(&mut session, &mut r).unwrap().mode, "reuse");
    fs::write(f.0.join("mods/A/tex/new"), "new").unwrap();
    assert_eq!(update(&mut session, &mut r).unwrap().mode, "patch");
    assert_eq!((r.seen.len(), r.hidden, r.files), (3, 1, 2));
    // An invisible change in an earlier mount must still reach the native
    // replay when a later mount forces a full rebuild.
    fs::remove_file(f.0.join("mods/A/tex/x.mohidden")).unwrap();
    fs::create_dir(f.0.join("overwrite/newdir")).unwrap();
    r.hidden = 0;
    assert_eq!(
        session
            .update(&mut r, mounts.clone(), Rules::default(), 1)
            .unwrap()
            .mode,
        "full"
    );
    assert_eq!((r.seen.len(), r.hidden, r.files), (3, 0, 3));
    assert_eq!(update(&mut session, &mut r).unwrap().mode, "reuse");
    assert!(session.resolve(&f.0.join("Data/newdir")).unwrap().directory);
}

#[test]
fn unchanged_unicode_filtered_paths_and_late_mutation() {
    let f = Setup::new();
    let root = f.0.join("mods/B/tex");
    fs::create_dir_all(root.join(".GiT/sub")).unwrap();
    fs::write(root.join(".GiT/sub/ignored"), "").unwrap();
    fs::write(root.join("ignored.MOHIDDEN"), "").unwrap();
    fs::write(root.join("雪.Δ"), "").unwrap();
    for i in 0..100 {
        fs::write(root.join(format!("p{i:03}")), "").unwrap();
    }
    let (mut s, mut b) = (Session::default(), Sink::default());
    let run = |s: &mut Session, b: &mut Sink| s.update(b, f.mounts(), Rules::default(), 4).unwrap();
    let a = run(&mut s, &mut b);
    assert_eq!(a.files, 102);
    assert_eq!(run(&mut s, &mut b).unchanged_trees, 3);
    fs::write(root.join("more.mohidden"), "").unwrap();
    assert_eq!(run(&mut s, &mut b).unchanged_trees, 3);
    fs::write(root.join("zzzz"), "").unwrap();
    assert_eq!(run(&mut s, &mut b).mode, "patch");
    assert_eq!(
        s.resolve(&f.0.join("Data/tex/雪.δ")).unwrap().source,
        root.join("雪.Δ")
    );
    fs::remove_file(root.join("雪.Δ")).unwrap();
    assert_eq!(run(&mut s, &mut b).mode, "full");
    assert!(s.resolve(&f.0.join("Data/tex/雪.δ")).is_none());
    assert_eq!(run(&mut s, &mut b).unchanged_trees, 3);
}

#[test]
fn shorter_tree_and_rules_change_preserve_live_routes() {
    let f = Setup::new();
    let root = f.0.join("mods/B/tex");
    let (mut s, mut b) = (Session::default(), Sink::default());
    fs::write(root.join("two.dat"), "").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    fs::remove_file(root.join("two.dat")).unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    assert!(s.resolve(&f.0.join("Data/tex/two.dat")).is_none());
    fs::write(root.join("one.mohidden"), "").unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "reuse");
    fs::write(
        f.0.join("ModOrganizer.ini"),
        "[Settings]\nskip_file_suffixes=.bak",
    )
    .unwrap();
    assert_eq!(f.apply(&mut s, &mut b), "full");
    assert!(s.resolve(&f.0.join("Data/tex/one.mohidden")).is_some());
    assert_eq!(f.apply(&mut s, &mut b), "reuse");
}
