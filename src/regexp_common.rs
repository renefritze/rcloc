//! Hand-written equivalents of the Regexp::Common comment regexes that cloc
//! uses through `call_regexp_common`.  Each function removes every
//! (non-overlapping, leftmost-first) match of the corresponding Perl regex
//! from `text`, exactly like `$text =~ s/$RE{comment}{LANG}//g`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentKind {
    C,
    Cpp,
    Html,
    Pascal,
    Smalltalk,
}

impl CommentKind {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "C" => CommentKind::C,
            "C++" | "C#" | "Java" | "JavaScript" | "ECMAScript" => CommentKind::Cpp,
            "HTML" => CommentKind::Html,
            "Pascal" => CommentKind::Pascal,
            "Smalltalk" => CommentKind::Smalltalk,
            _ => return None,
        })
    }
}

fn find(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Remove matches of the comment regex for `kind` from `text`.
pub fn strip(kind: CommentKind, text: &str) -> String {
    let b = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    // once a "from_to" search fails, no later opener can succeed either
    let mut block_possible = true;
    let mut eol_possible = true;
    while i < b.len() {
        let c = b[i];
        let matched_end: Option<usize> = match kind {
            CommentKind::C | CommentKind::Cpp => {
                let mut r = None;
                if kind == CommentKind::Cpp
                    && eol_possible
                    && c == b'/'
                    && b.get(i + 1) == Some(&b'/')
                {
                    match b[i + 2..].iter().position(|&x| x == b'\n') {
                        Some(p) => r = Some(i + 2 + p + 1),
                        None => eol_possible = false,
                    }
                }
                if r.is_none() && block_possible && c == b'/' && b.get(i + 1) == Some(&b'*') {
                    match find(b, i + 2, b"*/") {
                        Some(p) => r = Some(p + 2),
                        None => block_possible = false,
                    }
                }
                r
            }
            CommentKind::Html => {
                if c == b'<' && b.get(i + 1) == Some(&b'!') {
                    html_comment_end(b, i + 2)
                } else {
                    None
                }
            }
            CommentKind::Pascal => {
                let open = if c == b'{' {
                    Some(i + 1)
                } else if c == b'(' && b.get(i + 1) == Some(&b'*') {
                    Some(i + 2)
                } else {
                    None
                };
                match open {
                    Some(start) if block_possible => {
                        let mut j = start;
                        let mut end = None;
                        while j < b.len() {
                            if b[j] == b'}' {
                                end = Some(j + 1);
                                break;
                            }
                            if b[j] == b'*' && b.get(j + 1) == Some(&b')') {
                                end = Some(j + 2);
                                break;
                            }
                            j += 1;
                        }
                        if end.is_none() {
                            block_possible = false;
                        }
                        end
                    }
                    _ => None,
                }
            }
            CommentKind::Smalltalk => {
                if c == b'"' && block_possible {
                    match b[i + 1..].iter().position(|&x| x == b'"') {
                        Some(p) => Some(i + 1 + p + 1),
                        None => {
                            block_possible = false;
                            None
                        }
                    }
                } else {
                    None
                }
            }
        };
        match matched_end {
            Some(e) => i = e,
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `<!(?:--[^-]*(?:-[^-]+)*--\s*)*>` starting after the `<!`.
fn html_comment_end(b: &[u8], mut p: usize) -> Option<usize> {
    loop {
        if p < b.len() && b[p] == b'>' {
            return Some(p + 1);
        }
        if p + 1 < b.len() && b[p] == b'-' && b[p + 1] == b'-' {
            let close = find(b, p + 2, b"--")?;
            p = close + 2;
            while p < b.len() && matches!(b[p], b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C) {
                p += 1;
            }
            continue;
        }
        return None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_and_cpp() {
        assert_eq!(strip(CommentKind::C, "a /* x */ b /* y"), "a  b /* y");
        assert_eq!(
            strip(CommentKind::Cpp, "a // c\n\nb /* x\n y */ z\n"),
            "a \nb  z\n"
        );
        assert_eq!(strip(CommentKind::Cpp, "a // c"), "a // c");
    }

    #[test]
    fn html_pascal_smalltalk() {
        assert_eq!(
            strip(CommentKind::Html, "a<!-- x -->b<!DOCTYPE html>"),
            "ab<!DOCTYPE html>"
        );
        assert_eq!(strip(CommentKind::Html, "<!>x"), "x");
        assert_eq!(
            strip(CommentKind::Pascal, "a { x } b (* y *) c { z *) d"),
            "a  b  c  d"
        );
        assert_eq!(strip(CommentKind::Smalltalk, "a \"c\" b \"d"), "a  b \"d");
    }
}
