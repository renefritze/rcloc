//! Language definitions: built-in tables (extracted from cloc) and cloc's
//! `--read-lang-def` / `--force-lang-def` / `--write-lang-def` file format.

use crate::filters::{Filter, Pipeline};
use crate::perlre;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

static BUILTIN: &str = include_str!("../data/languages.json");

#[derive(Deserialize)]
struct Raw {
    by_extension: HashMap<String, String>,
    by_script: HashMap<String, String>,
    by_filename: HashMap<String, String>,
    by_prefix: HashMap<String, String>,
    filters: HashMap<String, Vec<Vec<String>>>,
    eol_continuation: HashMap<String, String>,
    not_code_extension: Vec<String>,
    not_code_filename: Vec<String>,
    scale_factor: HashMap<String, f64>,
}

#[derive(Debug)]
pub struct Language {
    #[allow(dead_code)]
    pub name: String,
    pub filters: Vec<(String, Vec<String>)>,
    pub eol: Option<String>,
    pipeline: OnceLock<Arc<Pipeline>>,
}

impl Language {
    fn new(name: &str) -> Self {
        Language {
            name: name.to_string(),
            filters: Vec::new(),
            eol: None,
            pipeline: OnceLock::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct LangDb {
    pub langs: BTreeMap<String, Language>,
    pub by_extension: HashMap<String, String>,
    pub by_script: HashMap<String, String>,
    pub by_filename: HashMap<String, String>,
    pub by_prefix: HashMap<String, String>,
    pub not_code_extension: HashSet<String>,
    pub not_code_filename: HashSet<String>,
    pub scale: HashMap<String, f64>,
    script_langs: HashSet<String>,
}

impl LangDb {
    pub fn builtin() -> LangDb {
        let raw: Raw = serde_json::from_str(BUILTIN).expect("embedded language data");
        let mut db = LangDb {
            by_extension: raw.by_extension,
            by_script: raw.by_script,
            by_filename: raw.by_filename,
            by_prefix: raw.by_prefix,
            not_code_extension: raw.not_code_extension.into_iter().collect(),
            not_code_filename: raw.not_code_filename.into_iter().collect(),
            scale: raw.scale_factor,
            ..Default::default()
        };
        for (name, fl) in raw.filters {
            let mut l = Language::new(&name);
            l.filters = fl
                .into_iter()
                .filter(|f| !f.is_empty())
                .map(|mut f| (f.remove(0), f))
                .collect();
            l.eol = raw.eol_continuation.get(&name).cloned();
            db.langs.insert(name, l);
        }
        db.finish();
        db
    }

    fn finish(&mut self) {
        self.script_langs = self.by_script.values().cloned().collect();
    }

    pub fn is_known(&self, lang: &str) -> bool {
        self.langs.contains_key(lang)
    }

    pub fn has_filters(&self, lang: &str) -> bool {
        self.langs
            .get(lang)
            .map(|l| !l.filters.is_empty())
            .unwrap_or(false)
    }

    /// Map a case-insensitive language name to its canonical spelling.
    pub fn canonical(&self, lang: &str) -> Option<String> {
        let lc = lang.to_lowercase();
        self.langs.keys().find(|k| k.to_lowercase() == lc).cloned()
    }

    pub fn scale_of(&self, lang: &str) -> f64 {
        self.scale.get(lang).copied().unwrap_or(1.0)
    }

    pub fn pipeline(&self, lang: &str) -> Option<Arc<Pipeline>> {
        let l = self.langs.get(lang)?;
        Some(
            l.pipeline
                .get_or_init(|| {
                    let filters = l
                        .filters
                        .iter()
                        .filter_map(|(n, a)| Filter::build(n, a))
                        .collect();
                    Arc::new(Pipeline {
                        filters,
                        eol: l.eol.as_deref().and_then(|e| perlre::compile(e, true)),
                        is_script: self.script_langs.contains(lang),
                        is_cobol: lang == "COBOL",
                        is_xpp: lang == "X++",
                    })
                })
                .clone(),
        )
    }

    /// Parse a cloc language definition file.  With `merge`, languages that
    /// are already known are left untouched (cloc's --read-lang-def);
    /// otherwise the database is replaced (--force-lang-def).
    pub fn load_lang_def(&mut self, text: &str, merge: bool, fname: &str) -> Result<(), String> {
        if !merge {
            *self = LangDb::default();
        }
        let mut language = String::new();
        let mut known = false;
        for (n, raw) in text.lines().enumerate() {
            let line = raw.trim_end_matches('\r');
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if !line.starts_with(char::is_whitespace) {
                language = line.trim_end().to_string();
                known = merge && self.scale.contains_key(&language);
                if !known {
                    self.langs
                        .entry(language.clone())
                        .or_insert_with(|| Language::new(&language));
                }
                continue;
            }
            if language.is_empty() {
                return Err(format!(
                    "Missing computer language name, line {} of {}",
                    n + 1,
                    fname
                ));
            }
            let mut it = trimmed.splitn(2, char::is_whitespace);
            let key = it.next().unwrap_or("");
            let rest = it.next().unwrap_or("").trim();
            if known {
                continue;
            }
            match key {
                "filter" => {
                    let mut p = rest.splitn(2, char::is_whitespace);
                    let fname_ = p.next().unwrap_or("").to_string();
                    let args_s = p.next().unwrap_or("").trim();
                    let args: Vec<String> = match fname_.as_str() {
                        "remove_matches"
                        | "remove_inline"
                        | "call_regexp_common"
                        | "remove_above"
                        | "remove_below"
                        | "remove_haskell_comments" => {
                            if args_s.is_empty() {
                                vec![]
                            } else {
                                vec![args_s.to_string()]
                            }
                        }
                        "replace_regex" => {
                            let mut q = args_s.splitn(2, char::is_whitespace);
                            let a = q.next().unwrap_or("").to_string();
                            let b = q.next().unwrap_or("").trim().to_string();
                            vec![a, b]
                        }
                        "replace_between_regex" => {
                            let mut q = args_s.splitn(3, char::is_whitespace);
                            let a = q.next().unwrap_or("").to_string();
                            let b = q.next().unwrap_or("").to_string();
                            let r = q.next().unwrap_or("").trim().to_string();
                            // optional trailing multiline flag
                            let (r, ml) = match r.rsplit_once(char::is_whitespace) {
                                Some((x, y)) if (y == "0" || y == "1") && !x.trim().is_empty() => {
                                    (x.trim().to_string(), Some(y.to_string()))
                                }
                                _ => (r, None),
                            };
                            let mut v = vec![a, b, r];
                            v.extend(ml);
                            v
                        }
                        _ => args_s.split_whitespace().map(|s| s.to_string()).collect(),
                    };
                    self.langs
                        .get_mut(&language)
                        .unwrap()
                        .filters
                        .push((fname_, args));
                }
                "extension" => {
                    if let Some(prev) = self.by_extension.get(rest) {
                        if prev != &language {
                            return Err(format!(
                                "File extension collision:  {} maps to languages '{}' and '{}'\nEdit {} and remove {} from one of these two language definitions.",
                                rest, prev, language, fname, rest
                            ));
                        }
                    }
                    self.by_extension.insert(rest.to_string(), language.clone());
                }
                "filename" => {
                    self.by_filename.insert(rest.to_string(), language.clone());
                }
                "script_exe" => {
                    self.by_script.insert(rest.to_string(), language.clone());
                }
                "3rd_gen_scale" => {
                    self.scale
                        .insert(language.clone(), rest.parse().unwrap_or(1.0));
                }
                "end_of_line_continuation" => {
                    self.langs.get_mut(&language).unwrap().eol = Some(rest.to_string());
                }
                _ => {
                    return Err(format!(
                        "Unexpected data line {} of {}:\n{}",
                        n + 1,
                        fname,
                        line
                    ));
                }
            }
        }
        self.finish();
        Ok(())
    }

    /// Produce a cloc-format language definition file.
    pub fn write_lang_def(&self) -> String {
        let mut out = String::new();
        for (name, l) in &self.langs {
            if name.contains("Brain") || name == "(unknown)" {
                continue;
            }
            out.push_str(name);
            out.push('\n');
            for (f, args) in &l.filters {
                out.push_str("    filter ");
                out.push_str(f);
                for a in args {
                    out.push(' ');
                    out.push_str(a);
                }
                out.push('\n');
            }
            let mut exts: Vec<&String> = self
                .by_extension
                .iter()
                .filter(|(_, v)| *v == name)
                .map(|(k, _)| k)
                .collect();
            exts.sort();
            for e in exts {
                out.push_str(&format!("    extension {}\n", e));
            }
            let mut fns: Vec<&String> = self
                .by_filename
                .iter()
                .filter(|(_, v)| *v == name)
                .map(|(k, _)| k)
                .collect();
            fns.sort();
            for f in fns {
                out.push_str(&format!("    filename {}\n", f));
            }
            let mut ss: Vec<&String> = self
                .by_script
                .iter()
                .filter(|(_, v)| *v == name)
                .map(|(k, _)| k)
                .collect();
            ss.sort();
            for s in ss {
                out.push_str(&format!("    script_exe {}\n", s));
            }
            out.push_str(&format!("    3rd_gen_scale {:.2}\n", self.scale_of(name)));
            if let Some(e) = &l.eol {
                out.push_str(&format!("    end_of_line_continuation {}\n", e));
            }
        }
        out
    }

    /// Extensions per language, as shown by --show-lang.
    pub fn extensions_of(&self, lang: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .by_extension
            .iter()
            .filter(|(_, l)| *l == lang)
            .map(|(e, _)| e.clone())
            .collect();
        // extensions shared by several languages ("A/B") also belong to each
        for (e, multi) in &self.by_extension {
            if multi.contains('/')
                && !self.langs.contains_key(multi)
                && multi.split('/').any(|p| p == lang)
            {
                v.push(e.clone());
            }
        }
        v.sort();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_patterns_compile() {
        let db = LangDb::builtin();
        assert!(db.langs.len() > 400);
        for name in db.langs.keys() {
            let p = db.pipeline(name).unwrap();
            let want = db.langs[name].filters.len();
            assert_eq!(
                p.filters.len(),
                want,
                "filters failed to build for {}",
                name
            );
        }
    }

    #[test]
    fn lang_def_roundtrip() {
        let db = LangDb::builtin();
        let txt = db.write_lang_def();
        let mut db2 = LangDb::builtin();
        db2.load_lang_def(&txt, false, "x").unwrap();
        assert_eq!(db2.by_extension.get("rs").map(|s| s.as_str()), Some("Rust"));
        assert_eq!(db2.langs["Python"].filters, db.langs["Python"].filters);
    }
}
