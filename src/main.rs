//! rcloc: a Rust re-implementation of cloc with an interactive tree browser.

// The language heuristics are literal ports of cloc's Perl code, which has
// some branches with identical bodies; keep them for fidelity.
#![allow(clippy::if_same_then_else, clippy::type_complexity)]

mod classify;
mod cli;
mod diff;
mod discover;
mod engine;
mod filters;
mod langs;
mod perlre;
mod regexp_common;
mod report;
mod tree;
mod tui;

use cli::Args;
use discover::{DiscoverOpts, VcsMode};
use engine::EngineOpts;
use langs::LangDb;
use report::{ReportOpts, ReportType, Reporter, Row, Style};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::time::Instant;

fn die(msg: &str) -> ! {
    eprintln!("{}", msg.trim_end());
    std::process::exit(1);
}

fn plural(n: usize) -> (usize, &'static str) {
    (n, if n == 1 { "" } else { "s" })
}

fn csv_set(s: Option<&str>, lc: bool) -> Option<HashSet<String>> {
    s.map(|s| {
        s.split(',')
            .filter(|x| !x.is_empty())
            .map(|x| if lc { x.to_lowercase() } else { x.to_string() })
            .collect()
    })
}

fn write_list(path: Option<&str>, lines: &[String]) {
    if let Some(p) = path {
        let mut s = lines.join("\n");
        if !lines.is_empty() {
            s.push('\n');
        }
        if let Err(e) = std::fs::write(p, s) {
            eprintln!("rcloc: unable to write {}: {}", p, e);
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut a = match Args::parse(argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{}", e);
            die(cli::BRIEF_USAGE);
        }
    };
    // options file
    let cfg = a
        .str("config")
        .map(std::path::PathBuf::from)
        .or_else(cli::default_config_path);
    if let Some(cfg) = cfg {
        if let Ok(text) = std::fs::read_to_string(&cfg) {
            if a.has("verbose") {
                println!("Reading options from {}.", cfg.display());
            }
            if let Err(e) = a.merge_config(&text) {
                die(&e);
            }
        } else if a.has("config") {
            die(&format!("Unable to read config file {}", cfg.display()));
        }
    }
    if a.flag("version") {
        println!("{}", report::VERSION);
        return;
    }
    if a.flag("help") {
        print!("{}", cli::long_usage());
        return;
    }
    if a.flag("show-os") {
        println!(
            "{}",
            if cfg!(windows) && !a.flag("unix") || a.flag("windows") {
                "windows"
            } else {
                "UNIX"
            }
        );
        return;
    }

    // ---- language definitions
    let mut db = LangDb::builtin();
    if let Some(f) = a.str("force-lang-def") {
        let text = std::fs::read_to_string(f)
            .unwrap_or_else(|e| die(&format!("Unable to read {}: {}", f, e)));
        if let Err(e) = db.load_lang_def(&text, false, f) {
            die(&e);
        }
    }
    if let Some(f) = a.str("read-lang-def") {
        let text = std::fs::read_to_string(f)
            .unwrap_or_else(|e| die(&format!("Unable to read {}: {}", f, e)));
        if let Err(e) = db.load_lang_def(&text, true, f) {
            die(&e);
        }
    }
    let mut copts = classify::ClassifyOpts {
        ignore_case_ext: a.flag("ignore-case-ext") || cfg!(windows),
        autoconf: a.flag("autoconf"),
        no_autogen: a.flag("no-autogen"),
        ..Default::default()
    };
    if let Some(l) = a.str("lang-no-ext") {
        match db.canonical(l) {
            Some(c) => copts.lang_no_ext = Some(c),
            None => die(&format!(
                "Unknown language '{}' used with --lang-no-ext option.  The command\n  rcloc --show-lang\nwill print all recognized languages.",
                l
            )),
        }
    }
    let mut all_one_language = None;
    for pair in a.list("force-lang") {
        let (lang, ext) = match pair.split_once(',') {
            Some((l, e)) => (l.to_string(), Some(e.to_string())),
            None => (pair.clone(), None),
        };
        let canon = db.canonical(&lang).unwrap_or_else(|| {
            die(&format!(
                "Unknown language '{}' used with --force-lang option.",
                lang
            ))
        });
        if lang.eq_ignore_ascii_case("smarty") && ext.as_deref() == Some("tpl") {
            copts.force_smarty = true;
        }
        match ext {
            Some(e) => {
                copts.forced_ext.insert(e.clone());
                db.by_extension.insert(e, canon);
            }
            None => all_one_language = Some(canon),
        }
    }
    for pair in a.list("script-lang") {
        let (lang, script) = pair.split_once(',').unwrap_or_else(|| {
            die("The --script-lang option requires a comma separated pair of strings.")
        });
        let canon = db.canonical(lang).unwrap_or_else(|| {
            die(&format!(
                "Unknown language '{}' used with --script-lang option.",
                lang
            ))
        });
        db.by_script.insert(script.to_string(), canon);
    }
    let exts: Vec<String> = db.by_extension.keys().cloned().collect();
    for e in exts {
        db.not_code_extension.remove(&e);
    }
    if let Some(x) = a.str("exclude-ext") {
        for e in x.split(',').filter(|e| !e.is_empty()) {
            db.not_code_extension.insert(if copts.ignore_case_ext {
                e.to_lowercase()
            } else {
                e.to_string()
            });
        }
    }

    // ---- informational early exits
    if a.has("show-ext") {
        let pat = a
            .str("show-ext")
            .filter(|s| !s.is_empty())
            .map(|s| perlre::compile(s, true));
        println!("{:<15} Language", "Extension");
        println!("{:<15} {}", "---------", "-".repeat(20));
        let mut exts: Vec<(&String, &String)> = db.by_extension.iter().collect();
        exts.sort_by(|x, y| {
            x.0.to_lowercase()
                .cmp(&y.0.to_lowercase())
                .then(x.0.cmp(y.0))
        });
        for (e, l) in exts {
            if l.contains("Brain") {
                continue;
            }
            if let Some(Some(r)) = &pat {
                if !r.is_match(e).unwrap_or(false) {
                    continue;
                }
            }
            println!("{:<15} {}", e, l);
        }
        return;
    }
    if a.has("show-lang") {
        let want = a.str("show-lang").filter(|s| !s.is_empty());
        println!("{:<26} Extension(s)", "Language");
        println!("{:<26} {}", "-".repeat(20), "-".repeat(40));
        let mut langs: Vec<&String> = db.langs.keys().collect();
        langs.sort_by_key(|l| l.to_lowercase());
        for l in langs {
            if l.contains("Brain") || l == "(unknown)" {
                continue;
            }
            if let Some(w) = want {
                if !l.eq_ignore_ascii_case(w) {
                    continue;
                }
            }
            let e = db.extensions_of(l);
            if e.is_empty() && want.is_none() {
                continue;
            }
            println!("{:<26} ({})", l, e.join(", "));
        }
        return;
    }
    if let Some(l) = a.str("explain") {
        let canon = db.canonical(l).filter(|c| db.has_filters(c));
        let Some(lang) = canon else {
            eprintln!("Unknown language: {}", l);
            eprintln!("Use --show-lang to list all defined languages.");
            return;
        };
        println!("{}", lang);
        for (f, args) in &db.langs[&lang].filters {
            print!("    filter {}", f);
            for x in args {
                print!("  {}", x);
            }
            println!();
        }
        println!("    extensions: {}", db.extensions_of(&lang).join(", "));
        return;
    }
    if let Some(f) = a.str("write-lang-def").or(a.str("write-lang-def-incl-dup")) {
        if let Err(e) = std::fs::write(f, db.write_lang_def()) {
            die(&format!("Unable to write {}: {}", f, e));
        }
        return;
    }
    for unsupported in [
        "sum-reports",
        "sql",
        "html",
        "git-diff-rel",
        "git-diff-all",
        "use-sloccount",
        "fmt",
    ] {
        if a.has(unsupported) {
            die(&format!("rcloc: --{} is not supported yet", unsupported));
        }
    }

    // ---- inputs
    let tui_mode = a.flag("tui");
    let mut inputs = a.positional.clone();
    if let Some(lf) = a.str("list-file") {
        inputs.extend(discover::read_list_file(lf).unwrap_or_else(|e| die(&e)));
    }
    let vcs = VcsMode::from_opt(a.str("vcs"), a.flag("no-vcs"));
    if inputs.is_empty() {
        if tui_mode || a.has("vcs") {
            inputs.push(".".into());
        } else {
            die(cli::BRIEF_USAGE);
        }
    }
    let report_file = a.str("report-file").map(|s| s.to_string());
    let stdout_tty = std::io::stdout().is_terminal();
    let quiet = a.flag("quiet")
        || ((a.flag("md") || a.flag("json") || !stdout_tty) && report_file.is_none())
        || tui_mode;

    // ---- discovery options
    let mut exclude_dir: HashSet<String> = [
        ".svn",
        ".cvs",
        ".hg",
        ".git",
        ".bzr",
        ".snapshot",
        ".config",
        ".venv",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some(x) = a.str("exclude-dir") {
        for d in x.split(',').filter(|d| !d.is_empty()) {
            if d.contains('/') {
                eprintln!(
                    "rcloc: --exclude-dir='{}' contains a '/'; use --not-match-d or --fullpath --not-match-d for paths",
                    d
                );
            }
            exclude_dir.insert(d.trim_end_matches('/').to_string());
        }
    }
    let rx = |s: &str| discover::user_regex(s).unwrap_or_else(|e| die(&e));
    let dir_rx = |s: &str| {
        let s = match s.strip_suffix('/') {
            Some(b) => format!("{}(/|$)", b),
            None => s.to_string(),
        };
        rx(&s)
    };
    let dopts = DiscoverOpts {
        exclude_dir,
        match_f: a.str("match-f").map(rx),
        not_match_f: a.list("not-match-f").iter().map(|s| rx(s)).collect(),
        match_d: a.str("match-d").map(dir_rx),
        not_match_d: a.list("not-match-d").iter().map(|s| dir_rx(s)).collect(),
        fullpath: a.flag("fullpath"),
        max_file_size_mb: a
            .float("max-file-size")
            .filter(|v| *v > 0.0)
            .unwrap_or(100.0),
        read_binary: a.flag("read-binary-files"),
        follow_links: a.flag("follow-links"),
        no_recurse: a.flag("no-recurse"),
        include_submodules: a.flag("include-submodules"),
        skip_archive: a.str("skip-archive").map(|s| rx(&format!("{}$", s))),
    };

    // ---- engine options
    let mut ignore_regex: HashMap<String, Vec<_>> = HashMap::new();
    for lr in a.list("ignore-regex") {
        let (langs, r) = lr
            .split_once('|')
            .unwrap_or_else(|| die(&format!("Missing '|' character in --ignore-regex '{}'", lr)));
        let re_ = rx(r);
        for l in langs.split(',') {
            if l == "*" {
                for k in db.langs.keys() {
                    ignore_regex.entry(k.clone()).or_default().push(re_.clone());
                }
            } else if db.is_known(l) {
                ignore_regex
                    .entry(l.to_string())
                    .or_default()
                    .push(re_.clone());
            } else {
                die(&format!(
                    "Unknown language '{}' in --ignore-regex '{}'",
                    l, lr
                ));
            }
        }
    }
    let skip_leading = a.has("skip-leading").then(|| {
        let s = a.str("skip-leading").unwrap_or("");
        let mut parts = s.split(',');
        let n = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        (n, parts.map(|s| s.to_string()).collect::<Vec<_>>())
    });
    if a.has("strip-comments") && a.has("strip-code") {
        die("--strip-comments and --strip-code are mutually exclusive");
    }
    let eopts = EngineOpts {
        classify: copts,
        filter: filters::FilterOpts {
            strip_str_comments: a.flag("strip-str-comments"),
            inline: a.flag("inline"),
            docstring_as_code: a.flag("docstring-as-code"),
            no_autogen: a.flag("no-autogen"),
        },
        all_one_language,
        include_lang: csv_set(a.str("include-lang"), true),
        exclude_lang: csv_set(a.str("exclude-lang"), true).unwrap_or_default(),
        include_ext: csv_set(a.str("include-ext"), false),
        ignore_regex,
        skip_uniqueness: a.flag("skip-uniqueness"),
        include_content: a.str("include-content").map(rx),
        exclude_content: a.str("exclude-content").map(rx),
        skip_leading,
        only_count_files: a.flag("only-count-files"),
        strip_comments: a.str("strip-comments").map(|s| s.to_string()),
        strip_code: a.str("strip-code").map(|s| s.to_string()),
        original_dir: a.flag("original-dir"),
        threads: a.int("processes").map(|n| n.max(1) as usize),
    };
    if let Some(n) = eopts.threads {
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build_global();
    }

    if tui_mode {
        if let Err(e) = tui::run(&inputs, &vcs, &dopts, &db, &eopts) {
            die(&format!("rcloc: {}", e));
        }
        return;
    }

    let ctx = Ctx {
        a: &a,
        db: &db,
        vcs: &vcs,
        dopts: &dopts,
        eopts: &eopts,
        quiet,
        stdout_tty,
        report_file,
    };
    if a.flag("diff") || a.flag("count-and-diff") {
        if inputs.len() != 2 {
            die(&format!(
                "--diff requires two arguments; got {}",
                inputs.len()
            ));
        }
        if inputs[0] == inputs[1] {
            die("--diff arguments are identical; nothing done");
        }
        if a.flag("count-and-diff") {
            for inp in &inputs {
                println!("{}::", inp);
                count_mode(&ctx, std::slice::from_ref(inp));
                println!();
            }
            println!("diff {} {}::", inputs[0], inputs[1]);
        }
        diff_mode(&ctx, &inputs);
        return;
    }
    count_mode(&ctx, &inputs);
}

struct Ctx<'a> {
    a: &'a Args,
    db: &'a LangDb,
    vcs: &'a VcsMode,
    dopts: &'a DiscoverOpts,
    eopts: &'a EngineOpts,
    quiet: bool,
    stdout_tty: bool,
    report_file: Option<String>,
}

fn output_styles(a: &Args) -> Vec<Style> {
    let mut styles: Vec<Style> = Vec::new();
    for (flag, st) in [
        ("csv", Style::Csv),
        ("json", Style::Json),
        ("md", Style::Md),
        ("xml", Style::Xml),
        ("yaml", Style::Yaml),
    ] {
        if a.flag(flag)
            || (flag == "csv" && a.has("csv-delimiter"))
            || (flag == "xml" && a.has("xsl"))
        {
            styles.push(st);
        }
    }
    if styles.is_empty() {
        styles.push(Style::Txt);
    }
    styles
}

fn report_opts(a: &Args, report_file: &Option<String>) -> ReportOpts {
    let by_pct = if a.flag("percent") {
        "t".to_string()
    } else {
        a.str("by-percent").unwrap_or("").to_lowercase()
    };
    if !by_pct.is_empty() && !["c", "cm", "cb", "cmb", "t"].contains(&by_pct.as_str()) {
        die("--by-percent must be either 'c', 'cm', 'cb', 'cmb', or 't'");
    }
    ReportOpts {
        opt_3: a.flag("3"),
        by_percent: by_pct,
        total: a.flag("total"),
        hide_rate: a.flag("hide-rate"),
        sum_one: a.flag("sum-one"),
        by_file_by_lang: a.flag("by-file-by-lang"),
        csv_delimiter: a.str("csv-delimiter").map(|s| s.to_string()),
        report_file: report_file.clone(),
        xsl: a.str("xsl").map(|s| {
            if s == "1" {
                "cloc.xsl".to_string()
            } else {
                s.to_string()
            }
        }),
    }
}

fn emit(ctx: &Ctx, style: Style, n_styles: usize, out: &[String]) {
    match &ctx.report_file {
        Some(f) => {
            let mut name = f.clone();
            if n_styles > 1 && !f.ends_with(&format!(".{}", style.ext())) {
                name = format!("{}.{}", f, style.ext());
            }
            write_list(Some(&name), out);
            if !ctx.quiet {
                println!("Wrote {}", name);
            }
        }
        None => {
            let mut so = std::io::stdout().lock();
            if !ctx.quiet {
                let _ = writeln!(so);
            }
            let _ = writeln!(so, "{}", out.join("\n"));
        }
    }
}

fn diff_mode(ctx: &Ctx, inputs: &[String]) {
    let a = ctx.a;
    let start = Instant::now();
    let fl = discover::discover(&inputs[..1], ctx.vcs, ctx.dopts);
    let fr = discover::discover(&inputs[1..], ctx.vcs, ctx.dopts);
    if !ctx.quiet {
        let (n, s) = plural(fl.files.len() + fr.files.len());
        println!("{:8} text file{}.", n, s);
    }
    let dopts = diff::DiffOpts {
        ignore_whitespace: a.flag("ignore-whitespace"),
        ignore_case: a.flag("ignore-case"),
    };
    let res = diff::run(fl.files, fr.files, ctx.db, ctx.eopts, &dopts);
    let mut ignored = fl.ignored;
    ignored.extend(fr.ignored);
    ignored.extend(res.ignored.clone());
    if !ctx.quiet {
        let (n, s) = plural(ignored.len());
        println!("{:8} file{} ignored.", n, s);
    }
    if let Some(p) = a.str("ignored") {
        let sep = a.str("csv-delimiter").unwrap_or(": ");
        let lines: Vec<String> = ignored
            .iter()
            .map(|(f, w)| format!("{}{} {}", f, sep, w))
            .collect();
        write_list(Some(p), &lines);
    }
    if let Some(p) = a.str("diff-alignment") {
        let mut lines = res.alignment.clone();
        lines.sort();
        write_list(Some(p), &lines);
    }
    let elapsed = start.elapsed().as_secs_f64();
    let ropts = report_opts(a, &ctx.report_file);
    let by_file = a.flag("by-file") || a.flag("by-file-by-lang");
    let styles = output_styles(a);
    let n = styles.len();
    for st in styles {
        let out = diff::report(&res, by_file, st, elapsed, &ropts);
        emit(ctx, st, n, &out);
    }
}

fn count_mode(ctx: &Ctx, inputs: &[String]) {
    let a = ctx.a;
    let (db, vcs, dopts, eopts, quiet, stdout_tty) = (
        ctx.db,
        ctx.vcs,
        ctx.dopts,
        ctx.eopts,
        ctx.quiet,
        ctx.stdout_tty,
    );
    let report_file = &ctx.report_file;
    let start = Instant::now();
    let mut found = discover::discover(inputs, vcs, dopts);
    if let Some(ex) = a.str("exclude-list-file") {
        let list = discover::read_list_file(ex).unwrap_or_else(|e| die(&e));
        let norm = |s: &str| s.trim_start_matches("./").trim_end_matches('/').to_string();
        let ex: Vec<String> = list.iter().map(|s| norm(s)).collect();
        let mut keep = Vec::new();
        for f in std::mem::take(&mut found.files) {
            let nf = norm(&f);
            if let Some(e) = ex
                .iter()
                .find(|e| nf == **e || nf.starts_with(&format!("{}/", e)))
            {
                found
                    .ignored
                    .insert(f, format!("--exclude-list-file={}", e));
            } else {
                keep.push(f);
            }
        }
        found.files = keep;
    }
    if a.int("verbose")
        .unwrap_or(if a.has("verbose") { 1 } else { 0 })
        > 0
    {
        for (d, how) in &found.vcs_used {
            eprintln!("rcloc: {} -> file list from {}", d, how);
        }
    }
    if !quiet {
        let (n, s) = plural(found.files.len());
        println!("{:8} text file{}.", n, s);
    }
    write_list(a.str("found"), &found.files);
    let progress = |phase: &str, d: usize, t: usize| {
        print!("{} {}/{} files\r", phase, d, t);
        let _ = std::io::stdout().flush();
    };
    let pr: Option<engine::Progress> = if !quiet && stdout_tty {
        Some(&progress)
    } else {
        None
    };
    let res = engine::run(std::mem::take(&mut found.files), db, eopts, pr);
    if !quiet {
        let (n, s) = plural(res.n_unique);
        println!("{:8} unique file{}.                              ", n, s);
    }
    write_list(a.str("unique"), &res.unique);
    let mut ignored = found.ignored;
    ignored.extend(res.ignored.clone());
    if let Some(p) = a.str("ignored") {
        let sep = a.str("csv-delimiter").unwrap_or(": ");
        let lines: Vec<String> = ignored
            .iter()
            .map(|(f, w)| format!("{}{} {}", f, sep, w))
            .collect();
        write_list(Some(p), &lines);
    }
    let mut counted: Vec<String> = res.files.iter().map(|f| f.path.clone()).collect();
    counted.sort();
    write_list(a.str("counted"), &counted);
    if let Some(p) = a.str("categorized") {
        let sep = a.str("csv-delimiter").unwrap_or(",");
        let lines: Vec<String> = res
            .categorized
            .iter()
            .map(|(s, l, f)| format!("{}{sep}{}{sep}{}", s, l, f, sep = sep))
            .collect();
        write_list(Some(p), &lines);
    }
    let elapsed = start.elapsed().as_secs_f64();
    if !quiet {
        let (n, s) = plural(ignored.len());
        println!("{:8} file{} ignored.", n, s);
    }
    let errors: Vec<String> = found
        .errors
        .iter()
        .chain(res.errors.iter())
        .cloned()
        .collect();
    if !errors.is_empty() && (!quiet || a.flag("show-errors")) {
        for e in &errors {
            eprintln!("{}", e);
        }
    }

    // ---- reports
    let styles = output_styles(a);
    if res.by_lang.is_empty() {
        let line = if a.flag("json") {
            Some("{}")
        } else if a.flag("xml") {
            Some("<?xml version=\"1.0\" encoding=\"UTF-8\"?><results/>")
        } else {
            None
        };
        if let Some(l) = line {
            match &report_file {
                Some(f) => write_list(Some(f), &[l.to_string()]),
                None => println!("{}", l),
            }
        }
        return;
    }
    let by_file_by_lang = a.flag("by-file-by-lang");
    let by_file = a.flag("by-file") || by_file_by_lang;
    let ropts = report_opts(a, report_file);
    let file_rows: Vec<Row> = res
        .files
        .iter()
        .map(|f| Row {
            name: f.path.clone(),
            n_files: 1,
            counts: f.counts,
            lang: Some(f.lang.clone()),
            scale: db.scale_of(&f.lang),
        })
        .collect();
    let mut lang_rows: Vec<Row> = res
        .by_lang
        .iter()
        .map(|(l, t)| Row {
            name: l.clone(),
            n_files: t.n_files,
            counts: t.counts,
            lang: None,
            scale: db.scale_of(l),
        })
        .collect();
    if let Some(c) = a.str("summary-cutoff") {
        lang_rows = report::apply_cutoff(c, lang_rows).unwrap_or_else(|e| die(&e));
    }
    let n_styles = styles.len();
    for st in styles {
        let mut rep = Reporter::default();
        let mut out: Vec<String> = Vec::new();
        if by_file_by_lang {
            out.extend(rep.generate(elapsed, ReportType::ByFile, &file_rows, st, &ropts));
            out.extend(rep.generate(elapsed, ReportType::ByLanguage, &lang_rows, st, &ropts));
        } else if by_file {
            out.extend(rep.generate(elapsed, ReportType::ByFile, &file_rows, st, &ropts));
        } else {
            out.extend(rep.generate(elapsed, ReportType::ByLanguage, &lang_rows, st, &ropts));
        }
        emit(ctx, st, n_styles, &out);
    }
}
