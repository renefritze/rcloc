//! Translation of Perl regular expressions (as found in cloc's language
//! definitions) into the dialect understood by `fancy_regex`, plus a few
//! helpers that emulate Perl matching semantics on single lines.

use fancy_regex::{Captures, Regex};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Perl's `\s` without Unicode semantics (cloc reads files as bytes).
const WS: &str = r"\t\n\x0B\x0C\r ";

fn is_valid_quantifier(chars: &[char], i: usize) -> Option<usize> {
    // chars[i] == '{'; returns index of the closing '}' if this is a quantifier
    let mut j = i + 1;
    let start = j;
    while j < chars.len() && chars[j].is_ascii_digit() {
        j += 1;
    }
    if j == start {
        return None;
    }
    if j < chars.len() && chars[j] == ',' {
        j += 1;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
    }
    if j < chars.len() && chars[j] == '}' {
        Some(j)
    } else {
        None
    }
}

fn push_literal(out: &mut String, c: char, in_class: bool) {
    let meta_out = "\\.+*?()|[]{}^$#&-~";
    let meta_in = "\\[]^-&~";
    let meta = if in_class { meta_in } else { meta_out };
    if meta.contains(c) {
        out.push('\\');
        out.push(c);
    } else if c == ' ' && !in_class {
        out.push(' ');
    } else {
        out.push(c);
    }
}

/// Translate a Perl regex into fancy_regex syntax.
pub fn translate(perl: &str) -> String {
    let chars: Vec<char> = perl.chars().collect();
    let mut out = String::with_capacity(perl.len() + 16);
    let mut i = 0;
    let mut in_class = false;
    let mut class_start = 0usize; // index in chars where current class began
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let n = chars[i + 1];
            match n {
                'Q' => {
                    // quote until \E
                    i += 2;
                    while i < chars.len() {
                        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == 'E' {
                            i += 2;
                            break;
                        }
                        push_literal(&mut out, chars[i], in_class);
                        i += 1;
                    }
                    continue;
                }
                'E' => {
                    i += 2;
                    continue;
                }
                's' => {
                    if in_class {
                        out.push_str(WS);
                    } else {
                        out.push('[');
                        out.push_str(WS);
                        out.push(']');
                    }
                }
                'S' => {
                    if in_class {
                        out.push_str("\\S");
                    } else {
                        out.push_str("[^");
                        out.push_str(WS);
                        out.push(']');
                    }
                }
                'd' => out.push_str(if in_class { "0-9" } else { "[0-9]" }),
                'D' => out.push_str(if in_class { "\\D" } else { "[^0-9]" }),
                'w' => out.push_str(if in_class {
                    "0-9A-Za-z_"
                } else {
                    "[0-9A-Za-z_]"
                }),
                'W' => out.push_str(if in_class { "\\W" } else { "[^0-9A-Za-z_]" }),
                'h' => out.push_str(if in_class { "\\t " } else { "[\\t ]" }),
                'H' => out.push_str(if in_class { "\\H" } else { "[^\\t ]" }),
                'Z' => out.push('$'),
                'e' => out.push_str("\\x1B"),
                'a' => out.push_str("\\x07"),
                'c' if i + 2 < chars.len() => {
                    let ctl = (chars[i + 2].to_ascii_uppercase() as u32) ^ 0x40;
                    out.push_str(&format!("\\x{{{:X}}}", ctl));
                    i += 3;
                    continue;
                }
                '0'..='9' => {
                    // octal or backreference
                    let mut j = i + 1;
                    let mut digits = String::new();
                    while j < chars.len() && chars[j].is_ascii_digit() && digits.len() < 3 {
                        digits.push(chars[j]);
                        j += 1;
                    }
                    let all_octal = digits.chars().all(|d| ('0'..='7').contains(&d));
                    if n == '0' || (digits.len() >= 2 && all_octal) {
                        let v = u32::from_str_radix(&digits, 8).unwrap_or(0);
                        out.push_str(&format!("\\x{{{:X}}}", v));
                        i = j;
                        continue;
                    }
                    // single-digit backreference
                    out.push('\\');
                    out.push(n);
                    i += 2;
                    continue;
                }
                'x' => {
                    // \xHH or \x{...}: copy as-is
                    out.push_str("\\x");
                    i += 2;
                    if i < chars.len() && chars[i] == '{' {
                        while i < chars.len() {
                            out.push(chars[i]);
                            if chars[i] == '}' {
                                i += 1;
                                break;
                            }
                            i += 1;
                        }
                    } else {
                        let mut k = 0;
                        while i < chars.len() && k < 2 && chars[i].is_ascii_hexdigit() {
                            out.push(chars[i]);
                            i += 1;
                            k += 1;
                        }
                        if k == 0 {
                            out.push_str("00");
                        }
                    }
                    continue;
                }
                'b' | 'B' if !in_class => {
                    out.push('\\');
                    out.push(n);
                }
                'b' if in_class => out.push_str("\\x08"),
                'A' | 'z' | 'n' | 't' | 'r' | 'f' | 'v' | 'p' | 'P' | 'G' | 'K' => {
                    out.push('\\');
                    out.push(n);
                }
                c2 if c2.is_ascii_alphanumeric() => {
                    out.push('\\');
                    out.push(c2);
                }
                c2 => push_literal(&mut out, c2, in_class),
            }
            i += 2;
            continue;
        }
        if in_class {
            match c {
                ']' if i > class_start => {
                    in_class = false;
                    out.push(']');
                }
                '[' => {
                    if i + 1 < chars.len() && chars[i + 1] == ':' {
                        // POSIX class: copy through ":]"
                        let rest: String = chars[i..].iter().collect();
                        if let Some(end) = rest.find(":]") {
                            out.push_str(&rest[..end + 2]);
                            i += rest[..end + 2].chars().count();
                            continue;
                        }
                    }
                    out.push_str("\\[");
                }
                '&' | '~' => {
                    out.push('\\');
                    out.push(c);
                }
                '-' if i + 1 < chars.len() && chars[i + 1] == '-' => {
                    out.push_str("\\-");
                }
                _ => out.push(c),
            }
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_class = true;
                out.push('[');
                i += 1;
                if i < chars.len() && chars[i] == '^' {
                    out.push('^');
                    i += 1;
                }
                // a leading ']' is literal
                if i < chars.len() && chars[i] == ']' {
                    out.push_str("\\]");
                    i += 1;
                }
                class_start = i;
                continue;
            }
            '{' => {
                if let Some(end) = is_valid_quantifier(&chars, i) {
                    for ch in &chars[i..=end] {
                        out.push(*ch);
                    }
                    i = end + 1;
                    continue;
                }
                out.push_str("\\{");
            }
            '}' => out.push_str("\\}"),
            '#' => out.push_str("\\#"),
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

type Cache = Mutex<HashMap<(String, bool), Option<Arc<Regex>>>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Compile a Perl regex (cached).  Returns `None` if it can't be translated.
pub fn compile(perl: &str, case_insensitive: bool) -> Option<Arc<Regex>> {
    let key = (perl.to_string(), case_insensitive);
    if let Some(r) = cache().lock().unwrap().get(&key) {
        return r.clone();
    }
    let mut pat = translate(perl);
    if case_insensitive {
        pat = format!("(?i){}", pat);
    }
    let compiled = fancy_regex::RegexBuilder::new(&pat)
        .backtrack_limit(2_000_000)
        .build()
        .ok()
        .map(Arc::new);
    if compiled.is_none() {
        eprintln!("rcloc: warning: unable to compile regex '{}'", perl);
    }
    cache().lock().unwrap().insert(key, compiled.clone());
    compiled
}

/// Compile or panic (for patterns hard-coded in rcloc itself).
pub fn re(perl: &str) -> Arc<Regex> {
    compile(perl, false).unwrap_or_else(|| panic!("bad internal regex {}", perl))
}
pub fn rei(perl: &str) -> Arc<Regex> {
    compile(perl, true).unwrap_or_else(|| panic!("bad internal regex {}", perl))
}

/// Split a Perl line into (body, trailing newline) so that Perl's `$`
/// (end of string or before a final newline) behaves like `$` on the body.
pub fn split_nl(line: &str) -> (&str, &str) {
    if let Some(b) = line.strip_suffix('\n') {
        (b, "\n")
    } else {
        (line, "")
    }
}

/// `$line =~ m/re/` with Perl newline semantics.
pub fn is_match(re: &Regex, line: &str) -> bool {
    let (b, _) = split_nl(line);
    re.is_match(b).unwrap_or(false)
}

/// Result of a successful match: value of `$1` (None = undef).
pub type G1 = Option<String>;

fn g1_of(c: &Captures<'_, str>) -> G1 {
    c.get(1).map(|m| m.as_str().to_string())
}

/// `m/re/` returning `Some($1)` on success.
pub fn match_g1(re: &Regex, line: &str) -> Option<G1> {
    let (b, _) = split_nl(line);
    match re.captures(b) {
        Ok(Some(c)) => Some(g1_of(&c)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub enum Repl<'a> {
    /// literal replacement text
    Lit(&'a str),
    /// text with `$N` references to capture groups
    Groups(&'a str),
}

fn expand(repl: Repl, caps: &Captures<'_, str>, out: &mut String) {
    match repl {
        Repl::Lit(s) => out.push_str(s),
        Repl::Groups(s) => {
            let b = s.as_bytes();
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'$' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                    let mut j = i + 1;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                    let n: usize = s[i + 1..j].parse().unwrap_or(0);
                    if let Some(m) = caps.get(n) {
                        out.push_str(m.as_str());
                    }
                    i = j;
                } else {
                    let ch = s[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
    }
}

/// `$line =~ s/re/repl/` (global if `global`).  Returns `Some($1)` of the
/// last successful match, or None if nothing matched.
pub fn subst(re: &Regex, line: &mut String, repl: Repl, global: bool) -> Option<G1> {
    let (body, nl) = split_nl(line);
    let mut out = String::with_capacity(body.len());
    let mut last = 0usize;
    let mut g1: Option<G1> = None;
    let mut pos = 0usize;
    while pos <= body.len() {
        let caps = match re.captures_from_pos(body, pos) {
            Ok(Some(c)) => c,
            _ => break,
        };
        let m = caps.get(0).unwrap();
        out.push_str(&body[last..m.start()]);
        expand(repl, &caps, &mut out);
        last = m.end();
        g1 = Some(g1_of(&caps));
        if !global {
            break;
        }
        if m.end() == m.start() {
            // advance one char to avoid infinite loop on empty matches
            if m.end() >= body.len() {
                break;
            }
            let ch = body[m.end()..].chars().next().unwrap();
            out.push_str(&body[m.end()..m.end() + ch.len_utf8()]);
            last = m.end() + ch.len_utf8();
            pos = last;
        } else {
            pos = m.end();
        }
    }
    g1.as_ref()?;
    out.push_str(&body[last..]);
    out.push_str(nl);
    *line = out;
    g1
}

/// Perl's `split(/(re)/, $s)`: returns fields, including captured
/// separators, with trailing empty fields removed.
pub fn split_keep(re: &Regex, s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut last = 0;
    let mut pos = 0;
    while pos <= s.len() {
        let caps = match re.captures_from_pos(s, pos) {
            Ok(Some(c)) => c,
            _ => break,
        };
        let m = caps.get(0).unwrap();
        if m.end() == m.start() {
            // Perl split never matches empty at pos 0; skip empty matches
            if m.end() >= s.len() {
                break;
            }
            pos = m.end() + s[m.end()..].chars().next().unwrap().len_utf8();
            continue;
        }
        out.push(s[last..m.start()].to_string());
        for gi in 1..caps.len() {
            if let Some(g) = caps.get(gi) {
                out.push(g.as_str().to_string());
            } else {
                out.push(String::new());
            }
        }
        last = m.end();
        pos = m.end();
    }
    out.push(s[last..].to_string());
    while out.last().map(|x| x.is_empty()).unwrap_or(false) {
        out.pop();
    }
    out
}

/// Perl's `split("\n", $s)`.
pub fn split_newlines(s: &str) -> Vec<String> {
    let mut v: Vec<String> = s.split('\n').map(|x| x.to_string()).collect();
    while v.last().map(|x| x.is_empty()).unwrap_or(false) {
        v.pop();
    }
    v
}

/// Perl ASCII whitespace test for `^\s*$`.
pub fn is_blank(line: &str) -> bool {
    line.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_basics() {
        assert!(compile(r"^\s*\47", false).unwrap().is_match("  '").unwrap());
        assert!(
            compile(r"^\s*{-#", false)
                .unwrap()
                .is_match(" {-# x")
                .unwrap()
        );
        assert!(compile(r"\{[^$]", false).unwrap().is_match("{a").unwrap());
        assert!(
            compile(r"^\s*\x{c2ab}{3}", false)
                .unwrap()
                .is_match("\u{c2ab}\u{c2ab}\u{c2ab}")
                .unwrap()
        );
        assert!(
            compile(r"(?<!\:\:)\bbegin\b", true)
                .unwrap()
                .is_match("BEGIN")
                .unwrap()
        );
        assert!(
            compile(r"[[:alpha:]]", false)
                .unwrap()
                .is_match("a")
                .unwrap()
        );
        assert!(
            compile(r"(['\x22])(.*?)\1", false)
                .unwrap()
                .is_match("'a'")
                .unwrap()
        );
    }

    #[test]
    fn subst_semantics() {
        let r = re(r"#.*$");
        let mut s = "x = 1 # hi\n".to_string();
        assert!(subst(&r, &mut s, Repl::Lit(""), true).is_some());
        assert_eq!(s, "x = 1 \n");
        let r = re(r"(a)(b)?");
        let mut s = "zab".to_string();
        assert_eq!(
            subst(&r, &mut s, Repl::Groups("[$2$1]"), false),
            Some(Some("a".into()))
        );
        assert_eq!(s, "z[ba]");
    }

    #[test]
    fn split_semantics() {
        let r = re(r#"(\(\*|\*\)|".*?")"#);
        assert_eq!(
            split_keep(&r, "a (* b *) c"),
            vec!["a ", "(*", " b ", "*)", " c"]
        );
        assert_eq!(split_newlines("a\n\nb\n\n"), vec!["a", "", "b"]);
    }
}
