//! `--diff`: compare two sets of files and count same / modified / added /
//! removed lines per language (or per file), following cloc's algorithm.

use crate::engine::{self, EngineOpts, RunResult};
use crate::filters::{FilterOpts, read_lines};
use crate::langs::LangDb;
use crate::report::{ReportOpts, Style, URL, VERSION, perl_num};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

// ---------------------------------------------------------------------------
// Algorithm::Diff (sdiff via traverse_balanced), ported for identical LCS
// choices.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Same(usize, usize),
    Change(usize, usize),
    Del(usize),
    Add(usize),
}

fn replace_next_larger_with(array: &mut Vec<usize>, value: usize, high_in: usize) -> Option<usize> {
    let mut high: isize = if high_in == 0 {
        array.len() as isize - 1
    } else {
        high_in as isize
    };
    if high == -1 || value > *array.last().unwrap() {
        array.push(value);
        return Some((high + 1) as usize);
    }
    let mut low: isize = 0;
    while low <= high {
        let index = (high + low) / 2;
        let found = array[index as usize];
        if value == found {
            return None;
        } else if value > found {
            low = index + 1;
        } else {
            high = index - 1;
        }
    }
    let low = low as usize;
    if low < array.len() {
        array[low] = value;
    } else {
        array.push(value);
    }
    Some(low)
}

fn lcs(a: &[String], b: &[String]) -> Vec<Option<usize>> {
    let mut mv: Vec<Option<usize>> = vec![None; a.len()];
    if a.is_empty() {
        return mv;
    }
    let (mut a_start, mut a_finish) = (0isize, a.len() as isize - 1);
    let (mut b_start, mut b_finish) = (0isize, b.len() as isize - 1);
    while a_start <= a_finish && b_start <= b_finish && a[a_start as usize] == b[b_start as usize] {
        mv[a_start as usize] = Some(b_start as usize);
        a_start += 1;
        b_start += 1;
    }
    while a_start <= a_finish && b_start <= b_finish && a[a_finish as usize] == b[b_finish as usize]
    {
        mv[a_finish as usize] = Some(b_finish as usize);
        a_finish -= 1;
        b_finish -= 1;
    }
    let mut b_matches: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut j = b_start;
    while j <= b_finish {
        // Perl unshifts, so each list is in descending index order
        b_matches
            .entry(b[j as usize].as_str())
            .or_default()
            .insert(0, j as usize);
        j += 1;
    }
    let mut thresh: Vec<usize> = Vec::new();
    let mut links: Vec<Option<usize>> = Vec::new(); // index into arena
    let mut arena: Vec<(Option<usize>, usize, usize)> = Vec::new();
    let mut i = a_start;
    while i <= a_finish {
        if let Some(js) = b_matches.get(a[i as usize].as_str()) {
            let mut k: Option<usize> = Some(0);
            for &j in js {
                match k {
                    Some(kk) if kk != 0 && thresh[kk] > j && thresh[kk - 1] < j => thresh[kk] = j,
                    _ => k = replace_next_larger_with(&mut thresh, j, k.unwrap_or(0)),
                }
                if let Some(kk) = k {
                    let prev = if kk > 0 {
                        links.get(kk - 1).copied().flatten()
                    } else {
                        None
                    };
                    arena.push((prev, i as usize, j));
                    if links.len() <= kk {
                        links.resize(kk + 1, None);
                    }
                    links[kk] = Some(arena.len() - 1);
                }
            }
        }
        i += 1;
    }
    if !thresh.is_empty() {
        let mut link = links.get(thresh.len() - 1).copied().flatten();
        while let Some(l) = link {
            let (prev, ai, bj) = arena[l];
            mv[ai] = Some(bj);
            link = prev;
        }
    }
    mv
}

pub fn sdiff(a: &[String], b: &[String]) -> Vec<Op> {
    let mv = lcs(a, b);
    let mut out = Vec::new();
    let (mut ai, mut bi) = (0usize, 0usize);
    let mut ma: isize = -1;
    loop {
        loop {
            ma += 1;
            if !((ma as usize) < mv.len() && mv[ma as usize].is_none()) {
                break;
            }
        }
        if ma as usize >= mv.len() {
            break;
        }
        let mb = mv[ma as usize].unwrap();
        let ma_u = ma as usize;
        while ai < ma_u || bi < mb {
            if ai < ma_u && bi < mb {
                out.push(Op::Change(ai, bi));
                ai += 1;
                bi += 1;
            } else if ai < ma_u {
                out.push(Op::Del(ai));
                ai += 1;
            } else {
                out.push(Op::Add(bi));
                bi += 1;
            }
        }
        out.push(Op::Same(ai, bi));
        ai += 1;
        bi += 1;
    }
    while ai < a.len() || bi < b.len() {
        if ai < a.len() && bi < b.len() {
            out.push(Op::Change(ai, bi));
            ai += 1;
            bi += 1;
        } else if ai < a.len() {
            out.push(Op::Del(ai));
            ai += 1;
        } else {
            out.push(Op::Add(bi));
            bi += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// counts

pub const STATES: [&str; 4] = ["same", "modified", "added", "removed"];

#[derive(Clone, Debug, Default)]
pub struct Delta {
    /// [same, modified, added, removed]
    pub n_files: [u64; 4],
    pub blank: [u64; 4],
    pub comment: [u64; 4],
    pub code: [u64; 4],
}

const SAME: usize = 0;
const MODIFIED: usize = 1;
const ADDED: usize = 2;
const REMOVED: usize = 3;

impl Delta {
    fn add(&mut self, o: &Delta) {
        for s in 0..4 {
            self.n_files[s] += o.n_files[s];
            self.blank[s] += o.blank[s];
            self.comment[s] += o.comment[s];
            self.code[s] += o.code[s];
        }
    }
    fn code_total(&self) -> u64 {
        self.code.iter().sum()
    }
}

/// array_diff in "comment" mode: split the blank-free lines into code and
/// comment lines by diffing against the comment-free lines.
fn split_code_comments(original: &[String], code: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut c, mut m) = (Vec::new(), Vec::new());
    for op in sdiff(original, code) {
        match op {
            Op::Same(i, _) | Op::Change(i, _) => c.push(original[i].clone()),
            Op::Del(i) => m.push(original[i].clone()),
            Op::Add(_) => m.push(String::new()),
        }
    }
    (c, m)
}

/// array_diff in "revision" mode: [same, modified, added, removed] counts.
fn revision_counts(l: &[String], r: &[String]) -> [u64; 4] {
    let mut out = [0u64; 4];
    for op in sdiff(l, r) {
        match op {
            Op::Same(..) => out[SAME] += 1,
            Op::Change(..) => out[MODIFIED] += 1,
            Op::Add(_) => out[ADDED] += 1,
            Op::Del(_) => out[REMOVED] += 1,
        }
    }
    out
}

fn chomp_all(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l.strip_suffix('\n').unwrap_or(l).to_string())
        .collect()
}

pub struct DiffOpts {
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
}

struct Side {
    res: RunResult,
    lang: HashMap<String, String>,
}

fn prepare_side(files: Vec<String>, db: &LangDb, o: &EngineOpts) -> Side {
    let (res, mut lang) = engine::prepare(files, db, o, None);
    if let Some(inc) = &o.include_lang {
        lang.retain(|_, l| inc.contains(&l.to_lowercase()));
    }
    Side { res, lang }
}

fn count_whole(f: &str, lang: &str, db: &LangDb, o: &EngineOpts) -> Option<crate::filters::Counts> {
    engine::count_one(f, lang, db, o).ok().map(|r| r.counts)
}

fn lang_ok(lang: &str, db: &LangDb, o: &EngineOpts) -> Result<(), String> {
    if o.exclude_lang.contains(&lang.to_lowercase()) {
        return Err(format!("--exclude-lang={}", lang));
    }
    if lang == "(unknown)" {
        return Err("unknown language".into());
    }
    if !db.has_filters(lang) {
        return Err(format!("missing Filters_by_Language{{{}}}", lang));
    }
    Ok(())
}

fn pair_delta(
    fl: &str,
    fr: &str,
    lang_l: &str,
    lang_r: &str,
    db: &LangDb,
    o: &EngineOpts,
    d: &DiffOpts,
) -> Delta {
    let mut delta = Delta::default();
    let dl = std::fs::read(fl).unwrap_or_default();
    let dr = std::fs::read(fr).unwrap_or_default();
    let lines_l = read_lines(&dl);
    let lines_r = read_lines(&dr);
    let same = chomp_all(&lines_l) == chomp_all(&lines_r);
    let fo: &FilterOpts = &o.filter;
    let (cl, cr);
    if same {
        delta.n_files[SAME] += 1;
        cl = count_whole(fl, lang_l, db, o).unwrap_or_default();
        cr = cl;
        delta.blank[SAME] += cl.blank;
        delta.comment[SAME] += cl.comment;
        delta.code[SAME] += cl.code;
    } else {
        delta.n_files[MODIFIED] += 1;
        let pl = db.pipeline(lang_l).unwrap();
        let pr = db.pipeline(lang_r).unwrap();
        let (orig_l, code_l) = pl.blank_free_and_code(lines_l, fo, Path::new(fl));
        let (orig_r, code_r) = pr.blank_free_and_code(lines_r, fo, Path::new(fr));
        let (mut c_l, mut m_l) = split_code_comments(&orig_l, &code_l);
        let (mut c_r, mut m_r) = split_code_comments(&orig_r, &code_r);
        for v in [&mut c_l, &mut c_r, &mut m_l, &mut m_r] {
            for s in v.iter_mut() {
                if d.ignore_whitespace {
                    s.retain(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0B' | '\x0C'));
                }
                if d.ignore_case {
                    *s = s.to_lowercase();
                }
            }
        }
        let empty = Vec::new();
        let ign_l = o.ignore_regex.get(lang_l).unwrap_or(&empty);
        let ign_r = o.ignore_regex.get(lang_r).unwrap_or(&empty);
        c_l.retain(|l| !ign_l.iter().any(|r| r.is_match(l).unwrap_or(false)));
        c_r.retain(|l| !ign_r.iter().any(|r| r.is_match(l).unwrap_or(false)));
        delta.code = revision_counts(&c_l, &c_r);
        delta.comment = revision_counts(&m_l, &m_r);
        cl = count_whole(fl, lang_l, db, o).unwrap_or_default();
        cr = count_whole(fr, lang_r, db, o).unwrap_or_default();
    }
    if cl.blank < cr.blank {
        delta.blank[ADDED] += cr.blank - cl.blank;
    } else {
        delta.blank[REMOVED] += cl.blank - cr.blank;
    }
    delta
}

// ---------------------------------------------------------------------------
// alignment of the two file sets

fn dirname(p: &str) -> String {
    match p.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => p[..i].into(),
        None => ".".into(),
    }
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn leading_dirs(l: &[String], r: &[String]) -> Option<(String, String)> {
    let mut bl: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    let mut br: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for f in l {
        let e = bl.entry(basename(f)).or_insert((0, f));
        e.0 += 1;
        e.1 = f;
    }
    for f in r {
        let e = br.entry(basename(f)).or_insert((0, f));
        e.0 += 1;
        e.1 = f;
    }
    let uniq: Vec<(&str, &str)> = bl
        .iter()
        .filter(|(b, (n, _))| *n == 1 && br.get(*b).map(|x| x.0 == 1).unwrap_or(false))
        .map(|(b, (_, f))| (*f, br[b].1))
        .collect();
    if uniq.is_empty() {
        return None;
    }
    let (mut ld, mut rd): (Option<String>, Option<String>) = (None, None);
    for (fl, fr) in uniq {
        let dl: Vec<&str> = fl.split('/').collect();
        let dr: Vec<&str> = fr.split('/').collect();
        if ld.is_none() {
            ld = Some(dirname(fl));
        }
        if rd.is_none() {
            rd = Some(dirname(fr));
        }
        let n = dl.len().min(dr.len());
        let mut k = 0;
        while k < n && dl[dl.len() - 1 - k] == dr[dr.len() - 1 - k] {
            k += 1;
        }
        let lc = dl[..dl.len() - k].join("/");
        let rc = dr[..dr.len() - k].join("/");
        let (l0, r0) = (ld.take().unwrap(), rd.take().unwrap());
        let mut l1 = if lc.len() < l0.len() { lc } else { l0 };
        let mut r1 = if rc.len() < r0.len() { rc } else { r0 };
        if !l1.is_empty() {
            l1.push('/');
        }
        if !r1.is_empty() {
            r1.push('/');
        }
        ld = Some(l1);
        rd = Some(r1);
    }
    let collapse = |mut s: String| {
        while s.contains("//") {
            s = s.replace("//", "/");
        }
        s
    };
    Some((collapse(ld.unwrap()), collapse(rd.unwrap())))
}

fn remove_leading_dir(files: &[String]) -> Vec<String> {
    if files.len() == 1 {
        let f = &files[0];
        return vec![match f.find('/') {
            Some(i) => f[i + 1..].to_string(),
            None => f.clone(),
        }];
    }
    let dirs: Vec<Vec<&str>> = files
        .iter()
        .map(|f| {
            let mut v: Vec<&str> = f.split('/').collect();
            v.pop();
            v
        })
        .collect();
    let mut common: Vec<&str> = Vec::new();
    let mut depth = 0;
    'outer: while let Some(&first) = dirs[0].get(depth) {
        for d in &dirs[1..] {
            if d.get(depth) != Some(&first) {
                break 'outer;
            }
        }
        common.push(first);
        depth += 1;
    }
    let mut lead = common.join("/");
    lead.push('/');
    files
        .iter()
        .map(|f| f.strip_prefix(&lead).unwrap_or(f).to_string())
        .collect()
}

/// cloc's align_by_pairs: returns (added, removed, pairs).
pub fn align(l: &[String], r: &[String]) -> (Vec<String>, Vec<String>, Vec<(String, String)>) {
    let mut l = l.to_vec();
    let mut r = r.to_vec();
    l.sort();
    r.sort();
    if l.is_empty() && r.is_empty() {
        return (vec![], vec![], vec![]);
    }
    if !l.is_empty() && r.is_empty() {
        return (vec![], l, vec![]);
    }
    if l.is_empty() {
        return (r, vec![], vec![]);
    }
    if l.len() == 1 && r.len() == 1 {
        return (vec![], vec![], vec![(l[0].clone(), r[0].clone())]);
    }
    let (sl, sr) = match leading_dirs(&l, &r) {
        Some((ld, rd)) => (
            l.iter()
                .map(|f| f.strip_prefix(&ld).unwrap_or(f).to_string())
                .collect::<Vec<_>>(),
            r.iter()
                .map(|f| f.strip_prefix(&rd).unwrap_or(f).to_string())
                .collect::<Vec<_>>(),
        ),
        None => (remove_leading_dir(&l), remove_leading_dir(&r)),
    };
    let ml: BTreeMap<String, String> = sl.into_iter().zip(l.iter().cloned()).collect();
    let mr: BTreeMap<String, String> = sr.into_iter().zip(r.iter().cloned()).collect();
    let mut pairs = Vec::new();
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for (k, f) in &ml {
        match mr.get(k) {
            Some(g) => pairs.push((f.clone(), g.clone())),
            None => removed.push(f.clone()),
        }
    }
    for (k, g) in &mr {
        if !ml.contains_key(k) {
            added.push(g.clone());
        }
    }
    (added, removed, pairs)
}

// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct DiffResult {
    pub by_lang: BTreeMap<String, Delta>,
    pub by_file: BTreeMap<String, Delta>,
    pub ignored: BTreeMap<String, String>,
    pub alignment: Vec<String>,
    pub n_unique: [usize; 2],
}

enum Task {
    One(String, String, usize),
    Pair(String, String, String, String),
}

pub fn run(
    files_l: Vec<String>,
    files_r: Vec<String>,
    db: &LangDb,
    o: &EngineOpts,
    d: &DiffOpts,
) -> DiffResult {
    let mut out = DiffResult::default();
    let l = prepare_side(files_l, db, o);
    let r = prepare_side(files_r, db, o);
    out.n_unique = [l.res.n_unique, r.res.n_unique];
    out.ignored.extend(l.res.ignored.clone());
    out.ignored.extend(r.res.ignored.clone());
    let (added, removed, pairs) = align(&l.res.unique, &r.res.unique);
    let ext_ok = |f: &str| match &o.include_ext {
        Some(e) => e.contains(&engine::file_extension(f)),
        None => true,
    };
    let mut tasks: Vec<Task> = Vec::new();
    for f in &added {
        if !ext_ok(f) {
            continue;
        }
        match r.lang.get(f) {
            None => {
                out.ignored
                    .insert(f.clone(), "excluded or unknown language".into());
            }
            Some(lang) => match lang_ok(lang, db, o) {
                Ok(()) => {
                    out.alignment.push(format!("  + {} ; {}", f, lang));
                    tasks.push(Task::One(f.clone(), lang.clone(), ADDED));
                }
                Err(e) => {
                    out.ignored.insert(f.clone(), e);
                }
            },
        }
    }
    for f in &removed {
        if !ext_ok(f) {
            continue;
        }
        match l.lang.get(f) {
            None => {
                out.ignored.insert(f.clone(), "unknown language".into());
            }
            Some(lang) => match lang_ok(lang, db, o) {
                Ok(()) => {
                    out.alignment.push(format!("  - {} ; {}", f, lang));
                    tasks.push(Task::One(f.clone(), lang.clone(), REMOVED));
                }
                Err(e) => {
                    out.ignored.insert(f.clone(), e);
                }
            },
        }
    }
    for (fl, fr) in &pairs {
        let (ll, lr) = match (l.lang.get(fl), r.lang.get(fr)) {
            (Some(a), Some(b)) => (a.clone(), b.clone()),
            (Some(a), None) => (a.clone(), a.clone()),
            (None, Some(b)) => (b.clone(), b.clone()),
            (None, None) => continue,
        };
        if o.include_ext.is_some() && !ext_ok(fl) && !ext_ok(fr) {
            continue;
        }
        if let Err(e) = lang_ok(&ll, db, o).and(lang_ok(&lr, db, o)) {
            out.ignored.insert(fl.clone(), e.clone());
            out.ignored.insert(fr.clone(), e);
            continue;
        }
        tasks.push(Task::Pair(fl.clone(), fr.clone(), ll, lr));
    }
    let results: Vec<(String, String, Delta, Option<String>)> = tasks
        .into_par_iter()
        .map(|t| match t {
            Task::One(f, lang, status) => {
                let c = count_whole(&f, &lang, db, o).unwrap_or_default();
                let mut dl = Delta::default();
                dl.n_files[status] = 1;
                dl.blank[status] = c.blank;
                dl.comment[status] = c.comment;
                dl.code[status] = c.code;
                (f, lang, dl, None)
            }
            Task::Pair(fl, fr, ll, lr) => {
                let dl = pair_delta(&fl, &fr, &ll, &lr, db, o, d);
                let tag = if dl.n_files[SAME] > 0 { "==" } else { "!=" };
                let al = format!("  {} {} | {} ; {}", tag, fl, fr, ll);
                (fl, ll, dl, Some(al))
            }
        })
        .collect();
    for (f, lang, dl, al) in results {
        out.by_lang.entry(lang).or_default().add(&dl);
        out.by_file.entry(f).or_default().add(&dl);
        if let Some(a) = al {
            out.alignment.push(a);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// reports

fn sorted_keys(m: &BTreeMap<String, Delta>) -> Vec<&String> {
    let mut k: Vec<&String> = m.keys().collect();
    k.sort_by(|a, b| {
        m[*b]
            .code_total()
            .cmp(&m[*a].code_total())
            .then_with(|| a.as_bytes().cmp(b.as_bytes()))
    });
    k
}

fn sums(m: &BTreeMap<String, Delta>) -> (Delta, u64, u64) {
    let mut s = Delta::default();
    for d in m.values() {
        s.add(d);
    }
    let files: u64 = s.n_files.iter().sum();
    let lines: u64 = (0..4).map(|i| s.blank[i] + s.comment[i] + s.code[i]).sum();
    (s, files, lines)
}

fn pct_fmt(den: f64, v: u64) -> f64 {
    if den > 0.0 {
        v as f64 / den * 100.0
    } else {
        0.0
    }
}

fn den(method: &str, d: &Delta, s: usize) -> f64 {
    let (c, m, b) = (d.code[s] as f64, d.comment[s] as f64, d.blank[s] as f64);
    match method {
        "c" => c,
        "cm" => c + m,
        "cmb" => c + m + b,
        "cb" => c + b,
        _ => 0.0,
    }
}

pub fn report(
    res: &DiffResult,
    by_file: bool,
    style: Style,
    elapsed: f64,
    o: &ReportOpts,
) -> Vec<String> {
    let m = if by_file { &res.by_file } else { &res.by_lang };
    let elapsed = if elapsed > 0.0 { elapsed } else { 0.5 };
    match style {
        Style::Txt => txt(m, by_file, elapsed, o),
        Style::Csv | Style::Md => csv(m, by_file, style, elapsed, o),
        Style::Json | Style::Yaml => json_yaml(m, by_file, style, elapsed, o),
        Style::Xml => xml(m, by_file, elapsed, o),
    }
}

fn txt(m: &BTreeMap<String, Delta>, by_file: bool, elapsed: f64, o: &ReportOpts) -> Vec<String> {
    let max_len = m.keys().map(|k| k.chars().count()).max().unwrap_or(0);
    let off = max_len.saturating_sub(17);
    let (mut s1, mut s2) = (13usize, 9usize);
    if !o.opt_3 {
        s1 = 19;
        s2 = 14;
    }
    s1 += off;
    let mut hyphen = "-".repeat(79 + off);
    if !o.opt_3 && 68 + off > 79 {
        hyphen = "-".repeat(68 + off);
    }
    let pct = o.by_percent.as_str();
    let first = if by_file { "File" } else { "Language" };
    let mut dl = if !o.opt_3 && by_file {
        format!("{:<w$}", first, w = s1 - 11)
    } else {
        format!("{:<w$} ", first, w = s1)
    };
    if by_file {
        dl.push_str(&format!("{:>w$}", "", w = s2));
    } else {
        dl.push_str(&format!("{:>w$} ", "files", w = s2));
    }
    let p = if pct.is_empty() { "" } else { " %" };
    dl.push_str(&format!(
        "{:>w$} {:>w$} {:>w$}",
        format!("blank{}", p),
        format!("comment{}", p),
        format!("code{}", p),
        w = s2
    ));
    let mut results = vec![dl, hyphen.clone()];
    let indent = s1 - 2;
    let line_for = |d: &Delta, s: usize, sname: &str| -> String {
        let mut line = format!(" {:<w$}", sname, w = indent);
        if by_file {
            line.push_str("   ");
        } else {
            line.push_str(&format!("  {:>w$}", d.n_files[s], w = s2));
        }
        if !pct.is_empty() {
            let dn = den(pct, d, s);
            if d.code[s] > 0 {
                line.push_str(&format!(
                    " {:>14.2} {:>14.2} {:>w$}",
                    pct_fmt(dn, d.blank[s]),
                    pct_fmt(dn, d.comment[s]),
                    perl_num(pct_fmt(dn, d.code[s])),
                    w = s2
                ));
            } else {
                line.push_str(&format!(
                    " {:>14.2} {:>14.2} {:>w$}",
                    0.0,
                    0.0,
                    d.code[s],
                    w = s2
                ));
            }
        } else {
            line.push_str(&format!(
                " {:>w$} {:>w$} {:>w$}",
                d.blank[s],
                d.comment[s],
                d.code[s],
                w = s2
            ));
        }
        line
    };
    for k in sorted_keys(m) {
        results.push(k.clone());
        for (s, sname) in STATES.iter().enumerate() {
            results.push(line_for(&m[k], s, sname));
        }
    }
    results.push(hyphen.clone());
    results.push("SUM:".into());
    let (sum, sum_files, sum_lines) = sums(m);
    let sum_files = if by_file { 4 } else { sum_files };
    for (s, sname) in STATES.iter().enumerate() {
        results.push(line_for(&sum, s, sname));
    }
    let mut header = format!("{} v {}", URL, VERSION);
    if !o.hide_rate {
        header.push_str(&format!(
            "  T={:.2} s ({:.1} files/s, {:.1} lines/s)",
            elapsed,
            sum_files as f64 / elapsed,
            sum_lines as f64 / elapsed
        ));
    }
    let mut out = vec![header, hyphen.clone()];
    out.extend(results);
    out.push(hyphen);
    out
}

#[allow(clippy::needless_range_loop)]
fn csv(
    m: &BTreeMap<String, Delta>,
    by_file: bool,
    style: Style,
    elapsed: f64,
    o: &ReportOpts,
) -> Vec<String> {
    let delim = if style == Style::Md {
        "|".to_string()
    } else {
        o.csv_delimiter.clone().unwrap_or_else(|| ",".into())
    };
    let mut line = if by_file {
        format!("File{} ", delim)
    } else {
        format!("Language{} ", delim)
    };
    for item in ["files", "blank", "comment", "code"] {
        if by_file && item == "files" {
            continue;
        }
        for sym in ["==", "!=", "+", "-"] {
            line.push_str(&format!("{} {}{} ", sym, item, delim));
        }
    }
    let t = if o.hide_rate {
        String::new()
    } else {
        format!("T={} s", perl_num(elapsed))
    };
    let mut results = Vec::new();
    if style == Style::Md {
        results.push(format!("cloc|{} v {} {}", URL, VERSION, t));
        results.push("--- | ---".into());
        results.push(String::new());
        results.push(line);
        let mut ch = vec![":-------".to_string()];
        ch.extend(std::iter::repeat_n("-------:".to_string(), 16));
        results.push(ch.join("|") + "|");
    } else {
        line.push_str(&format!("\"{} v {} {}\"", URL, VERSION, t));
        results.push(line);
    }
    for k in sorted_keys(m) {
        let d = &m[k];
        let mut line = format!("{}{} ", k, delim);
        if !by_file {
            for n in &d.n_files {
                line.push_str(&format!("{}{} ", n, delim));
            }
        }
        for v in [&d.blank, &d.comment, &d.code] {
            for s in 0..4 {
                if !o.by_percent.is_empty() {
                    if d.code[s] > 0 {
                        line.push_str(&format!(
                            "{:.2}{}",
                            v[s] as f64 / d.code[s] as f64 * 100.0,
                            delim
                        ));
                    } else {
                        line.push_str(&format!("0.00{} ", delim));
                    }
                } else {
                    line.push_str(&format!("{}{} ", v[s], delim));
                }
            }
        }
        results.push(line);
    }
    results
}

fn structured_header(style: Style, elapsed: f64, files: u64, lines: u64, o: &ReportOpts) -> String {
    let fr = perl_num(files as f64 / elapsed);
    let lr = perl_num(lines as f64 / elapsed);
    if style == Style::Xml {
        let mut h = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>".to_string();
        if let Some(x) = &o.xsl {
            h.push_str(&format!(
                "\n<?xml-stylesheet type=\"text/xsl\" href=\"{}\"?>",
                x
            ));
        }
        h.push_str(&format!("<diff_results>\n<header>\n  <cloc_url>{}</cloc_url>\n  <cloc_version>{}</cloc_version>\n", URL, VERSION));
        if !o.hide_rate {
            h.push_str(&format!(
                "  <elapsed_seconds>{}</elapsed_seconds>\n",
                perl_num(elapsed)
            ));
        }
        h.push_str(&format!(
            "  <n_files>{}</n_files>\n  <n_lines>{}</n_lines>",
            files, lines
        ));
        if !o.hide_rate {
            h.push_str(&format!("\n  <files_per_second>{}</files_per_second>\n  <lines_per_second>{}</lines_per_second>", fr, lr));
        }
        if let Some(f) = &o.report_file {
            h.push_str(&format!("\n  <report_file>{}</report_file>", f));
        }
        h.push_str("\n</header>");
        h
    } else {
        let (q, ob, cb, start, c) = if style == Style::Json {
            ("\"", "{", "}", "{".to_string(), ",")
        } else {
            ("", "", "", format!("---\n# {}\n", URL), "")
        };
        let mut h = format!("{start}{q}header{q} : {ob}\n");
        h.push_str(&format!("  {q}cloc_url{q}           : {q}{URL}{q}{c}\n"));
        h.push_str(&format!(
            "  {q}cloc_version{q}       : {q}{VERSION}{q}{c}\n"
        ));
        if !o.hide_rate {
            h.push_str(&format!(
                "  {q}elapsed_seconds{q}    : {}{c}\n",
                perl_num(elapsed)
            ));
        }
        h.push_str(&format!("  {q}n_files{q}            : {files}{c}\n"));
        if o.hide_rate {
            h.push_str(&format!("  {q}n_lines{q}            : {lines}"));
        } else {
            h.push_str(&format!("  {q}n_lines{q}            : {lines}{c}\n"));
            h.push_str(&format!("  {q}files_per_second{q}   : {fr}{c}\n"));
            h.push_str(&format!("  {q}lines_per_second{q}   : {lr}"));
        }
        if let Some(f) = &o.report_file {
            h.push_str(&format!("{c}\n  {q}report_file{q}        : {q}{f}{q}"));
        }
        h.push_str(&format!("{cb}{c}"));
        h
    }
}

fn fields(d: &Delta, by_file: bool) -> Vec<(&'static str, &[u64; 4])> {
    let mut v: Vec<(&'static str, &[u64; 4])> = Vec::new();
    if !by_file {
        v.push(("nFiles", &d.n_files));
    }
    v.push(("blank", &d.blank));
    v.push(("comment", &d.comment));
    v.push(("code", &d.code));
    v
}

fn json_yaml(
    m: &BTreeMap<String, Delta>,
    by_file: bool,
    style: Style,
    elapsed: f64,
    o: &ReportOpts,
) -> Vec<String> {
    let (sum, files, lines) = sums(m);
    let mut r = vec![structured_header(style, elapsed, files, lines, o)];
    let order = [ADDED, SAME, MODIFIED, REMOVED];
    let keys = sorted_keys(m);
    if style == Style::Yaml {
        for s in order {
            r.push(format!("{} :", STATES[s]));
            for k in &keys {
                r.push(format!("  '{}' :", k));
                for (name, v) in fields(&m[*k], by_file) {
                    r.push(format!("    {} : {}", name, v[s]));
                }
            }
        }
        r.push("SUM :".into());
        for s in order {
            r.push(format!("  {} :", STATES[s]));
            for (name, v) in fields(&sum, false) {
                r.push(format!("    {} : {}", name, v[s]));
            }
        }
    } else {
        let strip = |r: &mut Vec<String>| {
            if let Some(l) = r.last_mut() {
                if let Some(x) = l.strip_suffix(',') {
                    *l = x.to_string();
                }
            }
        };
        for s in order {
            r.push(format!(" \"{}\" : {{", STATES[s]));
            for k in &keys {
                r.push(format!("  \"{}\" : {{", k.replace('"', "0x2b")));
                for (name, v) in fields(&m[*k], by_file) {
                    r.push(format!("    \"{}\" : {},", name, v[s]));
                }
                strip(&mut r);
                r.push("  },".into());
            }
            strip(&mut r);
            r.push("  },".into());
        }
        r.push("  \"SUM\" : {".into());
        for s in order {
            r.push(format!("  \"{}\" : {{", STATES[s]));
            for (name, v) in fields(&sum, false) {
                r.push(format!("    \"{}\" : {},", name, v[s]));
            }
            strip(&mut r);
            r.push("},".into());
        }
        strip(&mut r);
        r.push("} }".into());
    }
    r
}

fn xml(m: &BTreeMap<String, Delta>, by_file: bool, elapsed: f64, o: &ReportOpts) -> Vec<String> {
    let (sum, files, lines) = sums(m);
    let mut r = vec![structured_header(Style::Xml, elapsed, files, lines, o)];
    let pct = o.by_percent.as_str();
    let vals = |d: &Delta, s: usize| -> String {
        let mut l = String::new();
        for (name, v) in [
            ("blank", &d.blank),
            ("comment", &d.comment),
            ("code", &d.code),
        ] {
            if pct.is_empty() {
                l.push_str(&format!("{}=\"{}\" ", name, v[s]));
            } else if d.code[s] > 0 {
                l.push_str(&format!(
                    "{}=\"{:.2}\" ",
                    name,
                    pct_fmt(den(pct, d, s), v[s])
                ));
            } else {
                l.push_str(&format!("{}=\"0.0\" ", name));
            }
        }
        l
    };
    for (s, sname) in STATES.iter().enumerate() {
        r.push(format!("  <{}>", sname));
        for k in sorted_keys(m) {
            let d = &m[k];
            let mut l = if by_file {
                format!(
                    "    <file name=\"{}\" files_count=\"1\" ",
                    crate::report::xml_metachars(k)
                )
            } else {
                format!(
                    "    <language name=\"{}\" files_count=\"{}\" ",
                    k, d.n_files[s]
                )
            };
            l.push_str(&vals(d, s));
            r.push(l + "/>");
        }
        r.push(format!(
            "    <total sum_files=\"{}\" {}/>",
            sum.n_files[s],
            vals(&sum, s)
        ));
        r.push(format!("  </{}>", sname));
    }
    r.push("</diff_results>".into());
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn sdiff_basic() {
        let a = v(&["a", "b", "c", "d"]);
        let b = v(&["a", "x", "c", "d", "e"]);
        assert_eq!(
            sdiff(&a, &b),
            vec![
                Op::Same(0, 0),
                Op::Change(1, 1),
                Op::Same(2, 2),
                Op::Same(3, 3),
                Op::Add(4)
            ]
        );
        assert_eq!(revision_counts(&a, &b), [3, 1, 1, 0]);
        assert_eq!(revision_counts(&v(&["a", "b"]), &v(&[])), [0, 0, 0, 2]);
        // flag sequences produced by Perl's Algorithm::Diff::sdiff
        let flags = |a: &[&str], b: &[&str]| -> String {
            sdiff(&v(a), &v(b))
                .iter()
                .map(|o| match o {
                    Op::Same(..) => "u",
                    Op::Change(..) => "c",
                    Op::Add(_) => "+",
                    Op::Del(_) => "-",
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            flags(&["x", "a", "b", "a", "y"], &["a", "b", "x", "a"]),
            "- u u + u -"
        );
        assert_eq!(
            flags(&["a", "b", "c", "d"], &["a", "x", "c", "d", "e"]),
            "u c u u +"
        );
        assert_eq!(
            flags(
                &["p", "q", "r", "s", "t", "q", "p"],
                &["q", "p", "s", "r", "t", "p", "q", "r"]
            ),
            "- u c u + u - u + +"
        );
    }

    #[test]
    fn alignment() {
        let l = v(&["old/src/a.c", "old/src/b.c", "old/x.h"]);
        let r = v(&["new/src/a.c", "new/src/c.c", "new/x.h"]);
        let (added, removed, pairs) = align(&l, &r);
        assert_eq!(added, v(&["new/src/c.c"]));
        assert_eq!(removed, v(&["old/src/b.c"]));
        assert_eq!(pairs.len(), 2);
    }
}
