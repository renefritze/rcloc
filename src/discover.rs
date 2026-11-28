//! Finding the files to count: directory walking, VCS listing (with
//! automatic detection of git/svn/hg checkouts), and cloc's file filters.

use crate::perlre;
use fancy_regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum VcsMode {
    /// rcloc default: detect a checkout per input directory
    Auto,
    None,
    Git,
    Svn,
    Hg,
    /// arbitrary command printing one file per line
    Command(String),
}

impl VcsMode {
    pub fn from_opt(s: Option<&str>, no_vcs: bool) -> VcsMode {
        if no_vcs {
            return VcsMode::None;
        }
        match s {
            None | Some("auto") => VcsMode::Auto,
            Some("none") | Some("no") | Some("off") | Some("0") => VcsMode::None,
            Some("git") => VcsMode::Git,
            Some("svn") => VcsMode::Svn,
            Some("hg") => VcsMode::Hg,
            Some(cmd) => VcsMode::Command(cmd.to_string()),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiscoverOpts {
    pub exclude_dir: HashSet<String>,
    pub match_f: Option<Arc<Regex>>,
    pub not_match_f: Vec<Arc<Regex>>,
    pub match_d: Option<Arc<Regex>>,
    pub not_match_d: Vec<Arc<Regex>>,
    pub fullpath: bool,
    pub max_file_size_mb: f64,
    pub read_binary: bool,
    pub follow_links: bool,
    pub no_recurse: bool,
    pub include_submodules: bool,
    pub skip_archive: Option<Arc<Regex>>,
}

/// Files found plus the reasons other entries were skipped.
#[derive(Debug, Default)]
pub struct Found {
    pub files: Vec<String>,
    pub ignored: BTreeMap<String, String>,
    pub errors: Vec<String>,
    /// which VCS (if any) was used per input, for informational messages
    pub vcs_used: Vec<(String, &'static str)>,
}

/// Perl's `-B` test: NUL bytes or too many "odd" characters in the first
/// block, unless the block is valid UTF-8.
pub fn is_binary(path: &Path) -> bool {
    use std::io::Read;
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut buf = [0u8; 512];
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => break,
        }
    }
    is_binary_bytes(&buf[..n])
}

pub fn is_binary_bytes(b: &[u8]) -> bool {
    if b.is_empty() {
        return false;
    }
    if b.contains(&0) {
        return true;
    }
    match std::str::from_utf8(b) {
        Ok(_) => return false,
        Err(e) => {
            // an incomplete multi-byte character cut off at the block end
            if e.error_len().is_none() && e.valid_up_to() + 4 > b.len() {
                return false;
            }
        }
    }
    let odd = b
        .iter()
        .filter(|&&c| c >= 128 || (c < 32 && !matches!(c, b'\n' | b'\r' | 8 | b'\t' | 12 | 27)))
        .count();
    odd * 3 > b.len()
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{}{}", dir, name)
    } else {
        format!("{}/{}", dir, name)
    }
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn dirname(p: &str) -> &str {
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => &p[..i],
        None => ".",
    }
}

fn find_vcs_root(dir: &Path) -> Option<(PathBuf, &'static str)> {
    let abs = std::fs::canonicalize(dir).ok()?;
    let mut cur: Option<&Path> = Some(&abs);
    while let Some(d) = cur {
        if d.join(".git").exists() {
            return Some((d.to_path_buf(), "git"));
        }
        if d.join(".hg").is_dir() {
            return Some((d.to_path_buf(), "hg"));
        }
        if d.join(".svn").is_dir() {
            return Some((d.to_path_buf(), "svn"));
        }
        cur = d.parent();
    }
    None
}

fn run_lines(cmd: &mut Command, nul: bool) -> Option<Vec<String>> {
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let sep = if nul { '\0' } else { '\n' };
    Some(
        s.split(sep)
            .filter(|l| !l.is_empty())
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect(),
    )
}

fn vcs_list(kind: &str, dir: &str, include_submodules: bool) -> Option<Vec<String>> {
    match kind {
        "git" => {
            let mut c = Command::new("git");
            c.args([
                "-c",
                "safe.directory=*",
                "-c",
                "core.quotepath=off",
                "ls-files",
                "-z",
            ]);
            if include_submodules {
                c.arg("--recurse-submodules");
            }
            c.current_dir(dir);
            run_lines(&mut c, true)
        }
        "svn" => run_lines(
            Command::new("svn").args(["list", "-R"]).current_dir(dir),
            false,
        ),
        "hg" => run_lines(Command::new("hg").args(["files"]).current_dir(dir), false),
        _ => None,
    }
}

fn shell_lines(cmd: &str, dir: &str) -> Option<Vec<String>> {
    let mut c = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", cmd]);
        c
    };
    c.current_dir(dir);
    run_lines(&mut c, false)
}

/// Gitignore-aware walk used when a git checkout is detected but the git
/// executable is unavailable.
fn ignore_walk(dir: &str, o: &DiscoverOpts) -> Vec<String> {
    let mut out = Vec::new();
    let w = ignore::WalkBuilder::new(dir)
        .hidden(false)
        .follow_links(o.follow_links)
        .git_global(false)
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    for e in w.flatten() {
        if e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let rel = e.path().strip_prefix(dir).unwrap_or(e.path());
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    out
}

struct Walker<'a> {
    o: &'a DiscoverOpts,
    found: &'a mut Found,
    visited: HashSet<PathBuf>,
}

impl Walker<'_> {
    fn dir_excluded(&self, name: &str) -> bool {
        self.o.exclude_dir.contains(name)
    }

    fn walk(&mut self, dir: &str) {
        if self.o.follow_links {
            if let Ok(c) = std::fs::canonicalize(dir) {
                if !self.visited.insert(c) {
                    return;
                }
            }
        }
        let mut entries: Vec<(String, bool)> = Vec::new();
        let rd = match std::fs::read_dir(dir) {
            Ok(r) => r,
            Err(_) => {
                self.found.errors.push(format!("Unable to read:  {}", dir));
                return;
            }
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ft = match e.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            let full = join(dir, &name);
            let is_dir = if ft.is_symlink() {
                if !self.o.follow_links {
                    // File::Find without follow does not descend symlinked dirs
                    let meta = std::fs::metadata(&full);
                    match meta {
                        Ok(m) if m.is_dir() => continue,
                        Ok(_) => false,
                        Err(_) => continue,
                    }
                } else {
                    std::fs::metadata(&full)
                        .map(|m| m.is_dir())
                        .unwrap_or(false)
                }
            } else {
                ft.is_dir()
            };
            entries.push((name, is_dir));
        }
        entries.sort();
        for (name, is_dir) in entries {
            let full = join(dir, &name);
            if self.dir_excluded(&name) {
                self.found
                    .ignored
                    .insert(full, format!("--exclude-dir={}", name));
                continue;
            }
            if is_dir {
                if !self.o.not_match_d.is_empty() && self.o.fullpath {
                    if let Some(r) = self
                        .o
                        .not_match_d
                        .iter()
                        .find(|r| r.is_match(&full).unwrap_or(false))
                    {
                        self.found
                            .ignored
                            .insert(full, format!("--not-match-d={}", r.as_str()));
                        continue;
                    }
                }
                self.walk(&full);
                continue;
            }
            self.consider_file(full);
        }
    }

    /// cloc's `files()` filter for one candidate file.
    fn consider_file(&mut self, full: String) {
        let name = basename(&full).to_string();
        let dir = dirname(&full).to_string();
        let subject = if self.o.fullpath {
            full.as_str()
        } else {
            name.as_str()
        };
        if let Some(r) = &self.o.match_f {
            if !r.is_match(subject).unwrap_or(false) {
                return;
            }
        }
        if let Some(r) = self
            .o
            .not_match_f
            .iter()
            .find(|r| r.is_match(subject).unwrap_or(false))
        {
            self.found
                .ignored
                .insert(full, format!("--not-match-f={}", r.as_str()));
            return;
        }
        if let Some(r) = &self.o.match_d {
            let d2 = format!("{}/", dir);
            if !(r.is_match(&d2).unwrap_or(false) || r.is_match(&dir).unwrap_or(false)) {
                return;
            }
        }
        if let Some(r) = self
            .o
            .not_match_d
            .iter()
            .find(|r| r.is_match(&dir).unwrap_or(false))
        {
            self.found
                .ignored
                .insert(full, format!("--not-match-d={}", r.as_str()));
            return;
        }
        let meta = match std::fs::metadata(&full) {
            Ok(m) => m,
            Err(_) => return,
        };
        if !meta.is_file() {
            return;
        }
        let size = meta.len();
        if size == 0 {
            self.found.ignored.insert(full, "zero sized file".into());
            return;
        }
        if size as f64 > self.o.max_file_size_mb * 1024.0 * 1024.0 {
            self.found.ignored.insert(
                full,
                format!(
                    "file size of {} MB exceeds max file size of {} MB",
                    size as f64 / 1024.0 / 1024.0,
                    self.o.max_file_size_mb
                ),
            );
            return;
        }
        if !self.o.read_binary && is_binary(Path::new(&full)) {
            self.found.ignored.insert(full, "binary file".into());
            return;
        }
        self.found.files.push(full);
    }
}

fn strip_trailing_slash(s: &str) -> String {
    let t = s.trim_end_matches('/');
    if t.is_empty() {
        s.to_string()
    } else {
        t.to_string()
    }
}

/// Expand inputs into the list of candidate text files.
pub fn discover(inputs: &[String], vcs: &VcsMode, o: &DiscoverOpts) -> Found {
    let mut found = Found::default();
    let mut vcs_files: Vec<String> = Vec::new();
    let mut walk_dirs: Vec<String> = Vec::new();
    let mut direct_files: Vec<String> = Vec::new();

    let inputs: Vec<String> = if inputs.is_empty() && !matches!(vcs, VcsMode::Auto | VcsMode::None)
    {
        vec![".".to_string()]
    } else {
        inputs.to_vec()
    };

    for inp in &inputs {
        if let Some(r) = &o.skip_archive {
            if r.is_match(inp).unwrap_or(false) {
                continue;
            }
        }
        let p = Path::new(inp);
        if !p.exists() {
            found
                .errors
                .push(format!("Neither file nor directory:  {}", inp));
            found
                .ignored
                .insert(inp.clone(), "not file, not directory".into());
            continue;
        }
        if p.is_file() {
            direct_files.push(inp.clone());
            continue;
        }
        let dir = strip_trailing_slash(inp);
        if o.exclude_dir.contains(&dir) {
            found
                .ignored
                .insert(dir.clone(), format!("--exclude-dir={}", dir));
            continue;
        }
        let kind: Option<&'static str> = match vcs {
            VcsMode::None => None,
            VcsMode::Git => Some("git"),
            VcsMode::Svn => Some("svn"),
            VcsMode::Hg => Some("hg"),
            VcsMode::Command(_) => Some("cmd"),
            VcsMode::Auto => find_vcs_root(p).map(|(_, k)| k),
        };
        let listed = match (kind, vcs) {
            (Some("cmd"), VcsMode::Command(c)) => shell_lines(c, &dir).map(|l| (l, "command")),
            (Some(k), _) => match vcs_list(k, &dir, o.include_submodules) {
                Some(l) => Some((l, k)),
                None if k == "git" => {
                    if matches!(vcs, VcsMode::Git) {
                        eprintln!(
                            "rcloc: 'git ls-files' failed in {}; using .gitignore rules instead",
                            dir
                        );
                    }
                    Some((ignore_walk(&dir, o), "gitignore"))
                }
                None => {
                    eprintln!(
                        "rcloc: unable to list files with {} in {}; walking the directory",
                        k, dir
                    );
                    None
                }
            },
            _ => None,
        };
        match listed {
            Some((list, how)) => {
                if list.is_empty() && matches!(vcs, VcsMode::Auto) {
                    eprintln!(
                        "rcloc: {} is inside a {} checkout but has no tracked files; use --no-vcs to count it anyway",
                        dir, how
                    );
                }
                found.vcs_used.push((dir.clone(), how));
                for f in list {
                    let f = f.strip_prefix("./").unwrap_or(&f).to_string();
                    vcs_files.push(join(&dir, &f));
                }
            }
            None => walk_dirs.push(dir),
        }
    }

    let mut w = Walker {
        o,
        found: &mut found,
        visited: HashSet::new(),
    };
    for d in &walk_dirs {
        if o.no_recurse {
            let mut names: Vec<String> = std::fs::read_dir(d)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            for n in names {
                let full = join(d, &n);
                if Path::new(&full).is_file() {
                    w.consider_file(full);
                }
            }
        } else {
            w.walk(d);
        }
    }
    // VCS-listed and directly given files: apply the exclude-dir rule to
    // every directory component, then the usual file filters.
    for f in vcs_files.into_iter().chain(direct_files) {
        let excluded = Path::new(&f)
            .parent()
            .map(|p| {
                p.components().find_map(|c| {
                    let s = c.as_os_str().to_string_lossy();
                    if o.exclude_dir.contains(s.as_ref()) {
                        Some(s.into_owned())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or(None);
        if let Some(d) = excluded {
            w.found.ignored.insert(f, format!("--exclude-dir={}", d));
            continue;
        }
        if !Path::new(&f).is_file() {
            continue;
        }
        w.consider_file(f);
    }
    let mut files = std::mem::take(&mut found.files);
    files.sort();
    files.dedup();
    found.files = files;
    found
}

/// Read a --list-file / --exclude-list-file: one path per line.
pub fn read_list_file(path: &str) -> Result<Vec<String>, String> {
    let text = if path == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
        s
    } else {
        std::fs::read_to_string(path).map_err(|e| format!("Unable to read {}: {}", path, e))?
    };
    Ok(text
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .collect())
}

/// Compile a user supplied (Perl) regex, exiting with an error on failure.
pub fn user_regex(s: &str) -> Result<Arc<Regex>, String> {
    perlre::compile(s, false).ok_or_else(|| format!("invalid regular expression '{}'", s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_detection() {
        assert!(!is_binary_bytes(b"hello\nworld\n"));
        assert!(is_binary_bytes(b"he\0llo"));
        assert!(!is_binary_bytes("h\u{e9}llo".as_bytes()));
        assert!(is_binary_bytes(&[0xff, 0xfe, 0x80, 0x81, b'a']));
    }
}
