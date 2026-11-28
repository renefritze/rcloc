//! A small re-implementation of Perl's Getopt::Long as configured by cloc:
//! long options with `--opt=value`, `--opt value`, single-dash long
//! options, unique-prefix abbreviations, and underscore/hyphen aliases.
//! Also loads cloc's options file (`~/.config/cloc/options.txt`).

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Flag,
    Str,
    OptStr,
    Int,
    OptInt,
    Float,
    List,
}

/// (names, kind).  The first name is the canonical key.
const SPECS: &[(&str, Kind)] = &[
    ("by-file|by_file", Kind::Flag),
    ("by-file-by-lang|by_file_by_lang", Kind::Flag),
    ("categorized", Kind::Str),
    ("counted", Kind::Str),
    ("include-ext|include_ext", Kind::Str),
    ("include-lang|include_lang", Kind::Str),
    ("include-content|include_content", Kind::Str),
    ("exclude-content|exclude_content", Kind::Str),
    ("exclude-lang|exclude_lang", Kind::Str),
    ("exclude-dir|exclude_dir", Kind::Str),
    ("exclude-list-file|exclude_list_file", Kind::Str),
    ("explain", Kind::Str),
    ("extract-with|extract_with", Kind::Str),
    ("found", Kind::Str),
    ("count-and-diff|count_and_diff", Kind::Flag),
    ("diff", Kind::Flag),
    ("diff-alignment|diff_alignment", Kind::Str),
    ("diff-timeout|diff_timeout", Kind::Int),
    ("diff-list-file|diff_list_file", Kind::Str),
    ("diff-list-files|diff_list_files", Kind::Flag),
    ("timeout", Kind::Int),
    ("html", Kind::Flag),
    ("ignored", Kind::Str),
    ("unique", Kind::Str),
    ("quiet", Kind::Flag),
    ("force-lang-def|force_lang_def", Kind::Str),
    ("read-lang-def|read_lang_def", Kind::Str),
    ("show-ext|show_ext", Kind::OptStr),
    ("show-lang|show_lang", Kind::OptStr),
    ("progress-rate|progress_rate", Kind::Int),
    ("print-filter-stages|print_filter_stages", Kind::Flag),
    ("report-file|report_file|out", Kind::Str),
    ("script-lang|script_lang", Kind::List),
    ("sdir", Kind::Str),
    ("skip-uniqueness|skip_uniqueness", Kind::Flag),
    ("strip-code|strip_code", Kind::Str),
    ("strip-comments|strip_comments", Kind::Str),
    ("original-dir|original_dir", Kind::Flag),
    ("sum-reports|sum_reports", Kind::Flag),
    ("hide-rate|hide_rate", Kind::Flag),
    ("processes", Kind::Int),
    ("unicode", Kind::Flag),
    ("no3", Kind::Flag),
    ("3", Kind::Flag),
    ("verbose|v", Kind::OptInt),
    ("vcs|files-from", Kind::Str),
    ("include-submodules", Kind::Flag),
    ("version", Kind::Flag),
    ("write-lang-def|write_lang_def", Kind::Str),
    ("write-lang-def-incl-dup|write_lang_def_incl_dup", Kind::Str),
    ("xml", Kind::Flag),
    ("xsl", Kind::Str),
    ("force-lang|force_lang", Kind::List),
    ("lang-no-ext|lang_no_ext", Kind::Str),
    ("yaml", Kind::Flag),
    ("csv", Kind::Flag),
    ("csv-delimiter|csv_delimiter", Kind::Str),
    ("json", Kind::Flag),
    ("md", Kind::Flag),
    ("fullpath", Kind::Flag),
    ("match-f|match_f", Kind::Str),
    ("not-match-f|not_match_f", Kind::List),
    ("match-d|match_d", Kind::Str),
    ("not-match-d|not_match_d", Kind::List),
    ("list-file|list_file", Kind::Str),
    ("help", Kind::Flag),
    ("skip-win-hidden|skip_win_hidden", Kind::Flag),
    ("read-binary-files|read_binary_files", Kind::Flag),
    ("sql", Kind::Str),
    ("sql-project|sql_project", Kind::Str),
    ("sql-append|sql_append", Kind::Flag),
    ("sql-style|sql_style", Kind::Str),
    ("inline", Kind::Flag),
    ("exclude-ext|exclude_ext", Kind::Str),
    ("ignore-whitespace|ignore_whitespace", Kind::Flag),
    ("ignore-case|ignore_case", Kind::Flag),
    ("ignore-case-ext|ignore_case_ext", Kind::Flag),
    ("ignore-regex|ignore_regex", Kind::List),
    ("follow-links|follow_links", Kind::Flag),
    ("autoconf", Kind::Flag),
    ("sum-one|sum_one", Kind::Flag),
    ("percent", Kind::Flag),
    ("by-percent|by_percent", Kind::Str),
    ("stdin-name|stdin_name", Kind::Str),
    ("windows", Kind::Flag),
    ("unix", Kind::Flag),
    ("show-os|show_os", Kind::Flag),
    ("skip-archive|skip_archive", Kind::Str),
    ("max-file-size|max_file_size", Kind::Float),
    ("use-sloccount|use_sloccount", Kind::Flag),
    ("no-autogen|no_autogen", Kind::Flag),
    ("git", Kind::Flag),
    ("git-diff-rel|git_diff_rel", Kind::Flag),
    ("git-diff-all|git_diff_all", Kind::Flag),
    ("config", Kind::Str),
    ("strip-str-comments|strip_str_comments", Kind::Flag),
    ("file-encoding|file_encoding", Kind::Str),
    ("docstring-as-code|docstring_as_code", Kind::Flag),
    ("stat", Kind::Flag),
    ("summary-cutoff|summary_cutoff", Kind::Str),
    ("skip-leading|skip_leading", Kind::OptStr),
    ("no-recurse|no_recurse", Kind::Flag),
    ("only-count-files|only_count_files", Kind::Flag),
    ("fmt", Kind::Int),
    ("encoding", Kind::Str),
    ("thousands-delimiter|ksep", Kind::Str),
    ("show-errors", Kind::Flag),
    ("total", Kind::Flag),
    // rcloc extensions
    ("tui|interactive", Kind::Flag),
    ("no-vcs|no_vcs", Kind::Flag),
];

#[derive(Clone, Debug)]
pub enum Val {
    Flag,
    Str(String),
    List(Vec<String>),
}

#[derive(Clone, Debug, Default)]
pub struct Args {
    vals: HashMap<&'static str, Val>,
    pub positional: Vec<String>,
}

fn canonical(name: &'static str) -> &'static str {
    name.split('|').next().unwrap()
}

fn lookup(name: &str) -> Result<(&'static str, Kind), String> {
    // exact match first
    for (names, k) in SPECS {
        if names.split('|').any(|n| n == name) {
            return Ok((canonical(names), *k));
        }
    }
    // unique prefix (Getopt::Long auto_abbrev)
    let mut hits: Vec<(&'static str, Kind)> = Vec::new();
    for (names, k) in SPECS {
        if names.split('|').any(|n| n.starts_with(name)) {
            let c = canonical(names);
            if !hits.iter().any(|(h, _)| *h == c) {
                hits.push((c, *k));
            }
        }
    }
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(format!("Unknown option: {}", name)),
        _ => Err(format!(
            "Option {} is ambiguous ({})",
            name,
            hits.iter().map(|(h, _)| *h).collect::<Vec<_>>().join(", ")
        )),
    }
}

impl Args {
    pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Args, String> {
        let mut a = Args::default();
        let argv: Vec<String> = argv.into_iter().collect();
        let mut i = 0;
        let mut only_positional = false;
        while i < argv.len() {
            let arg = &argv[i];
            i += 1;
            if only_positional || arg == "-" || !arg.starts_with('-') || arg.len() < 2 {
                a.positional.push(arg.clone());
                continue;
            }
            if arg == "--" {
                only_positional = true;
                continue;
            }
            let body = arg.trim_start_matches('-');
            let (name, inline_val) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (body, None),
            };
            let (key, kind) = lookup(name)?;
            let next_is_value =
                |i: usize| i < argv.len() && !(argv[i].starts_with('-') && argv[i].len() > 1);
            match kind {
                Kind::Flag => {
                    if inline_val.is_some() {
                        return Err(format!("Option {} does not take an argument", name));
                    }
                    a.vals.insert(key, Val::Flag);
                }
                Kind::Str | Kind::Int | Kind::Float | Kind::List => {
                    let v = match inline_val {
                        Some(v) => v,
                        None => {
                            if i >= argv.len() {
                                return Err(format!("Option {} requires an argument", name));
                            }
                            i += 1;
                            argv[i - 1].clone()
                        }
                    };
                    if kind == Kind::Int && v.parse::<i64>().is_err() {
                        return Err(format!(
                            "Value \"{}\" invalid for option {} (number expected)",
                            v, name
                        ));
                    }
                    if kind == Kind::Float && v.parse::<f64>().is_err() {
                        return Err(format!(
                            "Value \"{}\" invalid for option {} (real number expected)",
                            v, name
                        ));
                    }
                    a.set(key, kind, v);
                }
                Kind::OptStr | Kind::OptInt => {
                    let v = match inline_val {
                        Some(v) => Some(v),
                        None => {
                            let ok = next_is_value(i)
                                && (kind == Kind::OptStr || argv[i].parse::<i64>().is_ok());
                            // an optional string value is only consumed when it
                            // is not an existing path (so `--show-lang src` style
                            // misuse is unlikely); mimic Getopt by consuming
                            // numbers for OptInt and anything for OptStr only
                            // when it does not look like an input path.
                            if ok
                                && (kind == Kind::OptInt
                                    || !std::path::Path::new(&argv[i]).exists())
                            {
                                i += 1;
                                Some(argv[i - 1].clone())
                            } else {
                                None
                            }
                        }
                    };
                    a.vals.insert(key, v.map(Val::Str).unwrap_or(Val::Flag));
                }
            }
        }
        Ok(a)
    }

    fn set(&mut self, key: &'static str, kind: Kind, v: String) {
        if kind == Kind::List {
            match self.vals.get_mut(key) {
                Some(Val::List(l)) => l.push(v),
                _ => {
                    self.vals.insert(key, Val::List(vec![v]));
                }
            }
        } else {
            self.vals.insert(key, Val::Str(v));
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.vals.contains_key(key)
    }
    pub fn flag(&self, key: &str) -> bool {
        self.has(key)
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.vals.get(key) {
            Some(Val::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn list(&self, key: &str) -> Vec<String> {
        match self.vals.get(key) {
            Some(Val::List(l)) => l.clone(),
            _ => Vec::new(),
        }
    }
    pub fn int(&self, key: &str) -> Option<i64> {
        self.str(key).and_then(|s| s.parse().ok())
    }
    pub fn float(&self, key: &str) -> Option<f64> {
        self.str(key).and_then(|s| s.parse().ok())
    }
    pub fn set_flag(&mut self, key: &'static str) {
        self.vals.insert(key, Val::Flag);
    }

    /// Merge options read from a cloc options file.  Options given on the
    /// command line win; list options from the file are only used when the
    /// command line has none.
    pub fn merge_config(&mut self, text: &str) -> Result<(), String> {
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.trim_start_matches('-');
            let (name, val) = match line.find(|c: char| c == '=' || c.is_whitespace()) {
                Some(p) => (&line[..p], Some(line[p + 1..].trim().to_string())),
                None => (line, None),
            };
            let (key, kind) = match lookup(name) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("rcloc: config file: {}", e);
                    continue;
                }
            };
            if key == "config" {
                continue;
            }
            if self.has(key) {
                continue;
            }
            match (kind, val) {
                (Kind::Flag, _) => self.set_flag(key),
                (Kind::OptStr | Kind::OptInt, None) => self.set_flag(key),
                (_, Some(v)) => self.set(key, kind, v),
                (_, None) => return Err(format!("config file: option {} requires a value", name)),
            }
        }
        Ok(())
    }
}

/// Default location of cloc's options file.
pub fn default_config_path() -> Option<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("HOME") {
        return Some(
            std::path::Path::new(&home)
                .join(".config")
                .join("cloc")
                .join("options.txt"),
        );
    }
    if cfg!(windows) {
        if let Some(app) = std::env::var_os("APPDATA") {
            return Some(std::path::Path::new(&app).join("cloc"));
        }
    }
    None
}

pub const BRIEF_USAGE: &str = "\
Usage: rcloc [options] <file(s)/dir(s)/git hash(es)> | <set 1> <set 2> | <report files>

 Count physical lines of source code in the given files (may be
 archives such as compressed tarballs or zip files) and/or recursively
 below the given directories.  If a git, svn or hg checkout is found, only
 files under version control are counted (disable with --no-vcs).

 Run rcloc --help for the full list of options;
 rcloc --tui [dir] opens the interactive source tree browser.
";

pub fn long_usage() -> String {
    format!(
        "{}{}",
        BRIEF_USAGE,
        r#"
 Input Options
   --list-file=<file>        Take the list of file and/or directory names to
                             process from <file>, one per line.
   --vcs=<VCS>               Invoke a system call to <VCS> to obtain a list of
                             files to work on.  <VCS> is 'git', 'svn', 'hg',
                             'auto' or a command such as 'find . -name *.c'.
                             rcloc default: auto-detect per input directory
                             (.git / .svn / .hg markers, searching parents).
   --no-vcs                  Disable VCS auto-detection; walk directories
                             (same as --vcs=none).
   --include-submodules      With git, also count files in submodules.
   --max-file-size=<MB>      Skip files larger than <MB> megabytes (default 100).
   --read-binary-files       Process binary files in addition to text files.
   --skip-uniqueness         Skip the file uniqueness (duplicate) check.
   --stdin-name=<file>       Name to use to determine the language for stdin.

 Processing Options
   --autoconf                Count .in files (as processed by GNU autoconf) of
                             recognized languages.
   --by-file                 Report results for every source file encountered.
   --by-file-by-lang         Report results for every source file encountered
                             in addition to reporting by language.
   --docstring-as-code       Count Python docstrings as code.
   --follow-links            Follow symbolic links to directories.
   --force-lang=<lang>[,<ext>]
                             Process all files that have a <ext> extension
                             with the counter for language <lang>.  Without
                             <ext>, count every file as <lang>.
   --force-lang-def=<file>   Load language processing filters from <file>,
                             then use these filters instead of the built-in
                             filters.
   --ignore-regex=<lang|regex>
                             Ignore lines matching the regex (as code) for
                             the given comma separated languages ('*' = all).
   --inline                  Process inline comments (code-and-comment lines
                             keep their code, comments are stripped).
   --lang-no-ext=<lang>      Count files without extensions using <lang>.
   --no-autogen              Ignore files generated by code-production
                             systems such as GNU autoconf.
   --no-recurse              Count files in the given directories only.
   --only-count-files        Only count files by language.
   --read-lang-def=<file>    Load new language processing filters from <file>
                             and merge them with the built-in ones.
   --script-lang=<lang>,<s>  Process all files that invoke <s> as a #!
                             scripting language with the counter for <lang>.
   --skip-leading=<N[,ext]>  Skip the first <N> lines of each file.
   --strip-str-comments      Replace comment markers embedded in strings.
   --strip-comments=<ext>    Write a copy of each file with comments removed
                             to <file>.<ext>.
   --strip-code=<ext>        Write a copy of each file with code removed.
   --original-dir            With --strip-*, write files next to the originals.
   --processes=<N>           Number of worker threads (0 = sequential).
   --config=<file>           Read options from <file> instead of the default
                             ~/.config/cloc/options.txt.

 Filter Options
   --include-content=<re>    Only count files containing text matching <re>.
   --exclude-content=<re>    Exclude files containing text matching <re>.
   --exclude-dir=<D1>[,D2,]  Exclude the given comma separated directories.
   --exclude-ext=<ext1>[,..] Do not count files having the given extensions.
   --exclude-lang=<L1>[,..]  Exclude the given comma separated languages.
   --exclude-list-file=<f>   Ignore files and/or directories listed in <f>.
   --fullpath                Make --match-f, --not-match-f, --not-match-d
                             regexes apply to the full path.
   --include-ext=<ext1>[,..] Count only languages having the given extensions.
   --include-lang=<L1>[,..]  Count only the given comma separated languages.
   --match-d=<regex>         Only count files in directories matching <regex>.
   --not-match-d=<regex>     Count all files except those in directories
                             matching <regex>.
   --match-f=<regex>         Only count files whose basenames match <regex>.
   --not-match-f=<regex>     Count all files except those whose basenames
                             match <regex>.
   --skip-archive=<regex>    Ignore inputs ending in <regex>.

 Diff Options
   --diff <set1> <set2>      Compute differences in code and comments between
                             two source trees (or two files): same, modified,
                             added and removed lines per language.
   --count-and-diff <s1> <s2>
                             Count each set, then compute the diff.
   --diff-alignment=<file>   Write the file pairs that were compared to <file>.
   --ignore-case             Ignore case changes within lines (with --diff).
   --ignore-whitespace       Ignore whitespace changes (with --diff).

 Special Options
   --tui, --interactive      Browse the source tree interactively (ncdu-like)
                             with per-directory line counts.
   --explain=<lang>          Print the filters used to remove comments for
                             language <lang> and exit.
   --show-ext[=<ext>]        Print information about all (or the given)
                             recognized file extensions and exit.
   --show-lang[=<lang>]      Print information about all (or the given)
                             recognized languages and exit.
   --show-os                 Print the value of the operating system mode.
   --write-lang-def=<file>   Write the language processing filters to <file>.
   --version                 Print the version and exit.
   -v[=<n>], --verbose       Verbose switch.

 Output Options
   --3                       Print third-generation language output.
   --by-percent=<X>          Show blank/comment/code as percentages: c, cm,
                             cb, cmb or t.
   --csv                     Write the results as comma separated values.
   --csv-delimiter=<C>       Use <C> as the delimiter for CSV output.
   --hide-rate               Do not show line and file processing rates.
   --json                    Write the results as JSON.
   --md                      Write the results as Markdown.
   --out=<file>, --report-file=<file>
                             Write the results to <file>.
   --percent                 Same as --by-percent=t.
   --quiet                   Suppress all information messages.
   --sum-one                 Print the SUM line even for one input file.
   --summary-cutoff=X:N      Aggregate languages with less than N (or N%) of X
                             (c=code, cm, cb, cmb) into "Other".
   --total                   Add a column with the sum of blank+comment+code.
   --xml                     Write the results in XML.
   --yaml                    Write the results in YAML.
   --found=<file>            Save names of every file found to <file>.
   --ignored=<file>          Save names of ignored files and the reason.
   --counted=<file>          Save names of processed source files to <file>.
   --unique=<file>           Save names of unique files to <file>.
   --categorized=<file>      Save file sizes, languages and names to <file>.
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Args {
        Args::parse(v.iter().map(|s| s.to_string())).unwrap()
    }

    #[test]
    fn getopt_forms() {
        let a = p(&[
            "--by-file",
            "-exclude-dir=a,b",
            "--force-lang",
            "C,h",
            "--force_lang=Perl,t",
            "src",
            "--json",
        ]);
        assert!(a.flag("by-file"));
        assert_eq!(a.str("exclude-dir"), Some("a,b"));
        assert_eq!(a.list("force-lang"), vec!["C,h", "Perl,t"]);
        assert!(a.flag("json"));
        assert_eq!(a.positional, vec!["src"]);
        let a = p(&["--by-file-by", "--quie", "x"]);
        assert!(a.flag("by-file-by-lang") && a.flag("quiet"));
        assert!(Args::parse(["--in".to_string()]).is_err());
    }

    #[test]
    fn config_merge() {
        let mut a = p(&["--exclude-dir=x"]);
        a.merge_config("# comment\n--exclude-dir=y\nvcs git\n--quiet\n--not-match-f=foo\n")
            .unwrap();
        assert_eq!(a.str("exclude-dir"), Some("x"));
        assert_eq!(a.str("vcs"), Some("git"));
        assert!(a.flag("quiet"));
        assert_eq!(a.list("not-match-f"), vec!["foo"]);
    }
}
