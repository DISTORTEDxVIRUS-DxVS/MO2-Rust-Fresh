//! Stateful virtual mappings. Only a successful update in the same, exclusively
//! owned backend is evidence that a link is deployed. Never infer this from disk.
use crate::{
    key,
    walk::{Snapshot, ENTER, LEAVE},
};
use std::{
    collections::{hash_map::Entry, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub source: PathBuf,
    pub target: PathBuf,
    pub directory: bool,
    pub create: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub suffixes: Vec<String>,
    pub directories: Vec<String>,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            suffixes: vec![".mohidden".into()],
            directories: vec![".git".into()],
        }
    }
}
impl Rules {
    pub fn from_instance(instance: &Path) -> io::Result<Self> {
        let mut cfg = Self::default();
        let raw = match fs::read(instance.join("ModOrganizer.ini")) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(cfg),
            Err(e) => return Err(e),
        };
        let mut section = false;
        for line in String::from_utf8_lossy(&raw)
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
        {
            if line.starts_with('[') {
                section = line.eq_ignore_ascii_case("[Settings]");
                continue;
            }
            if !section {
                continue;
            }
            if let Some((name, value)) = line.split_once('=') {
                let target = match name.trim() {
                    "skip_file_suffixes" => &mut cfg.suffixes,
                    "skip_directories" => &mut cfg.directories,
                    _ => continue,
                };
                if value.starts_with('@') && value != "@Invalid()" {
                    return Err(io::Error::other("unsupported skip-list encoding"));
                }
                *target = value
                    .split(',')
                    .map(|s| s.trim().trim_matches('"').to_lowercase())
                    .filter(|s| !s.is_empty() && s != "@invalid()")
                    .collect();
            }
        }
        Ok(cfg)
    }
}
pub fn profile_mounts(
    instance: &Path,
    profile: &str,
    data: &Path,
    write: &str,
) -> io::Result<Vec<Mount>> {
    let origins = crate::profile(instance, profile, data)?;
    let mut result = vec![];
    for o in origins.into_iter().skip(1) {
        result.push(Mount {
            source: o.root,
            target: data.to_owned(),
            directory: true,
            create: o.name.eq_ignore_ascii_case(write),
        });
    }
    if result.iter().filter(|m| m.create).count() != 1 {
        return Err(io::Error::other(
            "write target must be Overwrite or one enabled mod",
        ));
    }
    Ok(result)
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    relative: Box<str>,
    directory: bool,
}
type Tree = Arc<Vec<Item>>;
// Compare filtered paths in order. On the first difference materialize the
// matching prefix once. The native backend still gets the complete fresh scan.
struct Paths<'a> {
    previous: Option<&'a Tree>,
    matched: usize,
    items: Vec<Item>,
    capacity: usize,
}
impl Paths<'_> {
    fn push(&mut self, relative: &str, directory: bool) {
        if let Some(old) = self.previous {
            if old
                .get(self.matched)
                .is_some_and(|x| x.directory == directory && x.relative.as_ref() == relative)
            {
                self.matched += 1;
                return;
            }
            self.previous = None;
            self.items.reserve(self.capacity);
            self.items.extend_from_slice(&old[..self.matched]);
        } else if self.items.is_empty() {
            self.items.reserve(self.capacity);
        }
        self.items.push(Item {
            relative: relative.into(),
            directory,
        });
    }
    fn finish(mut self) -> Tree {
        if let Some(old) = self.previous {
            if old.len() == self.matched {
                return Arc::clone(old);
            }
            self.items.extend_from_slice(&old[..self.matched]);
        }
        self.items.shrink_to_fit();
        Arc::new(self.items)
    }
}
fn inspect(
    m: &Mount,
    rules: &Rules,
    previous: Option<&Tree>,
    snap: &mut Snapshot,
) -> io::Result<Tree> {
    if !m.source.is_absolute() || !m.target.is_absolute() || m.create && !m.directory {
        return Err(io::Error::other(
            "expected absolute paths and directory write targets",
        ));
    }
    if !m.directory {
        let name = m.source.to_string_lossy().to_lowercase();
        return Ok(Arc::new(
            if rules.suffixes.iter().any(|s| name.ends_with(s)) {
                vec![]
            } else {
                vec![Item {
                    relative: Box::default(),
                    directory: false,
                }]
            },
        ));
    }
    snap.refill(&m.source)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", m.source.display())))?;
    let mut result = Paths {
        previous,
        matched: 0,
        items: Vec::new(),
        capacity: snap.events.len() + 1,
    };
    result.push("", true);
    let mut prefix = String::new();
    let mut lower = String::new();
    let mut stack = Vec::new();
    let mut skip = 0;
    for (event, raw) in snap.entries() {
        if skip != 0 {
            match event.kind {
                ENTER => skip += 1,
                LEAVE => skip -= 1,
                _ => {}
            }
            continue;
        }
        if event.kind == LEAVE {
            prefix.truncate(stack.pop().unwrap());
            continue;
        }
        let old = prefix.len();
        lower.clear();
        if raw.iter().all(|&u| u < 128) {
            prefix.extend(raw.iter().map(|&u| u as u8 as char));
            lower.extend(raw.iter().map(|&u| (u as u8).to_ascii_lowercase() as char));
        } else {
            let name = String::from_utf16(raw)
                .map_err(|_| io::Error::other("invalid UTF-16 in mapping"))?;
            prefix.push_str(&name);
            lower.push_str(&name.to_lowercase());
        }
        let dir = event.kind == ENTER;
        if dir && rules.directories.contains(&lower) {
            prefix.truncate(old);
            skip = 1;
            continue;
        }
        if !dir && rules.suffixes.iter().any(|s| lower.ends_with(s)) {
            prefix.truncate(old);
            continue;
        }
        result.push(&prefix, dir);
        if dir {
            stack.push(old);
            prefix.push('\\');
        } else {
            prefix.truncate(old);
        }
    }
    Ok(result.finish())
}
// Compute cold destination keys on the scanning workers. Keys are consumed
// once, in original mount order, and never carried across a remount.
fn destination(root: &str, item: &Item) -> Box<str> {
    if item.relative.is_empty() {
        return Box::from(root);
    }
    let root = root.trim_end_matches('\\');
    let mut dest = String::with_capacity(root.len() + 1 + item.relative.len());
    dest.push_str(root);
    dest.push('\\');
    if item.relative.is_ascii() {
        let offset = dest.len();
        dest.push_str(&item.relative);
        dest[offset..].make_ascii_lowercase();
    } else {
        dest.push_str(&item.relative.to_lowercase());
    }
    dest.into_boxed_str()
}
struct Scan {
    snapshots: Vec<Option<Snapshot>>,
    trees: Vec<Tree>,
    keys: Vec<Vec<Box<str>>>,
}
fn scan(
    mounts: &[Mount],
    rules: &Rules,
    requested: usize,
    old: Option<&State>,
    allow_check: bool,
) -> io::Result<Scan> {
    if !(1..=64).contains(&requested) || mounts.is_empty() {
        return Err(io::Error::other("expected mounts and 1..64 workers"));
    }
    // With identical inputs we only need to check the filtered tree.
    // Limit simultaneous directory readers and recycle one arena per worker.
    let checking = allow_check && old.is_some_and(|s| s.mounts == mounts && &s.rules == rules);
    let workers = if checking {
        requested.min(8)
    } else {
        requested
    };
    let mut jobs: Vec<_> = (0..mounts.len()).collect();
    let prev: HashMap<_, _> = old
        .into_iter()
        .flat_map(|s| s.mounts.iter().zip(&s.trees))
        .map(|(m, t)| (&m.source, t))
        .collect();
    jobs.sort_by_key(|&i| {
        std::cmp::Reverse(prev.get(&mounts[i].source).map_or(usize::MAX, |t| t.len()))
    });
    let next = AtomicUsize::new(0);
    let empty = Arc::new(vec![]);
    let mut out = Scan {
        snapshots: (0..mounts.len()).map(|_| None).collect(),
        trees: vec![empty; mounts.len()],
        keys: vec![Vec::new(); mounts.len()],
    };
    thread::scope(|scope| -> io::Result<()> {
        let mut tasks = vec![];
        for _ in 0..workers.min(jobs.len()) {
            tasks.push(
                thread::Builder::new().spawn_scoped(scope, || -> io::Result<_> {
                    let mut batch = vec![];
                    let mut scratch = Snapshot::default();
                    while let Some(&i) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let m = &mounts[i];
                        let prior = prev.get(&m.source).copied();
                        let mut tree = inspect(m, rules, prior, &mut scratch)?;
                        let snapshot =
                            (m.directory && !checking).then(|| std::mem::take(&mut scratch));
                        if let Some(t) = prior {
                            if !m.directory && *t == tree {
                                tree = Arc::clone(t);
                            }
                        }
                        let keys = if old.is_none() {
                            let root = key(&m.target.to_string_lossy());
                            tree.iter().map(|item| destination(&root, item)).collect()
                        } else {
                            Vec::new()
                        };
                        batch.push((i, tree, keys, snapshot));
                    }
                    Ok(batch)
                })?,
            );
        }
        for task in tasks {
            for (i, t, keys, snapshot) in task
                .join()
                .map_err(|_| io::Error::other("worker failed"))??
            {
                out.trees[i] = t;
                out.keys[i] = keys;
                out.snapshots[i] = snapshot;
            }
        }
        Ok(())
    })?;
    if checking
        && out
            .trees
            .iter()
            .zip(&old.unwrap().trees)
            .any(|(a, b)| !Arc::ptr_eq(a, b))
    {
        // A change may require replay of *every* unfiltered native snapshot.
        // Discard this incomplete generation before the authoritative scan.
        drop(out);
        return scan(mounts, rules, requested, old, false);
    }
    Ok(out)
}

#[derive(Clone, Copy)]
struct Ref {
    mount: usize,
    item: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub source: PathBuf,
    pub target: PathBuf,
    pub directory: bool,
    pub create: bool,
}
struct State {
    mounts: Vec<Mount>,
    rules: Rules,
    trees: Vec<Tree>,
    links: HashMap<Box<str>, Ref>,
    directories: usize,
    inverse: Vec<(Box<str>, PathBuf)>,
}
fn joined(base: &Path, r: &str) -> PathBuf {
    if r.is_empty() {
        base.to_owned()
    } else {
        base.join(r)
    }
}
impl State {
    fn build(mounts: Vec<Mount>, rules: Rules, scan: Scan) -> io::Result<Self> {
        let mut s = Self {
            mounts,
            rules,
            trees: scan.trees,
            directories: 0,
            links: HashMap::new(),
            inverse: vec![],
        };
        s.links.reserve(s.trees.iter().map(|t| t.len()).sum());
        for (i, (m, keys)) in s.mounts.iter().zip(scan.keys).enumerate() {
            let mut keys = keys.into_iter();
            let root = if keys.len() == 0 {
                key(&m.target.to_string_lossy())
            } else {
                String::new()
            };
            for (j, item) in s.trees[i].iter().enumerate() {
                let dest = keys.next().unwrap_or_else(|| destination(&root, item));
                let entry = s.links.entry(dest);
                if let Entry::Occupied(e) = &entry {
                    let prev = e.get();
                    let previous = &s.trees[prev.mount][prev.item];
                    if item.directory != previous.directory {
                        return Err(io::Error::other(format!(
                            "file/directory collision at {}",
                            entry.key()
                        )));
                    }
                    if item.directory && !m.create {
                        continue;
                    }
                } else if item.directory {
                    s.directories += 1;
                }
                let dest = entry.key();
                if !item.directory && (dest.ends_with(".dll") || dest.ends_with(".exe")) {
                    s.inverse
                        .push((dest.clone(), joined(&m.source, &item.relative)));
                }
                entry.insert_entry(Ref { mount: i, item: j });
            }
        }
        Ok(s)
    }
    fn get(&self, id: Ref) -> (&Mount, &Item) {
        (&self.mounts[id.mount], &self.trees[id.mount][id.item])
    }
    fn route(&self, id: Ref) -> Route {
        let (m, r) = self.get(id);
        Route {
            source: joined(&m.source, &r.relative),
            target: joined(&m.target, &r.relative),
            directory: r.directory,
            create: r.directory && m.create,
        }
    }
    fn delta(&self, old: &Self) -> Result<Vec<Route>, &'static str> {
        if self.rules != old.rules {
            return Err("filters changed");
        }
        if self.inverse != old.inverse {
            return Err("inverse mappings changed");
        }
        for (k, &id) in &old.links {
            let Some(&next) = self.links.get(k) else {
                return Err("mapping removed");
            };
            let (a, f) = old.get(id);
            let (b, g) = self.get(next);
            if f.directory != g.directory {
                return Err("type changed");
            }
            if f.directory && (a != b || f != g) {
                return Err("directory or write target changed");
            }
        }
        let mut edits = vec![];
        for (k, &id) in &self.links {
            let (b, g) = self.get(id);
            if let Some(&prev) = old.links.get(k) {
                let (a, f) = old.get(prev);
                if a.source == b.source && f == g {
                    continue;
                }
            }
            if g.directory {
                return Err("directory added");
            }
            edits.push(self.route(id));
        }
        edits.sort_unstable_by(|a, b| a.target.cmp(&b.target));
        Ok(edits)
    }
}
pub trait Backend {
    fn clear(&mut self) -> io::Result<()>;
    fn link(&mut self, m: &Mount) -> io::Result<()>;
    /// The fresh directory scan is borrowed only for this full deployment.
    fn link_scanned(&mut self, m: &Mount, _scan: Option<&Snapshot>) -> io::Result<()> {
        self.link(m)
    }
}
#[derive(Debug, Clone)]
pub struct Report {
    pub mode: &'static str,
    pub reason: &'static str,
    pub calls: usize,
    pub unchanged_trees: usize,
    pub files: usize,
    pub directories: usize,
}
#[derive(Default)]
pub struct Session {
    active: Option<State>,
    counts: (usize, usize),
}
impl Session {
    pub fn invalidate(&mut self) {
        self.active = None;
        self.counts = (0, 0);
    }
    pub fn resolve(&self, destination: &Path) -> Option<Route> {
        let s = self.active.as_ref()?;
        s.links
            .get(key(&destination.to_string_lossy()).as_str())
            .map(|&id| s.route(id))
    }
    pub fn routes(&self) -> impl Iterator<Item = Route> + '_ {
        self.active
            .iter()
            .flat_map(|s| s.links.values().map(|&id| s.route(id)))
    }
    /// A session is paired with exactly one backend. Invalidate after disconnect,
    /// external changes to its virtual table, or handing control to a writer.
    pub fn update(
        &mut self,
        backend: &mut impl Backend,
        mounts: Vec<Mount>,
        rules: Rules,
        workers: usize,
    ) -> io::Result<Report> {
        let old = self.active.as_ref();
        let mut scanned = scan(&mounts, &rules, workers, old, true)?;
        let trees = &scanned.trees;
        let unchanged = old.map_or(0, |o| {
            o.trees
                .iter()
                .zip(trees)
                .filter(|(a, b)| Arc::ptr_eq(a, b))
                .count()
        });
        if old.is_some_and(|o| o.mounts == mounts && o.rules == rules && unchanged == trees.len()) {
            return Ok(Report {
                mode: "reuse",
                reason: "unchanged",
                calls: 0,
                unchanged_trees: unchanged,
                files: self.counts.0,
                directories: self.counts.1,
            });
        }
        // The native mapper still owns filtering. Offer unfiltered events, in
        // source order, only during this call. Never persist a borrowed view.
        let snapshots = std::mem::take(&mut scanned.snapshots);
        let state = State::build(mounts, rules, scanned)?;
        let delta = old.map_or(Err("new session"), |o| state.delta(o));
        let (mode, reason, calls) = match &delta {
            Ok(edits) if edits.is_empty() => ("reuse", "same effective links", 0),
            Ok(edits) => ("patch", "file winners changed", edits.len()),
            Err(reason) => ("full", *reason, state.mounts.len()),
        };
        // Once the first backend operation starts the old generation is no
        // longer a valid baseline, even if a callback fails partway through.
        self.invalidate();
        let result = match delta {
            Err(_) => backend.clear().and_then(|_| {
                state
                    .mounts
                    .iter()
                    .zip(snapshots)
                    .try_for_each(|(m, s)| backend.link_scanned(m, s.as_ref()))
            }),
            Ok(edits) => edits.into_iter().try_for_each(|r| {
                backend.link(&Mount {
                    source: r.source,
                    target: r.target,
                    directory: false,
                    create: false,
                })
            }),
        };
        if let Err(e) = result {
            let _ = backend.clear();
            return Err(e);
        }
        let directories = state.directories;
        let files = state.links.len() - directories;
        self.counts = (files, directories);
        self.active = Some(state);
        Ok(Report {
            mode,
            reason,
            calls,
            unchanged_trees: unchanged,
            files,
            directories,
        })
    }
}
