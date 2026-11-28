//! Report generation: a close port of cloc's `generate_report` so the text,
//! CSV, Markdown, JSON, YAML and XML outputs have the same layout.

use crate::filters::Counts;
use std::collections::BTreeMap;

pub const URL: &str = "github.com/renefritze/rcloc-gui";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Style {
    Csv,
    Json,
    Md,
    Txt,
    Xml,
    Yaml,
}

impl Style {
    pub fn ext(&self) -> &'static str {
        match self {
            Style::Csv => "csv",
            Style::Json => "json",
            Style::Md => "md",
            Style::Txt => "txt",
            Style::Xml => "xml",
            Style::Yaml => "yaml",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ReportOpts {
    pub opt_3: bool,
    pub by_percent: String,
    pub total: bool,
    pub hide_rate: bool,
    pub sum_one: bool,
    pub by_file_by_lang: bool,
    pub csv_delimiter: Option<String>,
    pub report_file: Option<String>,
    pub xsl: Option<String>,
}

/// One row of a report.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub n_files: u64,
    pub counts: Counts,
    /// language of the file in by-file reports
    pub lang: Option<String>,
    pub scale: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReportType {
    ByLanguage,
    ByFile,
}

/// Perl's default number stringification (%.15g).
pub fn perl_num(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if !v.is_finite() {
        return if v.is_nan() {
            "NaN".into()
        } else if v > 0.0 {
            "Inf".into()
        } else {
            "-Inf".into()
        };
    }
    let e = format!("{:.14e}", v);
    let (mant, exp) = e.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if (-5..15).contains(&exp) {
        let decimals = (14 - exp).max(0) as usize;
        let s = format!("{:.*}", decimals, v);
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    } else {
        let m = mant.trim_end_matches('0').trim_end_matches('.');
        format!("{}e{}{:02}", m, if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// State shared across the reports of one run (cloc's
/// $ALREADY_SHOWED_HEADER and $ALREADY_SHOWED_XML_SECTION).
#[derive(Default)]
pub struct Reporter {
    pub showed_header: bool,
    pub showed_xml_section: bool,
}

fn denominator(method: &str, c: &Counts) -> f64 {
    let (code, cm, b) = (c.code as f64, c.comment as f64, c.blank as f64);
    match method {
        "c" => code,
        "cm" => code + cm,
        "cmb" => code + cm + b,
        "cb" => code + b,
        _ => 0.0,
    }
}

impl Reporter {
    #[allow(clippy::too_many_arguments)]
    pub fn generate(
        &mut self,
        elapsed: f64,
        rtype: ReportType,
        rows: &[Row],
        style: Style,
        o: &ReportOpts,
    ) -> Vec<String> {
        let by_file = rtype == ReportType::ByFile;
        let by_lang = rtype == ReportType::ByLanguage;
        let delim = match style {
            Style::Md => "|".to_string(),
            _ => o.csv_delimiter.clone().unwrap_or_else(|| ",".into()),
        };
        let mut results: Vec<String> = Vec::new();
        let mut sum = Counts::default();
        let mut sum_files = 0u64;
        let mut max_len = 0usize;
        for r in rows {
            sum_files += r.n_files;
            sum.add(&r.counts);
            max_len = max_len.max(r.name.chars().count());
        }
        let off = max_len.saturating_sub(17);
        let sum_lines = sum.total();
        let elapsed = if elapsed > 0.0 { elapsed } else { 0.5 };
        let (mut s0, mut s1, mut s2, mut s3) = (23usize, 13usize, 9usize, 17usize);
        if !o.opt_3 {
            s1 = 19;
            s2 = 14;
            s3 = 27;
        }
        s0 += off;
        s1 += off;
        s3 += off;
        let _ = &mut s2;
        let txt = style == Style::Txt || style == Style::Md;
        let pct = o.by_percent.as_str();
        let mut hyphen = "-".repeat(79 + off);
        if !o.opt_3 && 68 + off > 79 {
            hyphen = "-".repeat(68 + off);
        }
        let first_column = if by_lang { "Language" } else { "File" };
        let mut header_line = format!("{} v {}", URL, VERSION);
        if !o.hide_rate {
            header_line.push_str(&format!(
                "  T={:.2} s ({:.1} files/s, {:.1} lines/s)",
                elapsed,
                sum_files as f64 / elapsed,
                sum_lines as f64 / elapsed
            ));
        }

        match style {
            Style::Xml | Style::Yaml | Style::Json => {
                if !self.showed_header {
                    if o.by_file_by_lang && style == Style::Json {
                        results.push("{ \"by_file\" : ".into());
                    }
                    results.push(self.structured_header(style, elapsed, sum_files, sum_lines, o));
                }
                if style == Style::Xml {
                    results.push(if by_file {
                        "<files>".into()
                    } else {
                        "<languages>".into()
                    });
                }
            }
            _ => {
                if style == Style::Csv {
                    header_line = header_line.replacen(',', "", 1);
                }
                if style == Style::Txt {
                    if self.showed_header {
                        results.push(String::new());
                    } else {
                        results.push(header_line.clone());
                        self.showed_header = true;
                    }
                    results.push(hyphen.clone());
                }
            }
        }

        if txt {
            let mut dl = if !o.opt_3 && by_file {
                format!("{:<w$} ", first_column, w = s1 - 11)
            } else {
                format!("{:<w$} ", first_column, w = s1)
            };
            dl.push_str(&format!(
                "{:>w$} ",
                if by_file { " " } else { "files" },
                w = s2
            ));
            let p = if pct.is_empty() { "" } else { " %" };
            dl.push_str(&format!(
                "{:>w$} {:>w$} {:>w$}",
                format!("blank{}", p),
                format!("comment{}", p),
                format!("code{}", p),
                w = s2
            ));
            if o.total {
                dl.push_str(&format!(" {:>w$}", "Total", w = s2));
            }
            if o.opt_3 {
                dl.push_str(&format!(" {:>8}   {:>14}", "scale", "3rd gen. equiv"));
            }
            if style == Style::Md {
                let cols: Vec<String> = if dl.contains(" %") {
                    dl.replace(" %", "_%")
                        .split_whitespace()
                        .map(|w| w.replace("_%", " %"))
                        .collect()
                } else {
                    dl.split_whitespace().map(|s| s.to_string()).collect()
                };
                let mut hy = vec!["-------:".to_string(); cols.len()];
                hy[0] = ":-------".into();
                results.push(cols.join("|"));
                results.push(hy.join("|"));
            } else {
                results.push(dl);
                results.push(hyphen.clone());
            }
        }
        if style == Style::Csv {
            let mut h2 = if by_file {
                format!("language{d}filename", d = delim)
            } else {
                format!("files{d}language", d = delim)
            };
            h2.push_str(&format!("{d}blank{d}comment{d}code", d = delim));
            if o.total {
                h2.push_str(&format!("{}total", delim));
            }
            if o.opt_3 {
                h2.push_str(&format!("{d}scale{d}3rd gen. equiv", d = delim));
            }
            h2.push_str(&format!("{}\"{}\"", delim, header_line));
            results.push(h2);
        }

        let mut sorted: Vec<&Row> = rows.iter().collect();
        sorted.sort_by(|a, b| {
            b.counts
                .code
                .cmp(&a.counts.code)
                .then_with(|| a.name.as_bytes().cmp(b.name.as_bytes()))
        });
        let mut sum_scaled = 0f64;
        let mut xml_langs: std::collections::BTreeSet<String> = Default::default();
        let (q, open_b, c) = if style == Style::Json {
            ("\"", "{", ",")
        } else {
            ("", "", "")
        };
        let pcts = |r: &Counts| -> (f64, f64, f64) {
            if pct == "t" {
                (
                    if sum.blank > 0 {
                        r.blank as f64 / sum.blank as f64 * 100.0
                    } else {
                        0.0
                    },
                    if sum.comment > 0 {
                        r.comment as f64 / sum.comment as f64 * 100.0
                    } else {
                        0.0
                    },
                    if sum.code > 0 {
                        r.code as f64 / sum.code as f64 * 100.0
                    } else {
                        0.0
                    },
                )
            } else {
                let den = denominator(pct, r);
                if den > 0.0 {
                    (
                        r.blank as f64 / den * 100.0,
                        r.comment as f64 / den * 100.0,
                        r.code as f64 / den * 100.0,
                    )
                } else {
                    (0.0, 0.0, 0.0)
                }
            }
        };
        for r in sorted {
            let factor = r.scale;
            let scaled = factor * r.counts.code as f64;
            let mut name = r.name.clone();
            if by_file {
                match style {
                    Style::Xml => name = xml_metachars(&name),
                    Style::Yaml => name = name.replace('\'', "0x27"),
                    Style::Json => name = name.replace('"', "0x2b"),
                    Style::Txt => {}
                    _ => name = name.replace('\'', "\\'").replace('"', "\\\""),
                }
            }
            let row_total = r.counts.total();
            match style {
                Style::Txt => {
                    let mut dl = if by_file {
                        format!("{:<w$} ", name, w = s0)
                    } else {
                        format!("{:<w$} ", name, w = s3)
                    };
                    if !by_file {
                        dl.push_str(&format!("{:>6} ", r.n_files));
                    }
                    if !pct.is_empty() {
                        let (b, cm, cd) = pcts(&r.counts);
                        dl.push_str(&format!("{:>14.2} {:>14.2}  {:>13.2}", b, cm, cd));
                    } else {
                        dl.push_str(&format!(
                            "{:>w$} {:>w$} {:>w$}",
                            r.counts.blank,
                            r.counts.comment,
                            r.counts.code,
                            w = s2
                        ));
                    }
                    if o.total {
                        dl.push_str(&format!(" {:>w$}", row_total, w = s2));
                    }
                    if o.opt_3 {
                        dl.push_str(&format!(" x {:>6.2} = {:>14.2}", factor, scaled));
                    }
                    results.push(dl);
                }
                Style::Xml => {
                    let mut dl = format!("name=\"{}\" ", name);
                    if !by_file {
                        dl.push_str(&format!("files_count=\"{}\" ", r.n_files));
                    }
                    if !pct.is_empty() {
                        let (b, cm, cd) = pcts(&r.counts);
                        dl.push_str(&format!(
                            "blank=\"{:.2}\" comment=\"{:.2}\" code=\"{:.2}\" ",
                            b, cm, cd
                        ));
                    } else {
                        dl.push_str(&format!(
                            "blank=\"{}\" comment=\"{}\" code=\"{}\" ",
                            r.counts.blank, r.counts.comment, r.counts.code
                        ));
                    }
                    if o.total {
                        dl.push_str(&format!("total=\"{}\" ", row_total));
                    }
                    if o.opt_3 {
                        dl.push_str(&format!(
                            "factor=\"{:.2}\" scaled=\"{:.2}\" ",
                            factor, scaled
                        ));
                    }
                    if let Some(l) = &r.lang {
                        xml_langs.insert(l.clone());
                        dl.push_str(&format!(" language=\"{}\" ", l));
                    }
                    results.push(format!(
                        "  <{} {}/>",
                        if by_file { "file" } else { "language" },
                        dl
                    ));
                }
                Style::Yaml | Style::Json => {
                    if style == Style::Yaml {
                        results.push(format!("'{}' :{}", name, open_b));
                    } else {
                        results.push(format!("{q}{}{q} :{}", name, open_b, q = q));
                    }
                    if !by_file {
                        results.push(format!("  {q}nFiles{q}: {}{c}", r.n_files, q = q, c = c));
                    }
                    if !pct.is_empty() {
                        let (b, cm, cd) = pcts(&r.counts);
                        results.push(format!("  {q}blank_pct{q}: {:.2}{c}", b, q = q, c = c));
                        results.push(format!("  {q}comment_pct{q}: {:.2}{c}", cm, q = q, c = c));
                        results.push(format!("  {q}code_pct{q}: {:.2}{c}", cd, q = q, c = c));
                    } else {
                        results.push(format!(
                            "  {q}blank{q}: {}{c}",
                            r.counts.blank,
                            q = q,
                            c = c
                        ));
                        results.push(format!(
                            "  {q}comment{q}: {}{c}",
                            r.counts.comment,
                            q = q,
                            c = c
                        ));
                        results.push(format!("  {q}code{q}: {}{c}", r.counts.code, q = q, c = c));
                    }
                    if o.total {
                        results.push(format!("  {q}total{q}: {}{c}", row_total, q = q, c = c));
                    }
                    if by_file {
                        results.push(format!(
                            "  {q}language{q}: {q}{}{q}{c}",
                            r.lang.clone().unwrap_or_default(),
                            q = q,
                            c = c
                        ));
                    }
                    if o.opt_3 {
                        results.push(format!(
                            "  {q}scaled{q}: {}{c}",
                            perl_num(scaled),
                            q = q,
                            c = c
                        ));
                        results.push(format!(
                            "  {q}factor{q}: {}{c}",
                            perl_num(factor),
                            q = q,
                            c = c
                        ));
                    }
                    if style == Style::Json {
                        if let Some(last) = results.last_mut() {
                            if let Some(s) = last.strip_suffix(',') {
                                *last = format!("{}}},", s);
                            }
                        }
                    }
                }
                Style::Csv | Style::Md => {
                    let extra3 = if o.opt_3 {
                        format!("{d}{}{d}{}", perl_num(factor), perl_num(scaled), d = delim)
                    } else {
                        String::new()
                    };
                    let mut s = if style == Style::Csv {
                        if by_file {
                            format!(
                                "{}{d}{}{d}",
                                r.lang.clone().unwrap_or_default(),
                                name,
                                d = delim
                            )
                        } else {
                            format!("{}{d}{}{d}", r.n_files, name, d = delim)
                        }
                    } else if by_file {
                        format!("{}{}", name, delim)
                    } else {
                        format!("{}{d}{}{d}", name, r.n_files, d = delim)
                    };
                    if !pct.is_empty() {
                        let (b, cm, cd) = pcts(&r.counts);
                        s.push_str(&format!("{:.2}{d}{:.2}{d}{:.2}{d}", b, cm, cd, d = delim));
                    } else {
                        s.push_str(&format!(
                            "{}{d}{}{d}{}",
                            r.counts.blank,
                            r.counts.comment,
                            r.counts.code,
                            d = delim
                        ));
                    }
                    if o.total {
                        s.push_str(&format!("{}{}", delim, row_total));
                    }
                    s.push_str(&extra3);
                    results.push(s);
                }
            }
            sum_scaled += scaled;
        }

        let avg_scale = if sum.code > 0 && o.opt_3 {
            format!("{:.2}", sum_scaled / sum.code as f64)
        } else {
            "1".into()
        };
        let avg_scale_f: f64 = avg_scale.parse().unwrap_or(1.0);
        match style {
            Style::Xml => {
                let mut dl = String::new();
                if !by_file {
                    dl.push_str(&format!("sum_files=\"{}\" ", sum_files));
                }
                if !pct.is_empty() {
                    let (b, cm, cd) = if pct == "t" {
                        (
                            if sum.blank > 0 { 100.0 } else { 0.0 },
                            if sum.comment > 0 { 100.0 } else { 0.0 },
                            if sum.code > 0 { 100.0 } else { 0.0 },
                        )
                    } else {
                        pcts(&sum)
                    };
                    dl.push_str(&format!(
                        "blank=\"{:.2}\" comment=\"{:.2}\" code=\"{:.2}\" ",
                        b, cm, cd
                    ));
                } else {
                    dl.push_str(&format!(
                        "blank=\"{}\" comment=\"{}\" code=\"{}\" ",
                        sum.blank, sum.comment, sum.code
                    ));
                }
                if o.total {
                    dl.push_str(&format!("total=\"{}\" ", sum_lines));
                }
                if o.opt_3 {
                    dl.push_str(&format!(
                        "factor=\"{:.2}\" scaled=\"{:.2}\" ",
                        avg_scale_f, sum_scaled
                    ));
                }
                results.push(format!("  <total {}/>", dl));
                if by_file {
                    results.push("</files>".into());
                } else {
                    for l in &xml_langs {
                        results.push(format!("  <language name=\"{}\"/>", l));
                    }
                    results.push("</languages>".into());
                }
                if !o.by_file_by_lang || self.showed_xml_section {
                    results.push("</results>".into());
                } else {
                    self.showed_xml_section = true;
                }
            }
            Style::Yaml | Style::Json => {
                results.push(format!("{q}SUM{q}: {}", open_b, q = q));
                if pct == "t" {
                    for k in ["blank", "comment", "code"] {
                        results.push(format!("  {q}{}{q}: 100.00{c}", k, q = q, c = c));
                    }
                } else {
                    results.push(format!("  {q}blank{q}: {}{c}", sum.blank, q = q, c = c));
                    results.push(format!("  {q}comment{q}: {}{c}", sum.comment, q = q, c = c));
                    results.push(format!("  {q}code{q}: {}{c}", sum.code, q = q, c = c));
                }
                if o.total {
                    results.push(format!("  {q}total{q}: {}{c}", sum_lines, q = q, c = c));
                }
                results.push(format!("  {q}nFiles{q}: {}{c}", sum_files, q = q, c = c));
                if o.opt_3 {
                    results.push(format!(
                        "  {q}scaled{q}: {}{c}",
                        perl_num(sum_scaled),
                        q = q,
                        c = c
                    ));
                    results.push(format!("  {q}factor{q}: {}{c}", avg_scale, q = q, c = c));
                }
                if style == Style::Json {
                    if let Some(last) = results.last_mut() {
                        if let Some(s) = last.strip_suffix(',') {
                            *last = format!("{}}} }}", s);
                        }
                        if o.by_file_by_lang {
                            if self.showed_header {
                                last.push_str(" }");
                            } else {
                                last.push_str(", \"by_lang\" : {");
                            }
                        }
                    }
                }
            }
            Style::Csv => {
                let mut e: Vec<String> = Vec::new();
                if by_file {
                    e.push("SUM".into());
                    e.push(String::new());
                } else {
                    e.push(sum_files.to_string());
                    e.push("SUM".into());
                }
                if !pct.is_empty() {
                    let (b, cm, cd) = if pct == "t" {
                        (100.0, 100.0, 100.0)
                    } else {
                        pcts(&sum)
                    };
                    e.push(format!("{:.2}", b));
                    e.push(format!("{:.2}", cm));
                    e.push(format!("{:.2}", cd));
                } else {
                    e.push(sum.blank.to_string());
                    e.push(sum.comment.to_string());
                    e.push(sum.code.to_string());
                }
                if o.total {
                    e.push(sum_lines.to_string());
                }
                if o.opt_3 {
                    e.push(perl_num(sum_scaled));
                    e.push(avg_scale.clone());
                }
                results.push(e.join(&delim));
            }
            Style::Txt | Style::Md => {
                let mut dl = if by_file {
                    format!("{:<w$} ", "SUM:", w = s0)
                } else {
                    format!("{:<w$} {:>w2$} ", "SUM:", sum_files, w = s1, w2 = s2)
                };
                if !pct.is_empty() {
                    let (b, cm, cd) = if pct == "t" {
                        (100.0, 100.0, 100.0)
                    } else {
                        pcts(&sum)
                    };
                    dl.push_str(&format!("{:>14.2} {:>14.2}  {:>13.2}", b, cm, cd));
                } else {
                    dl.push_str(&format!(
                        "{:>w$} {:>w$} {:>w$}",
                        sum.blank,
                        sum.comment,
                        sum.code,
                        w = s2
                    ));
                }
                if o.total {
                    dl.push_str(&format!(" {:>w$}", sum_lines, w = s2));
                }
                if o.opt_3 {
                    dl.push_str(&format!(" x {:>6.2} = {:>14.2}", avg_scale_f, sum_scaled));
                }
                let show_sum = sum_files > 1 || o.sum_one;
                if style == Style::Md {
                    let words: Vec<&str> = dl.split_whitespace().collect();
                    results.push(vec!["--------"; words.len()].join("|"));
                    if show_sum {
                        results.push(words.join("|"));
                    }
                    let mut head = vec![
                        format!("cloc|{}", header_line),
                        "--- | ---".into(),
                        String::new(),
                    ];
                    head.extend(results);
                    results = head;
                } else {
                    if show_sum {
                        results.push(hyphen.clone());
                        results.push(dl);
                    }
                    results.push(hyphen.clone());
                }
            }
        }
        self.showed_header = true;
        results
    }

    fn structured_header(
        &self,
        style: Style,
        elapsed: f64,
        n_files: u64,
        n_lines: u64,
        o: &ReportOpts,
    ) -> String {
        let fr = perl_num(n_files as f64 / elapsed);
        let lr = perl_num(n_lines as f64 / elapsed);
        let el = perl_num(elapsed);
        if style == Style::Xml {
            let mut h = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>".to_string();
            if let Some(x) = &o.xsl {
                h.push_str(&format!(
                    "\n<?xml-stylesheet type=\"text/xsl\" href=\"{}\"?>",
                    x
                ));
            }
            h.push_str("<results>\n<header>\n");
            h.push_str(&format!(
                "  <cloc_url>{}</cloc_url>\n  <cloc_version>{}</cloc_version>\n",
                URL, VERSION
            ));
            if !o.hide_rate {
                h.push_str(&format!("  <elapsed_seconds>{}</elapsed_seconds>\n", el));
            }
            h.push_str(&format!(
                "  <n_files>{}</n_files>\n  <n_lines>{}</n_lines>",
                n_files, n_lines
            ));
            if !o.hide_rate {
                h.push_str(&format!(
                    "\n  <files_per_second>{}</files_per_second>\n  <lines_per_second>{}</lines_per_second>",
                    fr, lr
                ));
            }
            if let Some(f) = &o.report_file {
                h.push_str(&format!("\n  <report_file>{}</report_file>", f));
            }
            h.push_str("\n</header>");
            h
        } else {
            let (q, open_b, close_b, start, c) = if style == Style::Json {
                ("\"", "{", "}", "{".to_string(), ",")
            } else {
                ("", "", "", format!("---\n# {}\n", URL), "")
            };
            let mut h = format!(
                "{start}{q}header{q} : {open_b}\n",
                start = start,
                q = q,
                open_b = open_b
            );
            h.push_str(&format!(
                "  {q}cloc_url{q}           : {q}{}{q}{c}\n",
                URL,
                q = q,
                c = c
            ));
            h.push_str(&format!(
                "  {q}cloc_version{q}       : {q}{}{q}{c}\n",
                VERSION,
                q = q,
                c = c
            ));
            if !o.hide_rate {
                h.push_str(&format!(
                    "  {q}elapsed_seconds{q}    : {}{c}\n",
                    el,
                    q = q,
                    c = c
                ));
            }
            h.push_str(&format!(
                "  {q}n_files{q}            : {}{c}\n",
                n_files,
                q = q,
                c = c
            ));
            if o.hide_rate {
                h.push_str(&format!("  {q}n_lines{q}            : {}", n_lines, q = q));
            } else {
                h.push_str(&format!(
                    "  {q}n_lines{q}            : {}{c}\n",
                    n_lines,
                    q = q,
                    c = c
                ));
                h.push_str(&format!(
                    "  {q}files_per_second{q}   : {}{c}\n",
                    fr,
                    q = q,
                    c = c
                ));
                h.push_str(&format!("  {q}lines_per_second{q}   : {}", lr, q = q));
            }
            if let Some(f) = &o.report_file {
                h.push_str(&format!(
                    "{c}\n  {q}report_file{q}        : {q}{}{q}",
                    f,
                    q = q,
                    c = c
                ));
            }
            h.push_str(&format!("{}{}", close_b, c));
            h
        }
    }
}

pub fn xml_metachars(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&apos;")
        .replace('"', "&quot;")
}

/// Aggregate small languages into "Other" (--summary-cutoff).
pub fn apply_cutoff(spec: &str, rows: Vec<Row>) -> Result<Vec<Row>, String> {
    let (key, val) = spec
        .split_once(':')
        .ok_or("expected a colon in --summary-cutoff argument")?;
    let by_pct = val.ends_with('%');
    let mut v: f64 = val
        .trim_end_matches('%')
        .parse()
        .map_err(|_| format!("--summary-cutoff argument:  '{}' is not a number", val))?;
    let metric = |r: &Row| -> f64 {
        match key {
            "c" => r.counts.code as f64,
            "f" => r.n_files as f64,
            "m" => r.counts.comment as f64,
            "cm" => (r.counts.code + r.counts.comment) as f64,
            _ => 0.0,
        }
    };
    if !["c", "f", "m", "cm"].contains(&key) {
        return Err(format!(
            "--summary-cutoff argument:  '{}' is not 'c', 'f', 'm' or 'cm'",
            key
        ));
    }
    if by_pct {
        let total: f64 = rows.iter().map(metric).sum();
        v *= total / 100.0;
    }
    let mut agg: BTreeMap<String, Row> = BTreeMap::new();
    for r in rows {
        let name = if metric(&r) <= v {
            "Other".to_string()
        } else {
            r.name.clone()
        };
        let e = agg.entry(name.clone()).or_insert(Row {
            name,
            n_files: 0,
            counts: Counts::default(),
            lang: None,
            scale: r.scale,
        });
        e.n_files += r.n_files;
        e.counts.add(&r.counts);
    }
    Ok(agg.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perl_numbers() {
        assert_eq!(perl_num(3.0), "3");
        assert_eq!(perl_num(0.0184988975524902), "0.0184988975524902");
        assert_eq!(perl_num(324.343652532543), "324.343652532543");
        assert_eq!(perl_num(1.36 * 5.0), "6.8");
    }
}
