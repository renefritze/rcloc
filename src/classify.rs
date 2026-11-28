//! Port of cloc's `classify_file` and its content heuristics for file
//! extensions shared by several languages.

use crate::langs::LangDb;
use crate::perlre::{self, is_match, re, rei};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct ClassifyOpts {
    pub ignore_case_ext: bool,
    pub autoconf: bool,
    pub lang_no_ext: Option<String>,
    pub force_smarty: bool,
    pub no_autogen: bool,
    /// extensions forced with --force-lang=LANG,EXT
    pub forced_ext: std::collections::HashSet<String>,
}

pub type Classified = Result<String, String>;

fn read_text(path: &Path) -> Option<Vec<String>> {
    let data = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&data);
    Some(text.split_inclusive('\n').map(|s| s.to_string()).collect())
}

fn first_lines(path: &Path, n: usize) -> String {
    use std::io::BufRead;
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let mut r = std::io::BufReader::new(f);
    let mut out = String::new();
    for _ in 0..n {
        let mut buf = Vec::new();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let s = String::from_utf8_lossy(&buf);
                out.push_str(s.strip_suffix('\n').unwrap_or(&s));
            }
        }
    }
    out
}

/// Returns (script interpreter name, first line).
pub fn peek_at_first_line(path: &Path) -> (String, String) {
    let first = first_lines(path, 1);
    let r = re(r"^#\!\s*(\S.*?)$");
    let mut script = String::new();
    if let Some(Some(cmd)) = perlre::match_g1(&r, &first) {
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        if !parts.is_empty() {
            let base = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
            if base(parts[0]) == "env" && parts.len() > 1 {
                script = parts[1].to_string();
            } else {
                script = base(parts[0]);
            }
        }
    }
    (script, first)
}

/// Pick the language with the most points, ties broken alphabetically.
fn best(points: &[(&str, f64)]) -> String {
    let mut v: Vec<(&str, f64)> = points.to_vec();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(b.0)));
    v[0].0.to_string()
}

pub fn classify(path: &Path, db: &LangDb, o: &ClassifyOpts) -> Classified {
    let unknown = |why: &str| Err(why.to_string());
    let mut file = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if o.autoconf && file.ends_with(".in") {
        file.truncate(file.len() - 3);
    }
    if db.not_code_filename.contains(&file) {
        return unknown(&format!("listed in $Not_Code_Filename{{{}}}", file));
    }
    if file.ends_with('~') {
        return unknown("temporary editor file");
    }
    if let Some(l) = db.by_filename.get(&file) {
        return Ok(match l.as_str() {
            "Ant/XML" => ant_or_xml(path),
            "Maven/XML" => maven_or_xml(path),
            _ => l.clone(),
        });
    }
    let mut look_at_first_line = false;
    let ext_re = re(r"\.([^\.]+)$");
    if let Some(Some(ext1)) = perlre::match_g1(&ext_re, &file) {
        let lc = |s: String| {
            if o.ignore_case_ext {
                s.to_lowercase()
            } else {
                s
            }
        };
        let mut exts = vec![lc(ext1)];
        if let Some(Some(e2)) = perlre::match_g1(&re(r"\.([^\.]+\.[^\.]+)$"), &file) {
            exts.insert(0, lc(e2));
        }
        if let Some(Some(e3)) = perlre::match_g1(&re(r"\.([^\.]+\.[^\.]+\.[^\.]+)$"), &file) {
            exts.insert(0, lc(e3));
        }
        for ext in &exts {
            if db.not_code_extension.contains(ext) && !o.forced_ext.contains(ext) {
                return unknown(&format!("listed in $Not_Code_Extension{{{}}}", ext));
            }
            if let Some(l) = db.by_extension.get(ext) {
                return resolve_collision(path, l, ext, db, o);
            }
            look_at_first_line = true;
        }
        if let Some(Some(stem)) = perlre::match_g1(&re(r"^(.*?)\.\S+$"), &file) {
            if !stem.is_empty() {
                if let Some(l) = db.by_prefix.get(&stem) {
                    return Ok(l.clone());
                }
            }
        }
    } else if let Some(l) = db.by_filename.get(&file.to_lowercase()) {
        return Ok(l.clone());
    } else if let Some(l) = o.lang_no_ext.as_ref().filter(|l| db.is_known(l)) {
        return Ok(l.clone());
    } else {
        look_at_first_line = true;
    }
    if look_at_first_line {
        let (script, first) = peek_at_first_line(path);
        if let Some(l) = db.by_script.get(&script) {
            if db.has_filters(l) {
                return Ok(l.clone());
            }
            return unknown(&format!(
                "undefined:  Filters_by_Language{{{}}} for scripting language {}",
                l, script
            ));
        }
        if is_match(&re(r"<\?xml\s"), &first) {
            return Ok("XML".into());
        }
        if script.is_empty() {
            return unknown("language unknown (#2)");
        }
        return unknown("language unknown (#3)");
    }
    unknown("language unknown (#2)")
}

fn resolve_collision(path: &Path, l: &str, ext: &str, db: &LangDb, o: &ClassifyOpts) -> Classified {
    let lines = || read_text(path).unwrap_or_default();
    Ok(match l {
        "MATLAB/Mathematica/Objective-C/MUMPS/Mercury" => matlab_or_objective_c(&lines()),
        "PHP/Pascal/Fortran/Pawn/BitBake/Assembly" => php_pascal_fortran(&lines()),
        "Pascal/Puppet" => pascal_or_puppet(&lines()),
        "Lisp/OpenCL" => two_way(&lines(), "Lisp", "OpenCL", r"^\s*(int|float|const|\{)"),
        "Lisp/Julia" => two_way(
            &lines(),
            "Lisp",
            "Julia",
            r"^\s*(function|end|println|for|while)",
        ),
        "Perl/AL" => perl_or_al(&lines()),
        "Perl/Prolog" => perl_or_prolog(&lines()),
        "Raku/Prolog" => {
            let l = perl_or_prolog(&lines());
            if l == "Perl" { "Raku".into() } else { l }
        }
        "IDL/Qt Project/Prolog/ProGuard" => idl_or_qt(&lines()),
        "D/dtrace" => {
            let (script, _) = peek_at_first_line(path);
            if script.is_empty() {
                "D".into()
            } else if let Some(l) = db.by_script.get(&script) {
                l.clone()
            } else {
                return Err(format!("Unrecognized script language, '{}'", script));
            }
        }
        "Fortran 77/Forth" => {
            let ls = lines();
            let forth = count(&ls, r"^:\s");
            let fortran = ls
                .iter()
                .filter(|x| {
                    is_match(
                        &rei(r"^([c*][^a-z]|\s{6,}(subroutine|program|end|implicit)\s|\s*!)"),
                        x,
                    )
                })
                .count();
            if forth > fortran {
                "Forth".into()
            } else {
                "Fortran 77".into()
            }
        }
        "F#/Forth" => {
            let ls = lines();
            let forth = count(&ls, r"^:\s");
            let fs = count(&ls, r"^\s*(#light|import|let|module|namespace|open|type)");
            if forth > fs {
                "Forth".into()
            } else {
                "F#".into()
            }
        }
        "Verilog-SystemVerilog/Coq" => {
            let ls = lines();
            let v = count(&ls, r"^\s*(module|begin|input|output|always)");
            let c = count(
                &ls,
                r"\b(Inductive|Fixpoint|Definition|Theorem|Lemma|Proof|Qed|forall|Section|Check|Notation|Variable|Goal|Fail|Require|Scheme|Module|Ltac|Set|Unset|Parameter|Coercion|Axiom|Locate|Type|Record|Existing|Class)\b",
            );
            if c > v {
                "Coq".into()
            } else {
                "Verilog-SystemVerilog".into()
            }
        }
        "Smarty" => {
            if ext != "tpl" {
                return Ok("Smarty".into());
            }
            if really_is_smarty(&lines()) || o.force_smarty {
                "Smarty".into()
            } else {
                return Err("language unknown (#1)".into());
            }
        }
        "TypeScript/Qt Linguist" => {
            let ls = lines();
            let ling = count(&ls, r"\b</?(message|source|translation)>");
            let ts = count(&ls, r"^\s*(var|const|let|class|document)\b")
                + count(&ls, r"[;}]\s*$")
                + count(&ls, r"^\s*//");
            if ts >= ling {
                "TypeScript".into()
            } else {
                "Qt Linguist".into()
            }
        }
        "XML-Qt-GTK/Glade" => {
            if lines()
                .iter()
                .any(|x| is_match(&rei(r"generated\s+with\s+glade"), x))
            {
                "Glade".into()
            } else {
                "XML (Qt/GTK)".into()
            }
        }
        "C#/Smalltalk" => {
            let mut lang = csharp_or_smalltalk(&lines());
            if lang == "C#" {
                let two = first_lines(path, 2);
                if is_match(&re(r"//\s+<auto-generated>"), &two) {
                    lang = "C# Generated".into();
                    if o.no_autogen {
                        return Err("--no-autogen ignores this auto-generated C# file".into());
                    }
                }
            }
            lang
        }
        "Scheme/SaltStack" => {
            let (mut sch, mut ss) = (0, 0);
            for x in lines() {
                if perlre::is_blank(&x) {
                    continue;
                }
                if is_match(&re(r"\{\%.*%\}"), &x) || is_match(&re(r"map\.jinja\b"), &x) {
                    ss += 5;
                } else if is_match(&re(r"\((define|lambda|let|cond|do)\s"), &x) {
                    sch += 1;
                }
            }
            if sch > ss {
                "Scheme".into()
            } else {
                "SaltStack".into()
            }
        }
        "Visual Basic/TeX/Apex Class" => vb_tex_apex(&lines()),
        "Pascal/Pawn" => pascal_or_pawn(&lines()),
        "SKILL/.NET IL" => {
            let (mut skill, mut il) = (0, 0);
            for x in lines() {
                if perlre::is_blank(&x) {
                    continue;
                }
                if is_match(&re(r"^\s*;"), &x) {
                    skill += 50;
                } else if is_match(&re(r"^\.(class|assembly|method|custom|entrypoint)"), &x) {
                    il += 50;
                    break;
                } else if is_match(&re(r"\{\s*$"), &x) || is_match(&re(r"^\s*\}"), &x) {
                    il += 5;
                } else if is_match(&re(r"^\s*(procedure|let|foreach)\b"), &x) {
                    skill += 1;
                }
            }
            if skill > il {
                "SKILL".into()
            } else {
                ".NET IL".into()
            }
        }
        "Clojure/Cangjie" => {
            let (mut clj, mut cj) = (0, 0);
            for x in lines() {
                if perlre::is_blank(&x) {
                    continue;
                }
                if is_match(&re(r"^\s*(;|\(|\[)"), &x) {
                    clj += 50;
                } else if is_match(&re(r"^(import|func|main)"), &x) {
                    cj += 50;
                } else if is_match(&re(r"\{\s*$"), &x) || is_match(&re(r"^\s*\}$"), &x) {
                    cj += 5;
                } else if is_match(&re(r"^\s*(procedure|let|foreach)\b"), &x) {
                    clj += 1;
                }
            }
            if clj > cj {
                "Clojure".into()
            } else {
                "Cangjie".into()
            }
        }
        "Brainfuck" => {
            if really_is_bf(&lines()) {
                "Brainfuck".into()
            } else {
                return Err("language unknown (#1)".into());
            }
        }
        "Unknown/BitBake" => {
            if really_is_bitbake(&lines()) {
                "BitBake".into()
            } else {
                return Err("unable to associate with a language".into());
            }
        }
        "Windows INF/TNSDL" => {
            let (mut inf, mut tn) = (0, 0);
            for x in lines() {
                if perlre::is_blank(&x) {
                    continue;
                }
                if is_match(&re(r"^\s*(;|\[\w+)"), &x) {
                    inf += 50;
                } else if is_match(&re(r"^(DCL|CONSTANT|STATE|ENDSTATE)\s"), &x) {
                    tn += 5;
                }
            }
            if inf > tn {
                "Windows INF".into()
            } else {
                "TNSDL".into()
            }
        }
        other => other.to_string(),
    })
}

fn count(lines: &[String], pat: &str) -> usize {
    let r = re(pat);
    lines.iter().filter(|l| is_match(&r, l)).count()
}

fn two_way(lines: &[String], lisp: &str, other: &str, other_pat: &str) -> String {
    let lp =
        count(lines, r"^\s*;") + count(lines, r"\((def|eval|require|export|let|loop|dec|format)");
    let op = count(lines, other_pat);
    if lp > op { lisp.into() } else { other.into() }
}

fn ant_or_xml(path: &Path) -> String {
    let ls = read_text(path).unwrap_or_default();
    let mut ant = 0i64;
    let mut xml = 1i64;
    for l in &ls {
        if is_match(&re(r"^\s*<project\s+"), l) {
            ant += 1;
            xml -= 1;
        }
        if is_match(
            &re(r#"xmlns:artifact="antlib:org.apache.maven.artifact.ant""#),
            l,
        ) {
            ant += 1;
            xml -= 1;
        }
    }
    if xml >= ant {
        "XML".into()
    } else {
        "Ant".into()
    }
}

fn maven_or_xml(path: &Path) -> String {
    let ls = read_text(path).unwrap_or_default();
    let mut mvn = 0i64;
    let mut xml = 1i64;
    for l in &ls {
        if is_match(&re(r"^\s*<project\s+"), l) {
            mvn += 1;
            xml -= 1;
        }
        if is_match(&re(r#"xmlns="http://maven.apache.org/POM/"#), l) {
            mvn += 1;
            xml -= 1;
        }
    }
    if xml >= mvn {
        "XML".into()
    } else {
        "Maven".into()
    }
}

fn matlab_or_objective_c(lines: &[String]) -> String {
    let (mut matlab, mut mathematica, mut objc, mut mumps, mut mercury) =
        (0f64, 0f64, 0f64, 0f64, 0f64);
    let r_mumps_first = re(r"^[A-Z]");
    let r_c = re(r"^\s*/\*");
    let r_cpp = re(r"^\s*//");
    let r_merc = re(r"^:-\s+");
    let r_mat = re(r"\w+\s*=\s*\[");
    let r_call = re(r"\w+\[");
    let r_assign = re(r"^\s*\w+\s*=\s*");
    let r_ww = re(r"^\s*\.?(\w)\s+(\w)");
    let r_semi = re(r"^\s*;");
    let r_inc = re(r"^\s*#(include|import)");
    let r_kw = re(r"^\s*@(interface|implementation|protocol|public|protected|private|end)\s");
    let r_bp = re(r"^\s*BeginPackage");
    let r_br = re(r"^\s*\[");
    let r_kill = re(r"^\sK(ill)?\s+");
    let r_fn = re(r"^\s*function");
    let r_pct = re(r"^\s*%");
    for (i, l) in lines.iter().enumerate() {
        if i == 0 && is_match(&r_mumps_first, l) {
            mumps += 1.0;
        }
        if is_match(&r_c, l) || is_match(&r_cpp, l) {
            objc += 5.0;
            matlab -= 5.0;
        } else if is_match(&r_merc, l) {
            mercury = 1000.0;
            break;
        } else if is_match(&r_mat, l) {
            matlab += 5.0;
        }
        if is_match(&r_call, l) {
            mathematica += 2.0;
        } else if is_match(&r_assign, l) {
            mumps -= 1.0;
        } else if let Ok(Some(c)) = r_ww.captures(perlre::split_nl(l).0) {
            let a = c.get(1).unwrap().as_str();
            let b = c.get(2).unwrap().as_str();
            if !a.chars().all(|x| x.is_ascii_digit()) && !b.chars().all(|x| x.is_ascii_digit()) {
                mumps += 1.0;
            } else if is_match(&r_semi, l) {
                mumps += 1.0;
            }
        } else if is_match(&r_semi, l) {
            mumps += 1.0;
        }
        if is_match(&r_inc, l) {
            objc = 1000.0;
            matlab = 0.0;
            break;
        } else if is_match(&r_kw, l) {
            objc = 1000.0;
            matlab = 0.0;
            break;
        } else if is_match(&r_bp, l) {
            mathematica += 2.0;
        } else if is_match(&r_br, l) {
            matlab += 5.0;
        } else if is_match(&r_kill, l) {
            mumps += 5.0;
        } else if is_match(&r_fn, l) || is_match(&r_pct, l) {
            objc -= 1.0;
            matlab += 1.0;
        }
    }
    best(&[
        ("MATLAB", matlab),
        ("Mathematica", mathematica),
        ("MUMPS", mumps),
        ("Objective-C", objc),
        ("Mercury", mercury),
    ])
}

fn php_pascal_fortran(lines: &[String]) -> String {
    let (mut f90, mut fortran, mut php, mut pascal, mut pawn, mut bitbake, mut asm) =
        (0f64, 0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
    for l in lines {
        let m = |p: &str| is_match(&re(p), l);
        let mi = |p: &str| is_match(&rei(p), l);
        if mi(r"^\s*<\?php") {
            php += 100.0;
            break;
        } else if mi(r"^\s*end\.") {
            pascal += 100.0;
            break;
        } else if mi(r"^\s*implicit\s+(none|real|integer|complex|double)") {
            fortran += 100.0;
        } else if mi(r"^\s*end;") {
            pascal += 1.0;
            break;
        } else if mi(r"^\s*program\b") {
            fortran += 1.0;
            pascal += 1.0;
        } else if mi(r"^\s*(subroutine|module|stop)\b")
            || mi(r"^\s*write\s*\(")
            || mi(r"^\s*end\s+(program|subroutine)")
            || mi(r"^\s*end\s*(if|do)\b")
        {
            fortran += 1.0;
        } else if mi(r"^\s*(writeln|begin|procedure|interface|implementation|const)\b") {
            pascal += 1.0;
        } else if m(r"^\s*(<|\?>)") {
            php += 1.0;
        } else if m(r";\s*$") {
            pascal += 1.0;
            php += 1.0;
        } else if m(r"^\@") || m(r"^\s*(Float:|bool:)") {
            pawn += 1e20;
            break;
        } else if mi(r"^\s*(\%include|\.include|include)\b")
            || mi(r"^\s*(segment|section|\.section)\b")
            || mi(r"^\s*(macro|\.macro|\%macro|\%endmacro|\.endm)\b")
            || mi(r"^\s*(\.org|org)\b")
        {
            asm += 100.0;
            break;
        }
        if mi(r"^\s*(integer|real|complex|double|character|logical|public|private).*?::")
            || mi(r"^\s*(allocatable|dimension)")
            || mi(r"^\s*(end\s+)?(interface|type|function|module)\b")
        {
            f90 += 1.0;
        }
        if mi(r"^\s*(SRC_URI|SRC_REV|SUMMARY|LICENSE|DEPENDS|RDEPENDS|LIC_FILES_CHKSUM)\s*=")
            || mi(r"^\s*(do_compile|do_install|do_configure|python)\b")
            || mi(r"^\s*(inherit|include|require)\b")
        {
            bitbake += 1.0;
        }
        if m(r"\.=") || m(r"=\.") || m(r"\?=") || m(r"\?\?=") {
            bitbake += 1.0;
        }
        if m(r"^[A-Z0-9_:-]+:[A-Za-z0-9_-]+\s*=") {
            bitbake += 1.0;
        }
        if mi(r"^\s*(mov|push|pop|add|jmp|call|ret)\b") {
            asm += 1.0;
        }
    }
    let l = best(&[
        ("Fortran", fortran),
        ("PHP", php),
        ("Pascal", pascal),
        ("Pawn", pawn),
        ("BitBake", bitbake),
        ("Assembly", asm),
    ]);
    if l == "Fortran" {
        if f90 > 0.0 {
            "Fortran 90".into()
        } else {
            "Fortran 77".into()
        }
    } else {
        l
    }
}

fn pascal_or_puppet(lines: &[String]) -> String {
    let (mut pascal, mut puppet) = (0f64, 0f64);
    for l in lines {
        let m = |p: &str| is_match(&re(p), l);
        let mi = |p: &str| is_match(&rei(p), l);
        if m(r"^\s*\#\s+") {
            puppet += 0.001;
            continue;
        }
        for p in [
            r"\bprogram\s+[A-Za-z]",
            r"\bunit\s+[A-Za-z]",
            r"\bmodule\s+[A-Za-z]",
            r"\bprocedure\b",
            r"\bfunction\b",
            r"^\s*interface\s+",
            r"^\s*implementation\s+",
            r"^\s*uses\s+",
            r"(?<!\:\:)\bbegin\b(?!\:\:)",
            r"(?<!\:\:)\bend\b(?!\:\:)",
            r"^\s*\{\$(I|INCLUDE)\s+.*\}",
        ] {
            if mi(p) {
                pascal += 1.0;
            }
        }
        for p in [r"\:\=", r"\<\>", r"writeln"] {
            if m(p) {
                pascal += 1.0;
            }
        }
        if m(r"^\s*class\s+") && !m(r"class\s+operator\s+") {
            puppet += 1.0;
        }
        for p in [
            r"^\s*function\s+[a-z][a-z0-9]+::[a-z][a-z0-9]+\s*",
            r"^\s*type\s+[A-Z]\w+::[A-Z]\w+\s+",
            r"^\s*case\s+",
            r"^\s*package\s+",
            r"^\s*file\s+",
            r"^\s*include\s\w+",
            r"^\s*service\s+",
            r"\s\$\w+\s*\=\s*\S",
            r"\S\s*\=\>\s*\S",
        ] {
            if m(p) {
                puppet += 1.0;
            }
        }
        if (pascal - puppet).abs() > 20.0 {
            break;
        }
    }
    if pascal > puppet {
        "Pascal".into()
    } else {
        "Puppet".into()
    }
}

fn perl_or_al(lines: &[String]) -> String {
    let a = re(
        r"^\s*(?:codeunit|page|pageextension|pagecustomization|table|tableextension|report|reportextension|xmlport|query|enum|enumextension|profile|profileextension|controladdin|interface|permissionset|permissionsetextension|entitlement)\b\s+(?:\d|\x22|[A-Z])",
    );
    let b = re(r"^\s*dotnet\s*$");
    let c = re(r"^\s*(?:namespace|using)\s+[\w.]+\s*;");
    for (i, l) in lines.iter().enumerate() {
        let l = if i == 0 {
            l.trim_start_matches('\u{feff}').to_string()
        } else {
            l.clone()
        };
        if is_match(&a, &l) || is_match(&b, &l) || is_match(&c, &l) {
            return "AL".into();
        }
    }
    "Perl".into()
}

fn perl_or_prolog(lines: &[String]) -> String {
    let (mut perl, mut prolog) = (0, 0);
    for (i, l) in lines.iter().enumerate() {
        if perlre::is_blank(l) {
            continue;
        }
        if i == 0 && is_match(&re(r"^#!.*?\bperl"), l) {
            perl = 100;
            break;
        }
        for p in [
            r"^=(head|over|item|cut)",
            r";\s*$",
            r"(\{|\})",
            r"^\s*sub\s+",
            r"\s*<<'",
            r"\$(\w+\->|[_!])",
        ] {
            if is_match(&re(p), l) {
                perl += 1;
            }
        }
        if !is_match(&re(r"\s*#"), l) && is_match(&re(r"\.\s*$"), l) {
            prolog += 1;
        }
        if l.contains(":-") {
            prolog += 1;
        }
    }
    if perl > prolog {
        "Perl".into()
    } else {
        "Prolog".into()
    }
}

fn idl_or_qt(lines: &[String]) -> String {
    let (mut idl, mut qt, mut prolog, mut pg) = (0f64, 0f64, 0f64, 0f64);
    for l in lines {
        if is_match(&re(r"^\s*;"), l) {
            idl += 1.0;
        }
        if is_match(&rei(r"plot\("), l) {
            idl += 1.0;
        }
        if is_match(
            &rei(r"^\s*(qt|configs|sources|template|target|targetpath|subdirs)\b"),
            l,
        ) {
            qt += 1.0;
        }
        if is_match(&rei(r"qthavemodule"), l) {
            qt += 1.0;
        }
        if is_match(&re(r"\.\s*$"), l) {
            prolog += 1.0;
        }
        if l.contains(":-") {
            prolog += 1.0;
        }
        if is_match(&re(r"^\s*#"), l) {
            pg += 1.0;
        }
        if l.starts_with("-keep") {
            pg += 1.0;
        }
        if is_match(&re(r"^-(dont)?obfuscate"), l) {
            pg += 1.0;
        }
    }
    best(&[
        ("IDL", idl),
        ("Qt Project", qt),
        ("Prolog", prolog),
        ("ProGuard", pg),
    ])
}

fn csharp_or_smalltalk(lines: &[String]) -> String {
    let (mut cs, mut st) = (0i64, 0i64);
    let strip = re(r"//.*?$");
    for l in lines {
        let mut l = l.clone();
        perlre::subst(&strip, &mut l, perlre::Repl::Lit(""), false);
        if perlre::is_blank(&l) {
            continue;
        }
        if is_match(&re(r"[;}{]\s*$"), &l) {
            cs += 1;
        } else if is_match(&re(r"^(using|namespace)\s"), &l)
            || is_match(&re(r"^\s*(public|private|new)\s"), &l)
        {
            cs += 20;
        } else if is_match(&re(r"^\s*\[assembly:"), &l) {
            cs += 1;
        }
        if is_match(&re(r"(\!|\]\.)\s*$"), &l) {
            st += 1;
            cs -= 1;
        }
    }
    if st > cs {
        "Smalltalk".into()
    } else {
        "C#".into()
    }
}

fn vb_tex_apex(lines: &[String]) -> String {
    let (mut vb, mut tex, mut apex) = (0f64, 0f64, 0f64);
    for l in lines {
        if perlre::is_blank(l) {
            continue;
        }
        if l.contains('%') || l.contains('\\') {
            tex += 1.0;
        } else {
            if is_match(&rei(r"^\s*(public|private)\s"), l) {
                vb += 1.0;
                apex += 1.0;
            } else if is_match(&rei(r"^\s*(end|attribute|version)\s"), l) {
                vb += 1.0;
            }
            if is_match(&re(r"[{}]"), l) || is_match(&re(r";\s*$"), l) {
                apex += 1.0;
            }
        }
    }
    best(&[("Visual Basic", vb), ("TeX", tex), ("Apex Class", apex)])
}

fn pascal_or_pawn(lines: &[String]) -> String {
    let (mut scal, mut wn) = (0f64, 0f64);
    for l in lines {
        if perlre::is_blank(l) {
            continue;
        }
        if is_match(&re(r"^\s*(program|begin|end|[Ww]riteln|procedure)\s"), l) {
            scal += 1e20;
            break;
        } else if l.starts_with('@')
            || l.contains("/*")
            || l.contains("*/")
            || is_match(&re(r"^\s*(Float:|bool:)"), l)
        {
            wn += 1e20;
            break;
        } else if is_match(&re(r"^\s*(static|printf?|switch)\s"), l) {
            wn += 1.0;
        } else if is_match(&re(r";\s*$"), l) {
            scal += 1.0;
        }
    }
    if scal > wn {
        "Pascal".into()
    } else {
        "Pawn".into()
    }
}

fn really_is_smarty(lines: &[String]) -> bool {
    let mut points = 0;
    for l in lines {
        if is_match(&re(r"\{(if|include)\s"), l)
            || l.contains("{/if}")
            || l.contains("{*")
            || l.contains("*}")
            || is_match(&re(r"\{\$\w"), l)
        {
            points += 1;
        }
        if points >= 2 {
            break;
        }
    }
    points >= 2
}

fn really_is_bf(lines: &[String]) -> bool {
    let r = re(r"([+-]{4,}|[\[\]]{4,}|[<>][+-]|<{3,}|^\s*[\[\]]\s*$)");
    let n = lines.iter().filter(|l| is_match(&r, l)).count();
    let ratio = if lines.is_empty() {
        0.0
    } else {
        n as f64 / lines.len() as f64
    };
    ratio > 0.5 || n > 5
}

fn really_is_bitbake(lines: &[String]) -> bool {
    let mut bb = 0;
    for l in lines {
        if perlre::is_blank(l) {
            continue;
        }
        let mi = |p: &str| is_match(&rei(p), l);
        if mi(r"^\s*(SRC_URI|SRC_REV|SUMMARY|LICENSE|DEPENDS|RDEPENDS|LIC_FILES_CHKSUM)\s*=")
            || mi(r"^\s*(BBFILE|LAYER).*\s*=")
            || mi(r"^\s*(do_compile|do_install|do_configure|python)\b")
            || mi(r"^\s*(inherit|include|require)\b")
        {
            bb += 1;
        }
        if l.contains(".=") || l.contains("=.") || l.contains("?=") {
            bb += 1;
        }
        if is_match(&re(r"^[A-Z0-9_:-]+:[A-Za-z0-9_-]+\s*="), l) {
            bb += 1;
        }
    }
    bb >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_inclusive('\n').map(|x| x.to_string()).collect()
    }

    #[test]
    fn heuristics() {
        assert_eq!(
            matlab_or_objective_c(&v("#import <Foo.h>\n@implementation X\n")),
            "Objective-C"
        );
        assert_eq!(
            matlab_or_objective_c(&v("function y = f(x)\n% comment\ny = [1 2 3];\n")),
            "MATLAB"
        );
        assert_eq!(perl_or_prolog(&v("#!/usr/bin/perl\nprint 1;\n")), "Perl");
        assert_eq!(perl_or_prolog(&v("foo(X) :- bar(X).\n")), "Prolog");
        assert_eq!(
            csharp_or_smalltalk(&v("using System;\nnamespace X {\n}\n")),
            "C#"
        );
    }
}
