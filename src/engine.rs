//! Classification, duplicate removal and counting of discovered files.

use crate::classify::{self, ClassifyOpts};
use crate::filters::{Counts, FilterOpts, read_lines};
use crate::langs::LangDb;
use fancy_regex::Regex;
use md5::{Digest, Md5};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

#[derive(Default)]
pub struct EngineOpts {
    pub classify: ClassifyOpts,
    pub filter: FilterOpts,
    pub all_one_language: Option<String>,
    pub include_lang: Option<HashSet<String>>,
    pub exclude_lang: HashSet<String>,
    pub include_ext: Option<HashSet<String>>,
    pub ignore_regex: HashMap<String, Vec<Arc<Regex>>>,
    pub skip_uniqueness: bool,
    pub include_content: Option<Arc<Regex>>,
    pub exclude_content: Option<Arc<Regex>>,
    pub skip_leading: Option<(usize, Vec<String>)>,
    pub only_count_files: bool,
    pub strip_comments: Option<String>,
    pub strip_code: Option<String>,
    pub original_dir: bool,
    pub threads: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct FileResult {
    pub path: String,
    pub lang: String,
    pub counts: Counts,
}

#[derive(Clone, Debug, Default)]
pub struct LangTotals {
    pub n_files: u64,
    pub counts: Counts,
}

#[derive(Default)]
pub struct RunResult {
    pub files: Vec<FileResult>,
    pub by_lang: BTreeMap<String, LangTotals>,
    pub ignored: BTreeMap<String, String>,
    pub errors: Vec<String>,
    pub n_unique: usize,
    pub categorized: Vec<(u64, String, String)>,
    pub unique: Vec<String>,
}

pub fn file_extension(f: &str) -> String {
    let base = f.rsplit('/').next().unwrap_or(f);
    match base.rfind('.') {
        Some(i)
            if base[i + 1..]
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_')
                && i + 1 < base.len() =>
        {
            base[i + 1..].to_string()
        }
        _ => String::new(),
    }
}

fn md5_of(path: &str) -> Option<[u8; 16]> {
    let data = std::fs::read(path).ok()?;
    let mut h = Md5::new();
    h.update(&data);
    Some(h.finalize().into())
}

/// A progress callback: (phase, done, total).
pub type Progress<'a> = &'a (dyn Fn(&str, usize, usize) + Sync);

/// Classification, duplicate removal and content filters.  Returns the
/// partially filled result (ignored files, unique files) and the language
/// of every unique file.
pub fn prepare(
    files: Vec<String>,
    db: &LangDb,
    o: &EngineOpts,
    progress: Option<Progress>,
) -> (RunResult, HashMap<String, String>) {
    let mut res = RunResult::default();
    let total = files.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let tick = |phase: &str| {
        if let Some(p) = progress {
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if d % 64 == 0 || d == total {
                p(phase, d, total);
            }
        }
    };
    // classify
    let classified: Vec<(String, u64, Result<String, String>)> = files
        .into_par_iter()
        .map(|f| {
            let size = std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0);
            let lang = match &o.all_one_language {
                Some(l) => Ok(l.clone()),
                None => classify::classify(Path::new(&f), db, &o.classify),
            };
            tick("classifying");
            (f, size, lang)
        })
        .collect();
    let mut language: HashMap<String, String> = HashMap::new();
    let mut by_size: BTreeMap<u64, Vec<String>> = BTreeMap::new();
    for (f, size, lang) in classified {
        match lang {
            Ok(l) => {
                res.categorized.push((size, l.clone(), f.clone()));
                language.insert(f.clone(), l);
                by_size.entry(size).or_default().push(f);
            }
            Err(why) => {
                res.ignored.insert(f, why);
            }
        }
    }
    // uniqueness
    let mut unique: Vec<String> = Vec::new();
    if o.skip_uniqueness {
        unique = by_size.into_values().flatten().collect();
    } else {
        let groups: Vec<Vec<String>> = by_size.into_values().collect();
        let picked: Vec<(Vec<String>, Vec<(String, String)>)> = groups
            .into_par_iter()
            .map(|mut g| {
                if g.len() == 1 {
                    return (g, vec![]);
                }
                g.sort();
                let mut by_hash: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for f in g {
                    let key = match md5_of(&f) {
                        Some(h) => h.iter().map(|b| format!("{:02x}", b)).collect(),
                        None => f.clone(),
                    };
                    by_hash.entry(key).or_default().push(f);
                }
                let mut keep = Vec::new();
                let mut dups = Vec::new();
                for (_, set) in by_hash {
                    // cloc keeps the last file of the (sorted) set whose
                    // language is known - all of them are, here.
                    let best = set.len() - 1;
                    for (i, f) in set.iter().enumerate() {
                        if i != best {
                            dups.push((f.clone(), format!("duplicate of {}", set[best])));
                        }
                    }
                    keep.push(set[best].clone());
                }
                (keep, dups)
            })
            .collect();
        for (k, d) in picked {
            unique.extend(k);
            for (f, why) in d {
                res.ignored.insert(f, why);
            }
        }
    }
    // content filters
    if let Some(r) = o.exclude_content.as_ref().or(o.include_content.as_ref()) {
        let exclude = o.exclude_content.is_some();
        let keep: Vec<(String, bool)> = unique
            .into_par_iter()
            .map(|f| {
                let text =
                    String::from_utf8_lossy(&std::fs::read(&f).unwrap_or_default()).into_owned();
                let hit = text.lines().any(|l| r.is_match(l).unwrap_or(false));
                (f, hit != exclude)
            })
            .collect();
        unique = Vec::new();
        for (f, k) in keep {
            if k {
                unique.push(f);
            } else if exclude {
                res.ignored
                    .insert(f, format!("--exclude-content={}", r.as_str()));
            } else {
                res.ignored
                    .insert(f, format!("--include-content={}", r.as_str()));
            }
        }
    }
    unique.sort();
    res.n_unique = unique.len();
    res.unique = unique;
    (res, language)
}

pub fn run(
    files: Vec<String>,
    db: &LangDb,
    o: &EngineOpts,
    progress: Option<Progress>,
) -> RunResult {
    let (mut res, language) = prepare(files, db, o, progress);
    let unique = res.unique.clone();
    let total = unique.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let tick = |phase: &str| {
        if let Some(p) = progress {
            let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if d % 64 == 0 || d == total {
                p(phase, d, total);
            }
        }
    };
    let counted: Vec<Result<FileResult, (String, String)>> = unique
        .into_par_iter()
        .map(|f| {
            let r = count_one(&f, &language[&f], db, o);
            tick("counting");
            r
        })
        .collect();
    for c in counted {
        match c {
            Ok(fr) => {
                let t = res.by_lang.entry(fr.lang.clone()).or_default();
                t.n_files += 1;
                t.counts.add(&fr.counts);
                res.files.push(fr);
            }
            Err((f, why)) => {
                res.ignored.insert(f, why);
            }
        }
    }
    res
}

pub fn count_one(
    f: &str,
    lang: &str,
    db: &LangDb,
    o: &EngineOpts,
) -> Result<FileResult, (String, String)> {
    let ign = |why: String| Err((f.to_string(), why));
    if let Some(exts) = &o.include_ext {
        if !exts.contains(&file_extension(f)) {
            return ign(format!(
                "not in --include-ext={}",
                exts.iter().cloned().collect::<Vec<_>>().join(",")
            ));
        }
    }
    if let Some(l) = &o.include_lang {
        if !l.contains(&lang.to_lowercase()) {
            return ign("not in --include-lang".into());
        }
    }
    if o.exclude_lang.contains(&lang.to_lowercase()) {
        return ign(format!("--exclude-lang={}", lang));
    }
    if !db.has_filters(lang) {
        if lang == "(unknown)" {
            return ign("language unknown (#1)".into());
        }
        return ign(format!("missing Filters_by_Language{{{}}}", lang));
    }
    if o.only_count_files {
        return Ok(FileResult {
            path: f.to_string(),
            lang: lang.to_string(),
            counts: Counts::default(),
        });
    }
    let data = match std::fs::read(f) {
        Ok(d) => d,
        Err(_) => return ign("cannot read".into()),
    };
    let pipe = db.pipeline(lang).unwrap();
    let lines = read_lines(&data);
    let skip = match &o.skip_leading {
        Some((n, exts)) if exts.is_empty() || exts.contains(&file_extension(f)) => *n,
        _ => 0,
    };
    let empty = Vec::new();
    let ignore = o.ignore_regex.get(lang).unwrap_or(&empty);
    let (counts, code) = pipe.count(lines.clone(), &o.filter, Path::new(f), ignore, skip);
    if let Some(ext) = &o.strip_comments {
        let out = strip_target(f, ext, o.original_dir);
        let mut s = code.join("\n");
        s.push('\n');
        let _ = std::fs::write(out, s);
    }
    if let Some(ext) = &o.strip_code {
        let out = strip_target(f, ext, o.original_dir);
        let code_set: HashSet<&str> = code.iter().map(|s| s.as_str()).collect();
        let mut s = String::new();
        for l in &lines {
            let b = l.trim_end_matches('\n');
            if !crate::perlre::is_blank(b) && !code_set.contains(b) {
                s.push_str(b);
                s.push('\n');
            }
        }
        let _ = std::fs::write(out, s);
    }
    Ok(FileResult {
        path: f.to_string(),
        lang: lang.to_string(),
        counts,
    })
}

fn strip_target(f: &str, ext: &str, original_dir: bool) -> String {
    if original_dir {
        format!("{}.{}", f, ext)
    } else {
        format!("{}.{}", f.rsplit('/').next().unwrap_or(f), ext)
    }
}
