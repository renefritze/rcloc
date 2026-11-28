//! End-to-end tests of the rcloc binary.  The expected per-file counts in
//! `fixtures/expected_by_file.csv` were produced with the original cloc.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn rcloc(dir: &Path, args: &[&str]) -> (String, String, bool) {
    let out = Command::new(env!("CARGO_BIN_EXE_rcloc"))
        .args(args)
        .current_dir(dir)
        // never pick up the developer's ~/.config/cloc/options.txt
        .env("HOME", dir)
        .env_remove("APPDATA")
        .output()
        .expect("run rcloc");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.success(),
    )
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rcloc-test-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn by_file_counts_match_cloc() {
    let (out, err, ok) = rcloc(
        &fixtures(),
        &["--no-vcs", "--by-file", "--csv", "--quiet", "sample"],
    );
    assert!(ok, "{}", err);
    let got: Vec<&str> = out.lines().skip(1).collect();
    let want = std::fs::read_to_string(fixtures().join("expected_by_file.csv")).unwrap();
    let want: Vec<&str> = want.lines().collect();
    assert_eq!(got, want);
}

#[test]
fn text_report_layout() {
    let (out, _, ok) = rcloc(
        &fixtures(),
        &["--no-vcs", "--quiet", "--hide-rate", "sample"],
    );
    assert!(ok);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].starts_with("github.com/renefritze/rcloc-gui v "));
    assert_eq!(lines[1], "-".repeat(79));
    assert_eq!(
        lines[2],
        "Language                     files          blank        comment           code"
    );
    assert!(lines.contains(
        &"SUM:                            19             17             42             80"
    ));
}

#[test]
fn json_is_valid() {
    for extra in [&[][..], &["--by-file"][..], &["--by-file-by-lang"][..]] {
        let mut args = vec!["--no-vcs", "--json", "sample"];
        args.extend_from_slice(extra);
        let (out, _, ok) = rcloc(&fixtures(), &args);
        assert!(ok);
        let v: serde_json::Value =
            serde_json::from_str(&out).unwrap_or_else(|e| panic!("{:?}: {}\n{}", extra, e, out));
        let sum = if extra.contains(&"--by-file-by-lang") {
            &v["by_lang"]["SUM"]
        } else {
            &v["SUM"]
        };
        assert_eq!(sum["code"], 80, "{:?}", extra);
    }
}

#[test]
fn ignored_reasons() {
    let dir = tmpdir("ignored");
    let list = dir.join("ignored.txt");
    let (_, _, ok) = rcloc(
        &fixtures(),
        &[
            "--no-vcs",
            "--quiet",
            "--ignored",
            list.to_str().unwrap(),
            "sample",
        ],
    );
    assert!(ok);
    let text = std::fs::read_to_string(&list).unwrap();
    assert!(
        text.contains("sample/src/blob.bin:  binary file"),
        "{}",
        text
    );
    assert!(
        text.contains("sample/src/empty.c:  zero sized file"),
        "{}",
        text
    );
    assert!(
        text.contains("sample/src/main.c:  duplicate of sample/src/nested/dup.c"),
        "{}",
        text
    );
}

#[test]
fn options_file_is_read() {
    let home = tmpdir("home");
    std::fs::create_dir_all(home.join(".config/cloc")).unwrap();
    std::fs::write(
        home.join(".config/cloc/options.txt"),
        "# comment\n--include-lang=Rust,C\nquiet\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rcloc"))
        .args(["--no-vcs", "--csv", "sample"])
        .current_dir(fixtures())
        .env("HOME", &home)
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let langs: Vec<&str> = s
        .lines()
        .skip(1)
        .map(|l| l.split(',').nth(1).unwrap())
        .collect();
    assert_eq!(langs, vec!["Rust", "C", "SUM"]);
    // command line wins over the options file
    let out = Command::new(env!("CARGO_BIN_EXE_rcloc"))
        .args(["--no-vcs", "--csv", "--include-lang=Lua", "sample"])
        .current_dir(fixtures())
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains(",Lua,"));
}

#[test]
fn lang_def_roundtrip() {
    let dir = tmpdir("langdef");
    let def = dir.join("defs.txt");
    let (_, _, ok) = rcloc(&fixtures(), &["--write-lang-def", def.to_str().unwrap()]);
    assert!(ok);
    let text = std::fs::read_to_string(&def).unwrap();
    assert!(text.contains("Rust\n    filter rm_comments_in_strings"));
    // a custom language merged with --read-lang-def
    let custom = dir.join("custom.txt");
    std::fs::write(&custom, "Frobnicate\n    filter remove_matches ^\\s*%%\n    extension frob\n    3rd_gen_scale 1.00\n").unwrap();
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.frob"), "%% comment\ncode\n\ncode\n").unwrap();
    let (out, err, ok) = rcloc(
        &dir,
        &[
            "--no-vcs",
            "--csv",
            "--quiet",
            "--read-lang-def",
            custom.to_str().unwrap(),
            "src",
        ],
    );
    assert!(ok, "{}", err);
    assert!(out.contains("1,Frobnicate,1,1,2"), "{}", out);
}

#[test]
fn git_checkout_is_detected() {
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let dir = tmpdir("git");
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {:?}", args);
    };
    git(&["init", "-q"]);
    std::fs::write(dir.join("tracked.py"), "x = 1\n").unwrap();
    std::fs::write(dir.join("untracked.py"), "y = 2\nz = 3\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "ignored.py\n").unwrap();
    std::fs::write(dir.join("ignored.py"), "w = 4\n").unwrap();
    git(&["add", "tracked.py", ".gitignore"]);
    let sum = |args: &[&str]| -> String {
        let (out, err, ok) = rcloc(&dir, args);
        assert!(ok, "{}", err);
        out.lines()
            .find(|l| l.contains("SUM"))
            .unwrap_or("")
            .to_string()
    };
    // auto mode: only tracked files
    assert_eq!(sum(&["--csv", "--quiet", "."]), "1,SUM,0,0,1");
    // explicit opt-out walks everything (except .git)
    assert_eq!(sum(&["--csv", "--quiet", "--no-vcs", "."]), "3,SUM,0,0,4");
    assert_eq!(sum(&["--csv", "--quiet", "--vcs=none", "."]), "3,SUM,0,0,4");
}

#[test]
fn getopt_style_arguments() {
    // single dash long option, unique abbreviation and space separated value
    let (a, _, ok1) = rcloc(
        &fixtures(),
        &[
            "--no-vcs",
            "-quiet",
            "--csv",
            "--include-l",
            "Rust",
            "sample",
        ],
    );
    assert!(ok1);
    assert!(a.contains("1,Rust,1,4,8"), "{}", a);
    let (_, err, ok2) = rcloc(&fixtures(), &["--bogus-option", "sample"]);
    assert!(!ok2);
    assert!(err.contains("Unknown option: bogus-option"));
}

#[test]
fn diff_two_trees() {
    let dir = tmpdir("diff");
    for (side, body) in [
        ("old", "int a;\n// c\nint b;\n"),
        ("new", "int a;\n// changed\nint b;\nint c;\n\n"),
    ] {
        std::fs::create_dir_all(dir.join(side).join("src")).unwrap();
        std::fs::write(dir.join(side).join("src/x.c"), body).unwrap();
    }
    std::fs::write(dir.join("old/src/gone.py"), "x = 1\n").unwrap();
    std::fs::write(dir.join("new/src/fresh.rs"), "fn main() {}\n").unwrap();
    let (out, err, ok) = rcloc(
        &dir,
        &["--no-vcs", "--quiet", "--hide-rate", "--diff", "old", "new"],
    );
    assert!(ok, "{}", err);
    let lines: Vec<&str> = out.lines().collect();
    let c = lines.iter().position(|l| *l == "C").expect(&out);
    assert_eq!(
        lines[c + 1],
        " same                            0              0              0              2"
    );
    assert_eq!(
        lines[c + 2],
        " modified                        1              0              1              0"
    );
    assert_eq!(
        lines[c + 3],
        " added                           0              1              0              1"
    );
    assert!(out.contains("Rust\n same                            0              0              0              0\n modified                        0              0              0              0\n added                           1              0              0              1"), "{}", out);
    let sum = lines.iter().position(|l| *l == "SUM:").unwrap();
    assert_eq!(
        lines[sum + 4],
        " removed                         1              0              0              1"
    );
}
