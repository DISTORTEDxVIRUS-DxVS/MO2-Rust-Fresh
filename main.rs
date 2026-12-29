use mo2_scan::{
    cache::{Catalog, Store},
    overlay::Overlay,
    profile, Index, Origin,
};
use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::Instant,
};

const HELP: &str = "MO2 loose-file index (Windows x64, input folders read only)
mo2-index INSTANCE PROFILE GAME_DATA [--threads N] [--runs N] [--refresh NAME]
          [--cache-dir EXISTING_EXTERNAL_DIRECTORY [--rebuild] [--changes]]
          [--archives | --all-archives]  (requires --cache-dir)
          [--find RELATIVE_PATH | --conflicts | --dump]
Priority runs from Data through enabled mods to Overwrite. Last provider wins.
--dump writes sorted TSV to stdout. Summaries and timings go to stderr.";

fn output_overlay(
    index: &Overlay,
    origins: &[Origin],
    mode: &str,
    find: Option<&str>,
    out: &mut impl Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut files = 0;
    let mut conflicts = 0;
    let mut mixed = 0;
    let mut multiple = 0;
    let query = find.map(mo2_scan::key);
    if let Some(name) = &query {
        if index.lookup(name).is_empty() {
            return Err("path absent from combined index".into());
        }
    }
    if !mode.is_empty() {
        writeln!(
            out,
            "kind\tkey\tpriority\torigin\tarchive\tplugin_order\twinner"
        )?;
    }
    for group in index.groups() {
        files += 1;
        let packed = group.partition_point(|e| e.archive().is_some());
        if packed > 1 {
            multiple += 1;
        }
        if packed > 0 && packed < group.len() {
            mixed += 1;
        }
        if group.len() > 1 {
            conflicts += 1;
        }
        if mode.is_empty()
            || (mode == "--conflicts" && group.len() < 2)
            || query
                .as_ref()
                .is_some_and(|q| q.as_str() != group[0].key.as_ref())
        {
            continue;
        }
        for (j, e) in group.iter().enumerate() {
            let id = e.origin(&index.containers);
            let (kind, name, order) = match e.archive() {
                Some(i) => {
                    let a = &index.containers[i];
                    (
                        "archive",
                        a.name(),
                        a.plugin()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "-1".into()),
                    )
                }
                None => ("loose", "", String::new()),
            };
            writeln!(
                out,
                "{kind}\t{}\t{id}\t{}\t{name}\t{order}\t{}",
                e.key,
                origins[id].name,
                u8::from(j + 1 == group.len())
            )?;
        }
    }
    eprintln!("{files} combined paths | {conflicts} conflicting paths | {multiple} archive/archive | {mixed} loose/archive");
    Ok(())
}

fn output_cache(
    index: &Catalog<'_>,
    origins: &[Origin],
    mode: &str,
    find: Option<&str>,
    out: &mut impl Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut dirs, mut providers, mut files, mut conflicts) = (0, 0, 0, 0);
    let dump = matches!(mode, "--dump" | "--conflicts");
    if dump {
        writeln!(
            out,
            "kind\tkey\tpriority\torigin\trelative\tbytes\tfiletime\twinner"
        )?;
    }
    for group in index.groups() {
        let dir = group[0].directory;
        if dir {
            dirs += 1;
        } else {
            files += 1;
            providers += group.len();
            if group.len() > 1 {
                conflicts += 1;
            }
        }
        if dump && (mode == "--dump" || (!dir && group.len() > 1)) {
            let kind = if dir { "D" } else { "F" };
            for (j, r) in group.iter().enumerate() {
                writeln!(
                    out,
                    "{kind}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    r.key,
                    r.origin,
                    origins[r.origin].name,
                    r.relative,
                    r.size,
                    r.modified,
                    u8::from(j + 1 == group.len())
                )?;
            }
        }
    }
    eprintln!("{} origins | {dirs} directories | {providers} file providers | {files} unique files | {conflicts} conflicting paths",origins.len());
    if let Some(query) = find {
        let chain = index.lookup(query);
        if chain.is_empty() {
            return Err("file absent from loose-file index".into());
        }
        for (i, r) in chain.iter().enumerate() {
            let o = &origins[r.origin];
            let role = if i + 1 == chain.len() {
                "winner"
            } else {
                "overridden"
            };
            writeln!(
                out,
                "{role}\t{}\t{}\t{} bytes",
                o.name,
                o.root.join(r.relative.as_ref()).display(),
                r.size
            )?;
        }
    }
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let Some(instance) = args.next() else {
        println!("{HELP}");
        return Ok(());
    };
    if matches!(instance.as_str(), "-h" | "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let profile_name = args.next().ok_or(HELP)?;
    let data = args.next().ok_or(HELP)?;
    let mut workers = 8;
    let mut runs = 1usize;
    let mut refresh = None;
    let mut cache = None;
    let mut reset = false;
    let mut changes = false;
    let mut archives = None;
    let mut mode = String::new();
    let mut find = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--archives" | "--all-archives" if archives.is_none() => {
                archives = Some(arg == "--all-archives")
            }
            "--cache-dir" => cache = Some(args.next().ok_or(HELP)?),
            "--rebuild" => reset = true,
            "--changes" => changes = true,
            "--threads" => workers = args.next().ok_or(HELP)?.parse()?,
            "--runs" => runs = args.next().ok_or(HELP)?.parse()?,
            "--refresh" => refresh = Some(args.next().ok_or(HELP)?),
            "--dump" | "--conflicts" | "--find" if mode.is_empty() => {
                if arg == "--find" {
                    find = Some(args.next().ok_or(HELP)?);
                }
                mode = arg;
            }
            _ => return Err(HELP.into()),
        }
    }
    if !(1..=100).contains(&runs) {
        return Err("runs must be 1..100".into());
    }
    if (reset || changes || archives.is_some()) && cache.is_none() {
        return Err("archive and cache options require --cache-dir".into());
    }
    let instance = std::path::absolute(&instance)?;
    let data = std::path::absolute(&data)?;
    let mut times = Vec::new();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for i in 1..=runs {
        let t = Instant::now();
        let origins = profile(&instance, &profile_name, &data)?;
        if let Some(folder) = &cache {
            let force = refresh
                .as_ref()
                .map(|name: &String| {
                    origins
                        .iter()
                        .position(|o| o.name.eq_ignore_ascii_case(name))
                        .ok_or("unknown origin")
                })
                .transpose()?;
            let mut store = Store::open(Path::new(folder), &instance, &data)?;
            let index = store.update(&origins, workers, force, reset && i == 1)?;
            let combined = archives
                .map(|all| {
                    Overlay::update(
                        &index,
                        &origins,
                        &instance.join("profiles").join(&profile_name),
                        all,
                        reset && i == 1,
                    )
                })
                .transpose()?;
            let elapsed = t.elapsed().as_secs_f64() * 1000.;
            if let Some(a) = &combined {
                eprintln!(
                    "archives: {} reused | {} parsed | {} archived providers | conflicts {}",
                    a.containers.len() - a.parsed.len(),
                    a.parsed.len(),
                    a.entries.iter().filter(|e| e.archive().is_some()).count(),
                    if a.published { "saved" } else { "reused" }
                );
                if a.recovered {
                    eprintln!("invalid archive cache rebuilt");
                }
                if changes {
                    for &id in &a.parsed {
                        eprintln!("parsed: {}", a.containers[id].name());
                    }
                }
            }
            times.push(elapsed);
            eprintln!("cache {i}/{runs} ({workers} workers): {elapsed:.2} ms | {} reused | {} rebuilt | {} removed | {} priority changes | {}",origins.len()-index.rebuilt.len(),index.rebuilt.len(),index.removed.len(),index.reordered.len(),if index.published{"saved"}else{"unchanged"});
            if changes {
                for id in &index.rebuilt {
                    eprintln!("rebuilt: {}", origins[*id].name);
                }
                for path in &index.removed {
                    eprintln!("removed from index: {path}");
                }
                for &(before, after) in &index.reordered {
                    eprintln!("priority {before} -> {after}: {}", origins[after].name);
                }
            }
            if i == runs {
                times.sort_by(f64::total_cmp);
                eprintln!(
                    "median {:.2} ms",
                    (times[(runs - 1) / 2] + times[runs / 2]) / 2.
                );
                if let Some(a) = &combined {
                    output_overlay(a, &origins, &mode, find.as_deref(), &mut out)?;
                } else {
                    output_cache(&index, &origins, &mode, find.as_deref(), &mut out)?;
                }
            }
            if store.recovered {
                eprintln!("invalid or incompatible cache was rebuilt");
            }
            continue;
        }
        let mut index = Index::build(origins.clone(), workers)?;
        let elapsed = t.elapsed().as_secs_f64() * 1000.;
        times.push(elapsed);
        eprintln!("build {i}/{runs} ({workers} workers): {elapsed:.2} ms");
        if let Some(name) = &refresh {
            let id = origins
                .iter()
                .position(|o| o.name.eq_ignore_ascii_case(name))
                .ok_or("unknown origin")?;
            let t = Instant::now();
            index.refresh(id)?;
            eprintln!(
                "refresh {name}: {:.2} ms",
                t.elapsed().as_secs_f64() * 1000.
            );
        }
        if i < runs {
            continue;
        }
        times.sort_by(f64::total_cmp);
        eprintln!("median {:.2} ms | {} origins | {} directories | {} file providers | {} unique files | {} conflicting paths",
            (times[(runs-1)/2]+times[runs/2])/2., origins.len(), index.dirs().len(),
            index.files().values().map(Vec::len).sum::<usize>(), index.files().len(),
            index.files().values().filter(|v| v.len()>1).count());
        if let Some(query) = &find {
            let chain = index
                .lookup(query)
                .ok_or("file absent from loose-file index")?;
            for p in chain {
                let role = if p == chain.last().unwrap() {
                    "winner"
                } else {
                    "overridden"
                };
                let origin = &origins[p.origin];
                writeln!(
                    out,
                    "{role}\t{}\t{}\t{} bytes",
                    origin.name,
                    origin.root.join(&*p.relative).display(),
                    p.size
                )?;
            }
        } else if !mode.is_empty() {
            writeln!(
                out,
                "kind\tkey\tpriority\torigin\trelative\tbytes\tfiletime\twinner"
            )?;
            for (kind, map) in [("D", index.dirs()), ("F", index.files())] {
                if mode == "--conflicts" && kind == "D" {
                    continue;
                }
                let mut rows: Vec<_> = map
                    .iter()
                    .filter(|(_, v)| mode == "--dump" || v.len() > 1)
                    .collect();
                rows.sort_unstable_by(|a, b| a.0.cmp(b.0));
                for (key, chain) in rows {
                    for (j, p) in chain.iter().enumerate() {
                        writeln!(
                            out,
                            "{kind}\t{key}\t{}\t{}\t{}\t{}\t{}\t{}",
                            p.origin,
                            origins[p.origin].name,
                            p.relative,
                            p.size,
                            p.modified,
                            u8::from(j + 1 == chain.len())
                        )?;
                    }
                }
            }
        }
    }
    out.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
