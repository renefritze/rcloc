//! Directory tree of counted files with per-directory (recursive) totals,
//! used by the interactive browser.

use crate::engine::{FileResult, LangTotals};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// language of a file node
    pub lang: Option<String>,
    /// recursive totals per language
    pub by_lang: BTreeMap<String, LangTotals>,
}

impl Node {
    pub fn totals(&self, lang: Option<&str>) -> LangTotals {
        match lang {
            Some(l) => self.by_lang.get(l).cloned().unwrap_or_default(),
            None => {
                let mut t = LangTotals::default();
                for v in self.by_lang.values() {
                    t.n_files += v.n_files;
                    t.counts.add(&v.counts);
                }
                t
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

pub const ROOT: usize = 0;

fn split_components(p: &str) -> Vec<&str> {
    p.split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect()
}

impl Tree {
    /// Build a tree from counted files.  `roots` are the user's inputs; with
    /// a single directory input it becomes the root, otherwise a virtual root
    /// holds all inputs.
    pub fn build(roots: &[String], files: &[FileResult]) -> Tree {
        let mut t = Tree::default();
        let single = roots.len() == 1;
        let root_name = if single {
            roots[0].clone()
        } else {
            "(all inputs)".to_string()
        };
        t.nodes.push(Node {
            name: root_name.clone(),
            path: root_name,
            is_dir: true,
            ..Default::default()
        });
        let mut index: HashMap<(usize, String), usize> = HashMap::new();
        let root_prefix: Vec<&str> = if single {
            split_components(&roots[0])
        } else {
            Vec::new()
        };
        for f in files {
            let comps = split_components(&f.path);
            // strip the root directory's own components when it is a prefix
            let rest: &[&str] = if single
                && comps.len() > root_prefix.len()
                && comps[..root_prefix.len()] == root_prefix[..]
            {
                &comps[root_prefix.len()..]
            } else {
                &comps[..]
            };
            if rest.is_empty() {
                continue;
            }
            let mut cur = ROOT;
            let mut path_acc = if single {
                t.nodes[ROOT].path.trim_end_matches('/').to_string()
            } else {
                String::new()
            };
            for (i, c) in rest.iter().enumerate() {
                let last = i + 1 == rest.len();
                path_acc = if path_acc.is_empty() {
                    c.to_string()
                } else {
                    format!("{}/{}", path_acc, c)
                };
                let key = (cur, c.to_string());
                let id = match index.get(&key) {
                    Some(&id) => id,
                    None => {
                        let id = t.nodes.len();
                        t.nodes.push(Node {
                            name: c.to_string(),
                            path: if last {
                                f.path.clone()
                            } else {
                                path_acc.clone()
                            },
                            is_dir: !last,
                            parent: Some(cur),
                            lang: if last { Some(f.lang.clone()) } else { None },
                            ..Default::default()
                        });
                        t.nodes[cur].children.push(id);
                        index.insert(key, id);
                        id
                    }
                };
                cur = id;
            }
            // accumulate up the chain
            let mut n = Some(cur);
            while let Some(id) = n {
                let e = t.nodes[id].by_lang.entry(f.lang.clone()).or_default();
                e.n_files += 1;
                e.counts.add(&f.counts);
                n = t.nodes[id].parent;
            }
        }
        t
    }

    pub fn ancestors(&self, id: usize) -> Vec<usize> {
        let mut v = vec![id];
        let mut cur = id;
        while let Some(p) = self.nodes[cur].parent {
            v.push(p);
            cur = p;
        }
        v.reverse();
        v
    }

    pub fn display_path(&self, id: usize) -> String {
        let a = self.ancestors(id);
        let mut s = self.nodes[a[0]].name.trim_end_matches('/').to_string();
        for i in &a[1..] {
            s.push('/');
            s.push_str(&self.nodes[*i].name);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filters::Counts;

    fn fr(p: &str, l: &str, code: u64) -> FileResult {
        FileResult {
            path: p.into(),
            lang: l.into(),
            counts: Counts {
                blank: 1,
                comment: 0,
                code,
            },
        }
    }

    #[test]
    fn aggregates() {
        let files = vec![
            fr("./src/a.rs", "Rust", 10),
            fr("./src/sub/b.rs", "Rust", 5),
            fr("./x.py", "Python", 3),
        ];
        let t = Tree::build(&[".".into()], &files);
        let root = &t.nodes[ROOT];
        assert_eq!(root.totals(None).counts.code, 18);
        assert_eq!(root.totals(Some("Rust")).n_files, 2);
        let src = root
            .children
            .iter()
            .find(|&&c| t.nodes[c].name == "src")
            .unwrap();
        assert_eq!(t.nodes[*src].totals(None).counts.code, 15);
        assert_eq!(t.display_path(*src), "./src");
    }
}
