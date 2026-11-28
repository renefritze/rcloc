//! Port of cloc's per-language line filters and its `call_counter` logic.
//!
//! Lines are kept in Perl form: strings that usually end with "\n" (but
//! after some filters may not), exactly mirroring what cloc's Perl code
//! passes from one filter to the next.  This matters because several
//! filters join lines with "" and re-split on "\n".

use crate::perlre::{
    self, G1, Repl, is_blank, is_match, match_g1, split_keep, split_newlines, subst,
};
use crate::regexp_common::{self, CommentKind};
use fancy_regex::Regex;
use std::path::Path;
use std::sync::Arc;

/// Options that change filter behaviour.
#[derive(Clone, Debug, Default)]
pub struct FilterOpts {
    pub strip_str_comments: bool,
    pub inline: bool,
    pub docstring_as_code: bool,
    pub no_autogen: bool,
}

#[derive(Debug)]
pub enum Filter {
    RemoveMatches(Arc<Regex>),
    RemoveInline(Arc<Regex>),
    RegexpCommon(CommentKind),
    RmCommentsInStrings {
        marker: Arc<Regex>,
        marker_split: Arc<Regex>,
        marker_ml: Arc<Regex>,
        marker_closed: Arc<Regex>,
        marker_esc: Arc<Regex>,
        start: String,
        end: String,
        multiline: bool,
    },
    RemoveBetweenGeneral(String, String),
    RemoveBetweenRegex {
        one_line: Arc<Regex>,
        end: Arc<Regex>,
        end_strip: Arc<Regex>,
        start_test: Arc<Regex>,
        start_strip: Arc<Regex>,
    },
    ReplaceRegex(Arc<Regex>, String),
    ReplaceBetweenRegex {
        one_line: Arc<Regex>,
        end: Arc<Regex>,
        end_strip: Arc<Regex>,
        start_test: Arc<Regex>,
        start_strip: Arc<Regex>,
        repl: String,
        multiline: bool,
    },
    RemoveHtmlComments,
    RemoveJspComments,
    DocstringToC,
    DocstringRmComments,
    RemoveAbove(Arc<Regex>),
    RemoveBelow(Arc<Regex>),
    RemoveBelowAbove(Arc<Regex>, Arc<Regex>),
    RemoveF77,
    RemoveF90,
    RemoveCobol,
    RemoveJcl,
    RemoveHaskell,
    RemoveOCaml,
    RemoveTlaPlusGenerated,
    RemoveTlaPlusComments,
    AddNewlines,
    IndentedBlock(Arc<Regex>),
    PrePostFix(String, String),
    RmLastLine,
    JupyterNb,
    ElixirDocToC,
    ForthParenToC,
    PowershellToC,
    SmartyToC,
    ReduceToRmd,
    RemoveBf,
    RemoveSwiftStrings,
    ParseCivet,
}

fn arg(args: &[String], i: usize) -> &str {
    args.get(i).map(|s| s.as_str()).unwrap_or("")
}

fn compile(p: &str, ci: bool) -> Option<Arc<Regex>> {
    perlre::compile(p, ci)
}

fn quote(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if "\\.+*?()|[]{}^$#&-~/".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// Unquote the replacement of replace_between_regex: cloc evaluates it with
/// `/ee`, so a double-quoted string becomes interpolated text.
fn unquote_repl(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

impl Filter {
    /// Build a filter from its cloc name and arguments.  Returns None (with
    /// a warning) for unknown filters or bad regexes.
    pub fn build(name: &str, args: &[String]) -> Option<Filter> {
        let f = match name {
            "remove_matches" => Filter::RemoveMatches(compile(arg(args, 0), true)?),
            "remove_inline" => Filter::RemoveInline(compile(arg(args, 0), true)?),
            "call_regexp_common" => match CommentKind::from_name(arg(args, 0)) {
                Some(k) => Filter::RegexpCommon(k),
                None => {
                    eprintln!(
                        "rcloc: warning: unsupported call_regexp_common language '{}'",
                        arg(args, 0)
                    );
                    return None;
                }
            },
            "rm_comments_in_strings" => {
                let m = arg(args, 0);
                Filter::RmCommentsInStrings {
                    marker: compile(m, false)?,
                    marker_split: compile(&format!("({m}.*?{m})"), false)?,
                    marker_ml: compile(&format!("^(.*?)({m})(.*)$"), false)?,
                    marker_closed: compile(&format!("{m}.*{m}$"), false)?,
                    marker_esc: compile(&format!(r"\\{m}"), false)?,
                    start: arg(args, 1).to_string(),
                    end: arg(args, 2).to_string(),
                    multiline: args
                        .get(3)
                        .map(|s| s != "0" && !s.is_empty())
                        .unwrap_or(false),
                }
            }
            "remove_between_general" => {
                Filter::RemoveBetweenGeneral(arg(args, 0).to_string(), arg(args, 1).to_string())
            }
            "remove_between_regex" => {
                let (s, e) = (arg(args, 0), arg(args, 1));
                Filter::RemoveBetweenRegex {
                    one_line: compile(&format!("{s}.*?{e}"), false)?,
                    end: compile(e, false)?,
                    end_strip: compile(&format!("^.*?{e}"), false)?,
                    start_test: compile(&format!("^(.*?){s}"), false)?,
                    start_strip: compile(&format!("^(.*?){s}.*$"), false)?,
                }
            }
            "replace_regex" => {
                Filter::ReplaceRegex(compile(arg(args, 0), false)?, arg(args, 1).to_string())
            }
            "replace_between_regex" => {
                let (s, e) = (arg(args, 0), arg(args, 1));
                Filter::ReplaceBetweenRegex {
                    one_line: compile(&format!("{s}.*?{e}"), false)?,
                    end: compile(e, false)?,
                    end_strip: compile(&format!("^.*?{e}"), false)?,
                    start_test: compile(&format!("^(.*?){s}"), false)?,
                    start_strip: compile(&format!("^(.*?){s}.*$"), false)?,
                    repl: unquote_repl(arg(args, 2)),
                    multiline: args
                        .get(3)
                        .map(|s| s != "0" && !s.is_empty())
                        .unwrap_or(true),
                }
            }
            "remove_html_comments" => Filter::RemoveHtmlComments,
            "remove_jsp_comments" => Filter::RemoveJspComments,
            "docstring_to_C" => Filter::DocstringToC,
            "docstring_rm_comments" => Filter::DocstringRmComments,
            "remove_above" => Filter::RemoveAbove(compile(arg(args, 0), false)?),
            "remove_below" => Filter::RemoveBelow(compile(arg(args, 0), false)?),
            "remove_below_above" => Filter::RemoveBelowAbove(
                compile(arg(args, 0), false)?,
                compile(arg(args, 1), false)?,
            ),
            "remove_f77_comments" => Filter::RemoveF77,
            "remove_f90_comments" => Filter::RemoveF90,
            "remove_cobol_comments" => Filter::RemoveCobol,
            "remove_jcl_comments" => Filter::RemoveJcl,
            "remove_haskell_comments" => Filter::RemoveHaskell,
            "remove_OCaml_comments" => Filter::RemoveOCaml,
            "remove_TLAPlus_generated_code" => Filter::RemoveTlaPlusGenerated,
            "remove_TLAPlus_comments" => Filter::RemoveTlaPlusComments,
            "add_newlines" => Filter::AddNewlines,
            "remove_haml_block" => Filter::IndentedBlock(compile(r"^(\s*)(/|-#)\s*$", false)?),
            "remove_pug_block" => Filter::IndentedBlock(compile(r"^(\s*)(//)\s*$", false)?),
            "remove_slim_block" => Filter::IndentedBlock(compile(r"^(\s*)(/[^!])", false)?),
            "pre_post_fix" => {
                Filter::PrePostFix(arg(args, 0).to_string(), arg(args, 1).to_string())
            }
            "rm_last_line" => Filter::RmLastLine,
            "jupyter_nb" => Filter::JupyterNb,
            "elixir_doc_to_C" => Filter::ElixirDocToC,
            "Forth_paren_to_C" => Filter::ForthParenToC,
            "powershell_to_C" => Filter::PowershellToC,
            "smarty_to_C" => Filter::SmartyToC,
            "reduce_to_rmd_code_blocks" => Filter::ReduceToRmd,
            "remove_bf_comments" => Filter::RemoveBf,
            "remove_swift_strings" => Filter::RemoveSwiftStrings,
            "call_parse_civet" => Filter::ParseCivet,
            _ => {
                eprintln!("rcloc: warning: unknown filter '{}'", name);
                return None;
            }
        };
        Some(f)
    }

    /// True if options turn this filter off (cloc skips it entirely).
    fn is_disabled(&self, o: &FilterOpts) -> bool {
        match self {
            Filter::RemoveInline(_) => !o.inline,
            Filter::RmCommentsInStrings { .. } => !o.strip_str_comments,
            Filter::DocstringToC => o.docstring_as_code,
            _ => false,
        }
    }

    /// Apply the filter.  Returns None if the filter is disabled by options.
    fn apply(&self, lines: Vec<String>, o: &FilterOpts, file: &Path) -> Option<Vec<String>> {
        Some(match self {
            Filter::RemoveMatches(r) => remove_matches(lines, r),
            Filter::RemoveInline(r) => {
                if !o.inline {
                    return None;
                }
                lines
                    .into_iter()
                    .map(|mut l| {
                        subst(r, &mut l, Repl::Lit(""), false);
                        l
                    })
                    .collect()
            }
            Filter::RegexpCommon(k) => call_regexp_common(&lines, *k),
            Filter::RmCommentsInStrings {
                marker,
                marker_split,
                marker_ml,
                marker_closed,
                marker_esc,
                start,
                end,
                multiline,
            } => {
                if !o.strip_str_comments {
                    return None;
                }
                rm_comments_in_strings(
                    lines,
                    [marker, marker_split, marker_ml, marker_closed, marker_esc],
                    start,
                    end,
                    *multiline,
                )
            }
            Filter::RemoveBetweenGeneral(s, e) => remove_between_general(lines, s, e),
            Filter::RemoveBetweenRegex {
                one_line,
                end,
                end_strip,
                start_test,
                start_strip,
            } => between_regex(
                lines,
                one_line,
                end,
                end_strip,
                start_test,
                start_strip,
                None,
                true,
            ),
            Filter::ReplaceRegex(r, rep) => {
                let mut out = Vec::with_capacity(lines.len());
                for mut l in lines {
                    if is_blank(&l) {
                        continue;
                    }
                    subst(r, &mut l, Repl::Lit(rep), true);
                    if is_blank(&l) {
                        continue;
                    }
                    out.push(l);
                }
                out
            }
            Filter::ReplaceBetweenRegex {
                one_line,
                end,
                end_strip,
                start_test,
                start_strip,
                repl,
                multiline,
            } => between_regex(
                lines,
                one_line,
                end,
                end_strip,
                start_test,
                start_strip,
                Some(repl),
                *multiline,
            ),
            Filter::RemoveHtmlComments => remove_html_comments(lines),
            Filter::RemoveJspComments => remove_jsp_comments(lines),
            Filter::DocstringToC => {
                if o.docstring_as_code {
                    return None;
                }
                docstring_to_c(lines)
            }
            Filter::DocstringRmComments => docstring_rm_comments(lines),
            Filter::RemoveAbove(m) => match lines.iter().position(|l| is_match(m, l)) {
                Some(p) => lines.into_iter().skip(p).collect(),
                None => lines,
            },
            Filter::RemoveBelow(m) => lines.into_iter().take_while(|l| !is_match(m, l)).collect(),
            Filter::RemoveBelowAbove(below, above) => {
                let mut out = Vec::new();
                let mut between = false;
                for l in lines {
                    if !between && is_match(below, &l) {
                        between = true;
                        continue;
                    }
                    if between && is_match(above, &l) {
                        between = false;
                        continue;
                    }
                    if between {
                        continue;
                    }
                    out.push(l);
                }
                out
            }
            Filter::RemoveF77 => {
                let r1 = perlre::re(r"^[*cC]");
                let r2 = perlre::re(r"^\s*!");
                lines
                    .into_iter()
                    .filter(|l| !is_match(&r1, l) && !is_match(&r2, l))
                    .collect()
            }
            Filter::RemoveF90 => {
                let r1 = perlre::re(r"^(\s*!|\s*$)");
                let r2 = perlre::rei(r"^\s*!(hpf|omp)\$");
                lines
                    .into_iter()
                    .filter(|l| !is_match(&r1, l) || is_match(&r2, l))
                    .collect()
            }
            Filter::RemoveCobol => {
                let free = perlre::rei(r"^......\$.*SET.*SOURCEFORMAT.*FREE");
                let c1 = perlre::re(r"^\s*\*");
                let c2 = perlre::re(r"^......\*");
                let c3 = perlre::re(r"^\*");
                let mut ff = false;
                let mut out = Vec::new();
                for l in lines {
                    if is_match(&free, &l) {
                        ff = true;
                    }
                    let keep = if ff {
                        !is_match(&c1, &l)
                    } else {
                        !(is_match(&c2, &l) || is_match(&c3, &l))
                    };
                    if keep {
                        out.push(l);
                    }
                }
                out
            }
            Filter::RemoveJcl => {
                let c = perlre::re(r"^//\*");
                let e = perlre::re(r"^\s*//\s*$");
                let mut out = Vec::new();
                for l in lines {
                    if is_blank(&l) || is_match(&c, &l) {
                        continue;
                    }
                    if is_match(&e, &l) {
                        break;
                    }
                    out.push(l);
                }
                out
            }
            Filter::RemoveHaskell => remove_haskell_comments(lines, file),
            Filter::RemoveOCaml => remove_ocaml_comments(lines),
            Filter::RemoveTlaPlusGenerated => {
                if !o.no_autogen {
                    return Some(lines);
                }
                let s = r"^\\\* BEGIN TRANSLATION\b";
                let e = r"^\\\* END TRANSLATION\b";
                let f = Filter::build("remove_between_regex", &[s.to_string(), e.to_string()])?;
                return f.apply(lines, o, file);
            }
            Filter::RemoveTlaPlusComments => remove_tlaplus_comments(lines),
            Filter::AddNewlines => lines.into_iter().map(|l| l + "\n").collect(),
            Filter::IndentedBlock(r) => remove_indented_block(lines, r),
            Filter::PrePostFix(pre, post) => {
                let all = format!("{}{}{}", pre, lines.concat(), post);
                split_newlines(&all)
            }
            Filter::RmLastLine => {
                let mut l = lines;
                l.pop();
                l
            }
            Filter::JupyterNb => jupyter_nb(lines),
            Filter::ElixirDocToC => elixir_doc_to_c(lines),
            Filter::ForthParenToC => forth_paren_to_c(lines),
            Filter::PowershellToC => lines
                .into_iter()
                .map(|l| l.replace("<#", "/*").replace("#>", "*/"))
                .collect(),
            Filter::SmartyToC => lines
                .into_iter()
                .map(|l| l.replace("{*", "/*").replace("*}", "*/"))
                .collect(),
            Filter::ReduceToRmd => {
                let open = perlre::re(r"^```\{\s*[[:alpha:]]");
                let close = perlre::re(r"^```\s*$");
                let mut inb = false;
                let mut out = Vec::new();
                for l in lines {
                    if is_match(&open, &l) {
                        inb = true;
                        continue;
                    }
                    if is_match(&close, &l) {
                        inb = false;
                    }
                    if !inb {
                        continue;
                    }
                    out.push(l);
                }
                out
            }
            Filter::RemoveBf => {
                let r = perlre::re(r"[^<>+-.,\[\]]+");
                let mut out = Vec::new();
                for mut l in lines {
                    subst(&r, &mut l, Repl::Lit(""), true);
                    if is_blank(&l) {
                        continue;
                    }
                    out.push(l);
                }
                out
            }
            Filter::RemoveSwiftStrings => {
                lines.into_iter().map(|l| strip_swift_strings(&l)).collect()
            }
            Filter::ParseCivet => {
                let cc = perlre::re(r"^\s*civet\s+coffee(Comment|Compat)");
                if lines.iter().any(|l| is_match(&cc, l)) {
                    let s1 = remove_between_general(lines, "###", "###");
                    remove_matches(s1, &perlre::rei(r"^\s*#"))
                } else {
                    let s1 = call_regexp_common(&lines, CommentKind::C);
                    let s2 = remove_matches(s1, &perlre::rei(r"^///"));
                    let s3 = remove_matches(s2, &perlre::rei(r"^\s*//[^/]"));
                    remove_between_general(s3, "###", "###")
                }
            }
        })
    }
}

fn remove_matches(lines: Vec<String>, r: &Regex) -> Vec<String> {
    lines.into_iter().filter(|l| !is_match(r, l)).collect()
}

/// remove_matches_2re: drop lines matching `p1` unless the previous line
/// matches `p2` (used for blank lines after line continuations).
fn remove_blank_2re(lines: Vec<String>, eol: Option<&Regex>) -> Vec<String> {
    match eol {
        None => lines.into_iter().filter(|l| !is_blank(l)).collect(),
        Some(eol) => {
            let mut out = Vec::with_capacity(lines.len());
            for i in 0..lines.len() {
                if is_blank(&lines[i]) && (i == 0 || !is_match(eol, &lines[i - 1])) {
                    continue;
                }
                out.push(lines[i].clone());
            }
            out
        }
    }
}

fn call_regexp_common(lines: &[String], kind: CommentKind) -> Vec<String> {
    let all = if kind == CommentKind::Cpp {
        let mut s = String::new();
        for l in lines {
            let (b, _) = perlre::split_nl(l);
            s.push_str(l);
            if !b.ends_with('\\') {
                s.push('\n');
            }
        }
        s
    } else {
        lines.concat()
    };
    split_newlines(&regexp_common::strip(kind, &all))
}

fn rm_comments_in_strings(
    lines: Vec<String>,
    res: [&Arc<Regex>; 5],
    start: &str,
    end: &str,
    multiline: bool,
) -> Vec<String> {
    let scrub = |s: &str| -> String {
        let mut t = if start.is_empty() {
            s.to_string()
        } else {
            s.replace(start, "xx")
        };
        if !end.is_empty() {
            t = t.replace(end, "xx");
        }
        t
    };
    let [marker, marker_split, marker_ml, marker_closed, marker_esc] = res;
    let mut out = Vec::with_capacity(lines.len());
    let mut in_ml = false;
    for mut line in lines {
        if !is_match(marker, &line) {
            if in_ml {
                line = scrub(&line);
            }
            out.push(line);
            continue;
        }
        subst(marker_esc, &mut line, Repl::Lit("Q"), true);
        let mut new_line = String::new();
        if in_ml {
            let (body, nl) = perlre::split_nl(&line);
            if let Ok(Some(c)) = marker_ml.captures(body) {
                let last = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let mk = c.get(2).map(|m| m.as_str()).unwrap_or("");
                let rest = c.get(3).map(|m| m.as_str()).unwrap_or("");
                new_line = scrub(last) + mk;
                line = format!("{}{}", rest, nl);
                in_ml = false;
            }
        }
        for t in split_keep(marker_split, &line) {
            if is_match(marker_closed, &t) {
                new_line.push_str(&scrub(&t));
            } else if multiline && is_match(marker, &t) {
                let parts = split_keep(marker, &t);
                let mk = marker
                    .find(&t)
                    .ok()
                    .flatten()
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
                match parts.len() {
                    0 | 1 => {
                        new_line.push_str(parts.first().map(|s| s.as_str()).unwrap_or(""));
                        new_line.push_str(&mk);
                        in_ml = true;
                    }
                    2 => {
                        new_line.push_str(&parts[0]);
                        new_line.push_str(&mk);
                        new_line.push_str(&scrub(&parts[1]));
                        in_ml = true;
                    }
                    _ => new_line.push_str(&t),
                }
            } else {
                new_line.push_str(&t);
            }
        }
        out.push(new_line);
    }
    out
}

fn remove_between_general(lines: Vec<String>, start: &str, end: &str) -> Vec<String> {
    let (qs, qe) = (quote(start), quote(end));
    let one_line = compile(&format!("{qs}.*?{qe}"), false).unwrap();
    let end_strip = compile(&format!("^.*?{qe}"), false).unwrap();
    let start_test = compile(&format!("^(.*?){qs}"), false).unwrap();
    let start_strip = compile(&format!("^(.*?){qs}.*$"), false).unwrap();
    let mut out = Vec::new();
    let mut in_comment = false;
    for mut l in lines {
        if is_blank(&l) {
            continue;
        }
        subst(&one_line, &mut l, Repl::Lit(""), true);
        if is_blank(&l) {
            continue;
        }
        if in_comment {
            if l.contains(end) {
                subst(&end_strip, &mut l, Repl::Lit(""), false);
                in_comment = false;
            }
            if in_comment {
                continue;
            }
        }
        if is_blank(&l) {
            continue;
        }
        let g = match_g1(&start_test, &l);
        if g.is_some() {
            in_comment = true;
        }
        if let Some(Some(prefix)) = &g {
            if is_blank(prefix) {
                continue;
            }
        }
        if in_comment {
            subst(&start_strip, &mut l, Repl::Groups("$1"), false);
        }
        out.push(l);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn between_regex(
    lines: Vec<String>,
    one_line: &Regex,
    end: &Regex,
    end_strip: &Regex,
    start_test: &Regex,
    start_strip: &Regex,
    repl: Option<&String>,
    multiline: bool,
) -> Vec<String> {
    let rep = match repl {
        Some(r) => Repl::Groups(r.as_str()),
        None => Repl::Lit(""),
    };
    let mut out = Vec::new();
    let mut in_comment = false;
    for mut l in lines {
        // value of Perl's $1 after the last successful match this iteration
        let mut d1: G1 = None;
        if is_blank(&l) {
            continue;
        }
        if let Some(g) = subst(one_line, &mut l, rep, true) {
            d1 = g;
        }
        if is_blank(&l) {
            continue;
        }
        if in_comment {
            if let Some(g) = match_g1(end, &l) {
                d1 = g;
                if let Some(g) = subst(end_strip, &mut l, rep, false) {
                    d1 = g;
                }
                in_comment = false;
            }
            if in_comment {
                continue;
            }
        }
        if is_blank(&l) {
            continue;
        }
        if multiline {
            if let Some(g) = match_g1(start_test, &l) {
                in_comment = true;
                d1 = g;
            }
        }
        if let Some(p) = &d1 {
            if is_blank(p) {
                continue;
            }
        }
        if in_comment {
            subst(start_strip, &mut l, Repl::Groups("$1"), false);
        }
        out.push(l);
    }
    out
}

fn remove_html_comments(lines: Vec<String>) -> Vec<String> {
    let one = perlre::re(r"<!\-\-.*?\-\->");
    let es = perlre::re(r"^.*?\-\->");
    let st = perlre::re(r"^(.*?)<!\-\-");
    let mut out = Vec::new();
    let mut in_comment = false;
    for mut l in lines {
        if is_blank(&l) {
            continue;
        }
        subst(&one, &mut l, Repl::Lit(""), true);
        if is_blank(&l) {
            continue;
        }
        if in_comment && l.contains("-->") {
            subst(&es, &mut l, Repl::Lit(""), false);
            in_comment = false;
        }
        if is_blank(&l) {
            continue;
        }
        let g = match_g1(&st, &l);
        if g.is_some() {
            in_comment = true;
        }
        if let Some(Some(p)) = &g {
            if !is_blank(p) {
                out.push(format!("{}\n", p));
                continue;
            }
        }
        if in_comment {
            continue;
        }
        out.push(l);
    }
    out
}

fn remove_jsp_comments(lines: Vec<String>) -> Vec<String> {
    let one = perlre::re(r"<\%\-\-.*?\-\-\%>");
    let es = perlre::re(r"^.*?\-\-\%>");
    let st = perlre::re(r"^(.*?)<\%\-\-");
    let mut out = Vec::new();
    let mut in_comment = false;
    for mut l in lines {
        if is_blank(&l) {
            continue;
        }
        subst(&one, &mut l, Repl::Lit(""), true);
        if is_blank(&l) {
            continue;
        }
        if in_comment && l.contains("--%>") {
            subst(&es, &mut l, Repl::Lit(""), false);
            in_comment = false;
        }
        if is_blank(&l) {
            continue;
        }
        let g = match_g1(&st, &l);
        if g.is_some() {
            in_comment = true;
        }
        if let Some(Some(p)) = &g {
            if is_blank(p) {
                continue;
            }
        }
        if in_comment {
            continue;
        }
        out.push(l);
    }
    out
}

fn docstring_to_c(lines: Vec<String>) -> Vec<String> {
    let any = perlre::re(r#"((""")|('''))"#);
    let open = perlre::re(r#"[uU]?((""")|('''))"#);
    let mut in_doc = false;
    lines
        .into_iter()
        .map(|mut l| {
            while is_match(&any, &l) {
                if !in_doc {
                    subst(&open, &mut l, Repl::Lit("/*"), false);
                    in_doc = true;
                } else {
                    subst(&any, &mut l, Repl::Lit("*/"), false);
                    in_doc = false;
                }
            }
            l
        })
        .collect()
}

fn scrub_c_markers(s: &str) -> String {
    s.replace("/*", "xx")
        .replace("*/", "xx")
        .replace("//", "xx")
}

fn char_splice(s: &str, start: usize, len: Option<usize>, f: impl Fn(&str) -> String) -> String {
    let chars: Vec<char> = s.chars().collect();
    if start > chars.len() {
        return s.to_string();
    }
    let end = match len {
        Some(n) => (start + n).min(chars.len()),
        None => chars.len(),
    };
    let a: String = chars[..start].iter().collect();
    let m: String = chars[start..end].iter().collect();
    let b: String = chars[end..].iter().collect();
    format!("{}{}{}", a, f(&m), b)
}

fn char_pos(s: &str, byte: usize) -> usize {
    s[..byte].chars().count()
}

fn docstring_rm_comments(lines: Vec<String>) -> Vec<String> {
    let single = perlre::re(r#"((""")|('''))(.*?)\1"#);
    let in_c = perlre::re(r#"/\*.*?((""")|(''')).*?\*/"#);
    let after = perlre::re(r#"//.*?((""")|('''))"#);
    let close = perlre::re(r#"^(.*?)((""")|('''))"#);
    let open = perlre::re(r#"((""")|('''))(.*?)$"#);
    let mut in_doc = false;
    let mut out = Vec::new();
    for l in lines {
        let (body, nl) = perlre::split_nl(&l);
        let body = body.to_string();
        let mut nb = body.clone();
        if let Ok(Some(m)) = single.find(&body) {
            let s = char_pos(&body, m.start()) + 3;
            let e = char_pos(&body, m.end()).saturating_sub(3);
            if e >= s {
                nb = char_splice(&body, s, Some(e - s), scrub_c_markers);
            }
        } else if let Ok(Some(m)) = in_c.find(&body) {
            nb = char_splice(&body, char_pos(&body, m.start()) + 2, Some(3), |_| {
                "xxx".into()
            });
        } else if let Ok(Some(m)) = after.find(&body) {
            nb = char_splice(&body, char_pos(&body, m.start()) + 2, Some(3), |_| {
                "xxx".into()
            });
        } else if in_doc && close.is_match(&body).unwrap_or(false) {
            in_doc = false;
            let c = close.captures(&body).unwrap().unwrap();
            let n = c.get(1).unwrap().as_str().chars().count();
            if n > 0 {
                nb = char_splice(&body, 0, Some(n), scrub_c_markers);
            }
        } else if !in_doc && open.is_match(&body).unwrap_or(false) {
            in_doc = true;
            let m = open.find(&body).unwrap().unwrap();
            nb = char_splice(&body, char_pos(&body, m.start()) + 3, None, scrub_c_markers);
        } else if in_doc {
            nb = scrub_c_markers(&body);
        }
        out.push(nb + nl);
    }
    out
}

fn determine_lit_type(file: &Path) -> u8 {
    let data = std::fs::read(file).unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    for l in text.lines() {
        if l.starts_with("\\begin{code}") {
            return 2;
        }
        if l.starts_with("> ") || l.starts_with(">\t") {
            return 1;
        }
    }
    0
}

fn remove_haskell_comments(lines: Vec<String>, file: &Path) -> Vec<String> {
    let name = file.to_string_lossy();
    let is_elm = name.ends_with(".elm");
    let literate = if name.ends_with(".lhs") {
        determine_lit_type(file)
    } else {
        0
    };
    let one = perlre::re(r"\{-.*?-\}");
    let mut out = Vec::new();
    let mut incomment: i64 = 0;
    let mut inlitblock = false;
    for l in lines {
        let mut s = perlre::split_nl(&l).0.to_string();
        if literate == 1 {
            if let Some(r) = s.strip_prefix('>') {
                s = r.to_string();
            } else {
                s.clear();
            }
        } else if literate == 2 {
            if inlitblock {
                if s.starts_with("\\end{code}") {
                    s.clear();
                    inlitblock = false;
                }
            } else if s.starts_with("\\begin{code}") {
                s.clear();
                inlitblock = true;
            } else {
                s.clear();
            }
        }
        if s.trim_start_matches([' ', '\t', '\r', '\x0B', '\x0C'])
            .starts_with("{-#")
        {
            out.push(s);
            continue;
        }
        let n_open = s.matches("{-").count() as i64;
        let n_close = s.matches("-}").count() as i64;
        subst(&one, &mut s, Repl::Lit(""), true);
        if incomment != 0 {
            if let Some(p) = s.find("-}") {
                s = s[p + 2..].to_string();
                if is_elm {
                    incomment += n_open - n_close;
                } else {
                    incomment = 0;
                }
            } else {
                s.clear();
            }
        } else {
            if let Some(p) = s.find("--") {
                s.truncate(p);
            }
            if s.contains("{-") && !s.contains("{-#") {
                let p = s.find("{-").unwrap();
                s.truncate(p);
                if is_elm {
                    incomment += n_open - n_close;
                } else {
                    incomment = 1;
                }
            }
        }
        if !is_blank(&s) {
            out.push(s);
        }
    }
    out
}

fn perl_true(s: &str) -> bool {
    !(s.is_empty() || s == "0")
}

fn remove_ocaml_comments(lines: Vec<String>) -> Vec<String> {
    let tok = perlre::re(r#"(\(\*|\*\)|".*?")"#);
    let mut out = Vec::new();
    let mut depth: i64 = 0;
    for l in lines {
        if is_blank(&l) {
            continue;
        }
        let mut clean = String::new();
        for t in split_keep(&tok, &l) {
            if !perl_true(&t) {
                continue;
            }
            if t == "(*" {
                depth += 1;
            } else if t == "*)" {
                depth -= 1;
            } else if depth == 0 {
                clean.push_str(&t);
            }
        }
        if perl_true(&clean) {
            out.push(clean);
        }
    }
    out
}

fn remove_tlaplus_comments(lines: Vec<String>) -> Vec<String> {
    let tok = perlre::re(r#"(\(\*|\*\)|".*?"|[{}]|--fair\b|--algorithm|PlusCal options)"#);
    let mut out = Vec::new();
    let (mut inc, mut head, mut block, mut saved) = (0i64, false, 0i64, 0i64);
    for l in lines {
        if is_blank(&l) {
            continue;
        }
        let mut clean = String::new();
        for t in split_keep(&tok, &l) {
            if !perl_true(&t) {
                continue;
            }
            if t == "(*" {
                inc += 1;
            } else if t == "*)" {
                inc -= 1;
            } else if t == "{" && head {
                head = false;
                block = 1;
                saved = inc;
                inc = 0;
                clean.push_str(&t);
            } else if t == "{" && block != 0 && inc == 0 {
                block += 1;
                clean.push_str(&t);
            } else if t == "}" && block != 0 && inc == 0 {
                block -= 1;
                if block == 0 {
                    inc = saved;
                }
                clean.push_str(&t);
            } else if t == "--fair" || t == "--algorithm" {
                head = true;
                clean.push_str(&t);
            } else if inc == 0 || head || block != 0 || t == "PlusCal options" {
                clean.push_str(&t);
            }
        }
        if perl_true(&clean) {
            out.push(clean);
        }
    }
    out
}

/// Text::Tabs::expand with tab stops every 8 columns.
pub fn expand_tabs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut col = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = 8 - (col % 8);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else if c == '\n' {
            out.push(c);
            col = 0;
        } else {
            out.push(c);
            col += 1;
        }
    }
    out
}

fn remove_indented_block(lines: Vec<String>, r: &Regex) -> Vec<String> {
    let mut out = Vec::new();
    let mut inc: usize = 0;
    for l in lines {
        if is_blank(&l) {
            continue;
        }
        let line = expand_tabs(&l);
        if inc > 0 {
            let indent = line
                .chars()
                .take_while(|c| matches!(c, ' ' | '\t' | '\r' | '\x0B' | '\x0C' | '\n'))
                .count();
            if indent < inc {
                inc = 0;
            } else {
                continue;
            }
        } else if let Some(g) = match_g1(r, &line) {
            inc = match g {
                Some(s) if perl_true(&s) => s.chars().count() + 1,
                _ => 1,
            };
            continue;
        }
        out.push(line);
    }
    out
}

fn jupyter_nb(lines: Vec<String>) -> Vec<String> {
    let cell = perlre::re(r#"^\s*"cell_type":\s*"code",\s*$"#);
    let src = perlre::re(r#"^\s*"source":\s*\[\s*$"#);
    let nl = perlre::re(r#"^\s*"\s*\\n",\s*$"#);
    let com = perlre::re(r#"^\s*"\s*#"#);
    let endb = perlre::re(r"^\s*\]\s*$");
    let (mut in_code, mut in_src) = (false, false);
    let mut out = Vec::new();
    for l in lines {
        if !in_code && !in_src && is_match(&cell, &l) {
            in_code = true;
        } else if in_code && !in_src && is_match(&src, &l) {
            in_src = true;
        } else if in_code && in_src {
            if is_match(&nl, &l) || is_match(&com, &l) {
                continue;
            } else if is_match(&endb, &l) {
                in_code = false;
                in_src = false;
            } else {
                out.push(l);
            }
        }
    }
    out
}

fn elixir_doc_to_c(lines: Vec<String>) -> Vec<String> {
    let open = perlre::re(r#"(\@(module)?doc\s+(~[sScC])?['"]{3})"#);
    let close = perlre::re(r#"(['"]{3})"#);
    let mut in_doc = false;
    lines
        .into_iter()
        .map(|l| {
            if !in_doc {
                if let Some(Some(m)) = match_g1(&open, &l) {
                    in_doc = true;
                    return l.replacen(&m, "/*", 1);
                }
            } else if let Some(Some(m)) = match_g1(&close, &l) {
                in_doc = false;
                return l.replacen(&m, "*/", 1);
            }
            l
        })
        .collect()
}

fn forth_paren_to_c(lines: Vec<String>) -> Vec<String> {
    let any = perlre::re(r"\s\(\s");
    let close = perlre::re(r"\)");
    let inline_t = perlre::re(r"\s\(\s.*?\)");
    let inline_s = perlre::re(r"\s+\(\s+.*?\)");
    let open_s = perlre::re(r"\s+\(\s+");
    let mut inc = false;
    lines
        .into_iter()
        .map(|mut l| {
            let mut n_iter = 0;
            while is_match(&any, &l) || (inc && is_match(&close, &l)) {
                if is_match(&inline_t, &l) {
                    subst(&inline_s, &mut l, Repl::Lit(""), true);
                } else if !inc && is_match(&any, &l) {
                    subst(&open_s, &mut l, Repl::Lit("/*"), false);
                    inc = true;
                } else if inc && is_match(&close, &l) {
                    subst(&close, &mut l, Repl::Lit("*/"), false);
                    inc = false;
                } else {
                    n_iter += 1;
                    if n_iter > 255 {
                        break;
                    }
                }
            }
            l
        })
        .collect()
}

fn strip_swift_strings(line: &str) -> String {
    let c: Vec<char> = line.chars().collect();
    let len = c.len();
    let find = |from: usize, pat: &[char]| -> Option<usize> {
        if pat.is_empty() || from > len {
            return None;
        }
        (from..=len.saturating_sub(pat.len()))
            .find(|&i| i + pat.len() <= len && c[i..i + pat.len()] == *pat)
    };
    let mut res = String::new();
    let mut i = 0;
    while i < len {
        let ch = c[i];
        if ch == '#' {
            let mut hc = 0;
            while i < len && c[i] == '#' {
                hc += 1;
                i += 1;
            }
            if i < len && c[i] == '"' {
                if i + 2 < len && c[i + 1] == '"' && c[i + 2] == '"' {
                    i += 3;
                    let mut closing = vec!['"', '"', '"'];
                    closing.extend(std::iter::repeat_n('#', hc));
                    res.push_str("\"\"");
                    i = match find(i, &closing) {
                        Some(p) => p + closing.len(),
                        None => len,
                    };
                } else {
                    i += 1;
                    let mut closing = vec!['"'];
                    closing.extend(std::iter::repeat_n('#', hc));
                    match find(i, &closing) {
                        Some(p) => {
                            res.push_str("\"\"");
                            i = p + closing.len();
                        }
                        None => res.extend(std::iter::repeat_n('#', hc)),
                    }
                }
            } else {
                res.extend(std::iter::repeat_n('#', hc));
            }
            continue;
        }
        if ch == '"' && i + 2 < len && c[i + 1] == '"' && c[i + 2] == '"' {
            i += 3;
            res.push_str("\"\"");
            i = match find(i, &['"', '"', '"']) {
                Some(p) => p + 3,
                None => len,
            };
            continue;
        }
        if ch == '"' {
            i += 1;
            while i < len {
                if c[i] == '\\' {
                    i += 2;
                } else if c[i] == '"' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            res.push_str("\"\"");
            continue;
        }
        res.push(ch);
        i += 1;
    }
    res
}

/// Compiled filter pipeline for one language.
#[derive(Debug)]
pub struct Pipeline {
    pub filters: Vec<Filter>,
    pub eol: Option<Arc<Regex>>,
    pub is_script: bool,
    pub is_cobol: bool,
    pub is_xpp: bool,
}

/// Per-file line counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub blank: u64,
    pub comment: u64,
    pub code: u64,
}

impl Counts {
    pub fn total(&self) -> u64 {
        self.blank + self.comment + self.code
    }
    pub fn add(&mut self, o: &Counts) {
        self.blank += o.blank;
        self.comment += o.comment;
        self.code += o.code;
    }
}

const BOMS: &[&[u8]] = &[
    &[0xfe, 0xff],
    &[0xff, 0xfe],
    &[0xef, 0xbb, 0xbf],
    &[0xf7, 0x64, 0x4c],
    &[0x0e, 0xfe, 0xff],
    &[0xfb, 0xee, 0x28],
    &[0x00, 0x00, 0xfe, 0xff],
    &[0xff, 0xfe, 0x00, 0x00],
    &[0x2b, 0x2f, 0x76, 0x38],
    &[0x2b, 0x2f, 0x76, 0x39],
    &[0x2b, 0x2f, 0x76, 0x2b],
    &[0x2b, 0x2f, 0x76, 0x2f],
    &[0xdd, 0x73, 0x66, 0x73],
    &[0x84, 0x31, 0x95, 0x33],
    &[0x2b, 0x2f, 0x76, 0x38, 0x2d],
];

/// cloc's read_file: split into "\n"-terminated lines, strip a BOM and one
/// trailing CR per line.
pub fn read_lines(data: &[u8]) -> Vec<String> {
    let mut data = data;
    // BOM: cloc checks 2, then 3, 4, 5 byte marks in that order
    for n in 2..=5 {
        if data.len() >= n && BOMS.iter().any(|b| b.len() == n && &data[..n] == *b) {
            data = &data[n..];
            break;
        }
    }
    let text = String::from_utf8_lossy(data);
    let mut lines: Vec<String> = text.split_inclusive('\n').map(|s| s.to_string()).collect();
    if let Some(last) = lines.last_mut() {
        if !last.ends_with('\n') {
            last.push('\n');
        }
    }
    for l in lines.iter_mut() {
        if l.ends_with("\r\n") {
            l.truncate(l.len() - 2);
            l.push('\n');
        }
    }
    lines
}

fn remove_cobol_blanks(lines: Vec<String>) -> Vec<String> {
    let free = perlre::rei(r"^......\$.*SET.*SOURCEFORMAT.*FREE");
    let six = perlre::re(r"^\d{6}\s*$");
    let blank66 = perlre::re(r"^.{6}\s{66}");
    let eject = perlre::re(r"^....../");
    let mut ff = false;
    let mut out = Vec::new();
    for l in lines {
        if is_blank(&l) {
            continue;
        }
        let ex = expand_tabs(&l);
        if is_match(&free, &ex) {
            ff = true;
        }
        if ff || !(is_match(&six, &l) || is_match(&blank66, &ex) || is_match(&eject, &ex)) {
            out.push(l);
        }
    }
    out
}

impl Pipeline {
    /// Count lines in already-read file content.  Returns (total, blank,
    /// comment) like cloc's call_counter, plus the surviving code lines.
    pub fn count(
        &self,
        mut lines: Vec<String>,
        o: &FilterOpts,
        file: &Path,
        ignore: &[Arc<Regex>],
        skip_leading: usize,
    ) -> (Counts, Vec<String>) {
        if skip_leading > 0 {
            lines = if lines.len() > skip_leading {
                lines.split_off(skip_leading)
            } else {
                Vec::new()
            };
        }
        let mut total = lines.len() as i64;
        let lines = self.rm_blanks(lines);
        let blank = total - lines.len() as i64;
        let mut code = self.rm_comments(lines, o, file);
        if !ignore.is_empty() {
            let before = code.len();
            code.retain(|l| !ignore.iter().any(|r| r.is_match(l).unwrap_or(false)));
            total -= (before - code.len()) as i64;
        }
        let comment = total - blank - code.len() as i64;
        (
            Counts {
                blank: blank.max(0) as u64,
                comment: comment.max(0) as u64,
                code: code.len() as u64,
            },
            code,
        )
    }

    /// cloc's rm_blanks (COBOL, X++ and line-continuation aware).
    fn rm_blanks(&self, lines: Vec<String>) -> Vec<String> {
        if self.is_cobol {
            remove_cobol_blanks(lines)
        } else if self.is_xpp {
            let r = perlre::re(r"^\s*#?\s*$");
            match &self.eol {
                Some(eol) => {
                    let mut out = Vec::new();
                    for i in 0..lines.len() {
                        if is_match(&r, &lines[i]) && (i == 0 || !is_match(eol, &lines[i - 1])) {
                            continue;
                        }
                        out.push(lines[i].clone());
                    }
                    out
                }
                None => lines.into_iter().filter(|l| !is_match(&r, l)).collect(),
            }
        } else {
            remove_blank_2re(lines, self.eol.as_deref())
        }
    }

    /// For --diff: the blank-free lines and the code lines that survive the
    /// comment filters, both without trailing newlines.
    pub fn blank_free_and_code(
        &self,
        lines: Vec<String>,
        o: &FilterOpts,
        file: &Path,
    ) -> (Vec<String>, Vec<String>) {
        let nb = self.rm_blanks(lines);
        let orig: Vec<String> = nb
            .iter()
            .map(|l| l.strip_suffix('\n').unwrap_or(l).to_string())
            .collect();
        let code = self.rm_comments(nb, o, file);
        (orig, code)
    }

    fn rm_comments(&self, lines: Vec<String>, o: &FilterOpts, file: &Path) -> Vec<String> {
        if lines.is_empty() {
            return lines;
        }
        let first_original = perlre::split_nl(&lines[0]).0.to_string();
        let mut lines = lines;
        for f in &self.filters {
            let input = std::mem::take(&mut lines);
            if f.is_disabled(o) {
                lines = input;
                continue;
            }
            lines = f.apply(input, o, file).unwrap_or_default();
            lines = remove_blank_2re(lines, self.eol.as_deref());
        }
        let mut lines: Vec<String> = lines
            .into_iter()
            .map(|mut l| {
                if l.ends_with('\n') {
                    l.pop();
                }
                l
            })
            .collect();
        if self.is_script
            && first_original.starts_with("#!")
            && (lines.is_empty() || lines[0] != first_original)
        {
            lines.insert(0, first_original);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe(filters: &[(&str, &[&str])], eol: bool, script: bool) -> Pipeline {
        Pipeline {
            filters: filters
                .iter()
                .map(|(n, a)| {
                    Filter::build(n, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
                })
                .collect(),
            eol: if eol {
                perlre::compile(r"\\$", true)
            } else {
                None
            },
            is_script: script,
            is_cobol: false,
            is_xpp: false,
        }
    }

    fn count(p: &Pipeline, src: &str) -> Counts {
        p.count(
            read_lines(src.as_bytes()),
            &FilterOpts::default(),
            Path::new("x"),
            &[],
            0,
        )
        .0
    }

    #[test]
    fn c_counting() {
        let p = pipe(&[("call_regexp_common", &["C++"])], true, false);
        let c = count(
            &p,
            "int main() { // hi\n  return 0; /* x */\n}\n/* multi\n line */\n\n",
        );
        assert_eq!(
            c,
            Counts {
                blank: 1,
                comment: 2,
                code: 3
            }
        );
    }

    #[test]
    fn python_counting() {
        let p = pipe(
            &[
                ("remove_matches", &[r"/\*"]),
                ("remove_matches", &[r"\*/"]),
                ("docstring_to_C", &[]),
                ("call_regexp_common", &["C"]),
                ("remove_matches", &[r"^\s*#"]),
                ("remove_inline", &["#.*$"]),
            ],
            true,
            true,
        );
        let c = count(
            &p,
            "#!/usr/bin/env python\n\"\"\"doc\nstring\"\"\"\n# c\nx = 1  # t\n\n",
        );
        assert_eq!(
            c,
            Counts {
                blank: 1,
                comment: 3,
                code: 2
            }
        );
    }
}
