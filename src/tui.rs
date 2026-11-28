//! ncdu-like interactive browser over the counted source tree.

use crate::discover::{self, DiscoverOpts, VcsMode};
use crate::engine::{self, EngineOpts};
use crate::langs::LangDb;
use crate::tree::{ROOT, Tree};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Paragraph, Row, Table, Wrap,
};
use ratatui::{DefaultTerminal, Frame};
use std::io::Write;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Code,
    Comment,
    Blank,
    Total,
    Files,
    Name,
}

impl SortKey {
    fn label(&self) -> &'static str {
        match self {
            SortKey::Code => "code",
            SortKey::Comment => "comment",
            SortKey::Blank => "blank",
            SortKey::Total => "total",
            SortKey::Files => "files",
            SortKey::Name => "name",
        }
    }
}

pub struct App {
    pub tree: Tree,
    pub cwd: usize,
    pub state: ListState,
    pub sort: SortKey,
    pub desc: bool,
    pub dirs_first: bool,
    pub show_langs: bool,
    pub show_help: bool,
    pub lang_filter: Option<String>,
    pub lang_picker: Option<ListState>,
    /// remembered selection per directory, for going back up
    pub sel_memory: std::collections::HashMap<usize, usize>,
    pub status: String,
}

impl App {
    pub fn new(tree: Tree) -> App {
        let mut state = ListState::default();
        state.select(Some(0));
        App {
            tree,
            cwd: ROOT,
            state,
            sort: SortKey::Code,
            desc: true,
            dirs_first: false,
            show_langs: true,
            show_help: false,
            lang_filter: None,
            lang_picker: None,
            sel_memory: Default::default(),
            status: String::new(),
        }
    }

    fn metric(&self, id: usize) -> u64 {
        let t = self.tree.nodes[id].totals(self.lang_filter.as_deref());
        match self.sort {
            SortKey::Code | SortKey::Name => t.counts.code,
            SortKey::Comment => t.counts.comment,
            SortKey::Blank => t.counts.blank,
            SortKey::Total => t.counts.total(),
            SortKey::Files => t.n_files,
        }
    }

    /// Children of the current directory, filtered and sorted.
    pub fn entries(&self) -> Vec<usize> {
        let lf = self.lang_filter.as_deref();
        let mut v: Vec<usize> = self.tree.nodes[self.cwd]
            .children
            .iter()
            .copied()
            .filter(|&c| lf.is_none() || self.tree.nodes[c].totals(lf).n_files > 0)
            .collect();
        v.sort_by(|&a, &b| {
            let na = &self.tree.nodes[a];
            let nb = &self.tree.nodes[b];
            if self.dirs_first && na.is_dir != nb.is_dir {
                return nb.is_dir.cmp(&na.is_dir);
            }
            let ord = if self.sort == SortKey::Name {
                na.name.to_lowercase().cmp(&nb.name.to_lowercase())
            } else {
                self.metric(a)
                    .cmp(&self.metric(b))
                    .then_with(|| nb.name.cmp(&na.name))
            };
            if self.desc { ord.reverse() } else { ord }
        });
        v
    }

    fn selected(&self) -> Option<usize> {
        let e = self.entries();
        self.state.selected().and_then(|i| e.get(i).copied())
    }

    fn enter(&mut self) {
        if let Some(id) = self.selected() {
            if self.tree.nodes[id].is_dir {
                self.sel_memory
                    .insert(self.cwd, self.state.selected().unwrap_or(0));
                self.cwd = id;
                let s = self.sel_memory.get(&id).copied().unwrap_or(0);
                self.state.select(Some(s));
            }
        }
    }

    fn up(&mut self) {
        if let Some(p) = self.tree.nodes[self.cwd].parent {
            let child = self.cwd;
            self.sel_memory
                .insert(self.cwd, self.state.selected().unwrap_or(0));
            self.cwd = p;
            let idx = self.entries().iter().position(|&c| c == child).unwrap_or(0);
            self.state.select(Some(idx));
        }
    }

    fn set_sort(&mut self, k: SortKey) {
        let keep = self.selected();
        if self.sort == k {
            self.desc = !self.desc;
        } else {
            self.sort = k;
            self.desc = k != SortKey::Name;
        }
        self.reselect(keep);
    }

    fn reselect(&mut self, keep: Option<usize>) {
        let e = self.entries();
        let idx = keep
            .and_then(|k| e.iter().position(|&c| c == k))
            .unwrap_or(0);
        self.state.select(if e.is_empty() {
            None
        } else {
            Some(idx.min(e.len() - 1))
        });
    }

    fn move_by(&mut self, d: isize) {
        let n = self.entries().len();
        if n == 0 {
            self.state.select(None);
            return;
        }
        let cur = self.state.selected().unwrap_or(0) as isize;
        let next = (cur + d).clamp(0, n as isize - 1);
        self.state.select(Some(next as usize));
    }

    fn languages(&self) -> Vec<String> {
        self.tree.nodes[ROOT].by_lang.keys().cloned().collect()
    }
}

fn human(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn bar(frac: f64, width: usize) -> String {
    let full = (frac * width as f64).round() as usize;
    let mut s = "#".repeat(full.min(width));
    s.push_str(&" ".repeat(width - full.min(width)));
    s
}

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(area);
    let title = Line::from(vec![
        Span::styled(
            format!(" rcloc {} ", crate::report::VERSION),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ~ arrows/hjkl navigate, enter opens, ? help, q quits"),
    ]);
    f.render_widget(Paragraph::new(title), chunks[0]);
    let mut path = format!("--- {} ", app.tree.display_path(app.cwd));
    if let Some(l) = &app.lang_filter {
        path.push_str(&format!("[language: {}] ", l));
    }
    let pad = (area.width as usize).saturating_sub(path.chars().count());
    path.push_str(&"-".repeat(pad));
    f.render_widget(
        Paragraph::new(path).style(Style::default().add_modifier(Modifier::BOLD)),
        chunks[1],
    );

    let body = if app.show_langs && area.width >= 70 {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(chunks[2])
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(100)])
            .split(chunks[2])
    };
    draw_list(f, app, body[0]);
    if body.len() > 1 {
        draw_langs(f, app, body[1]);
    }
    let t = app.tree.nodes[app.cwd].totals(app.lang_filter.as_deref());
    let mut footer = format!(
        " code: {}  comment: {}  blank: {}  files: {}  | sort: {} {}",
        human(t.counts.code),
        human(t.counts.comment),
        human(t.counts.blank),
        human(t.n_files),
        app.sort.label(),
        if app.desc { "desc" } else { "asc" }
    );
    if !app.status.is_empty() {
        footer.push_str(&format!("  | {}", app.status));
    }
    f.render_widget(
        Paragraph::new(footer).style(Style::default().fg(Color::Black).bg(Color::Cyan)),
        chunks[3],
    );
    if app.show_help {
        draw_help(f, area);
    }
    if app.lang_picker.is_some() {
        draw_picker(f, app, area);
    }
}

fn draw_list(f: &mut Frame, app: &mut App, area: Rect) {
    let entries = app.entries();
    let lf = app.lang_filter.clone();
    let parent_metric = {
        let t = app.tree.nodes[app.cwd].totals(lf.as_deref());
        match app.sort {
            SortKey::Code | SortKey::Name => t.counts.code,
            SortKey::Comment => t.counts.comment,
            SortKey::Blank => t.counts.blank,
            SortKey::Total => t.counts.total(),
            SortKey::Files => t.n_files,
        }
    };
    let max = entries
        .iter()
        .map(|&e| app.metric(e))
        .max()
        .unwrap_or(0)
        .max(1);
    let w = area.width as usize;
    let num_w = 10;
    let bar_w = if w > 60 { 12 } else { 6 };
    let items: Vec<ListItem> = entries
        .iter()
        .map(|&id| {
            let n = &app.tree.nodes[id];
            let t = n.totals(lf.as_deref());
            let m = app.metric(id);
            let pct = if parent_metric > 0 {
                m as f64 / parent_metric as f64 * 100.0
            } else {
                0.0
            };
            let name = if n.is_dir {
                format!("/{}", n.name)
            } else {
                n.name.clone()
            };
            let extra = if n.is_dir {
                format!(
                    "  ({} file{})",
                    human(t.n_files),
                    if t.n_files == 1 { "" } else { "s" }
                )
            } else {
                format!("  [{}]", n.lang.clone().unwrap_or_default())
            };
            let style = if n.is_dir {
                Style::default()
                    .fg(Color::LightBlue)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![
                Span::raw(format!("{:>num_w$} ", human(m), num_w = num_w)),
                Span::styled(
                    format!("{:>5.1}% ", pct),
                    Style::default().fg(Color::Yellow),
                ),
                Span::styled(
                    format!("[{}] ", bar(m as f64 / max as f64, bar_w)),
                    Style::default().fg(Color::Green),
                ),
                Span::styled(name, style),
                Span::styled(extra, Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();
    let empty = items.is_empty();
    let list = List::new(items)
        .block(Block::default().borders(Borders::RIGHT))
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(">");
    f.render_stateful_widget(list, area, &mut app.state);
    if empty {
        f.render_widget(Paragraph::new("  (no counted files here)"), area);
    }
}

fn draw_langs(f: &mut Frame, app: &App, area: Rect) {
    let target = app.selected().unwrap_or(app.cwd);
    let n = &app.tree.nodes[target];
    let mut langs: Vec<(&String, &crate::engine::LangTotals)> = n.by_lang.iter().collect();
    langs.sort_by(|a, b| b.1.counts.code.cmp(&a.1.counts.code).then(a.0.cmp(b.0)));
    let header = Row::new(vec!["Language", "files", "blank", "comment", "code"])
        .style(Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
    let mut rows: Vec<Row> = langs
        .iter()
        .map(|(l, t)| {
            let st = if app.lang_filter.as_deref() == Some(l.as_str()) {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            };
            Row::new(vec![
                l.to_string(),
                human(t.n_files),
                human(t.counts.blank),
                human(t.counts.comment),
                human(t.counts.code),
            ])
            .style(st)
        })
        .collect();
    let tot = n.totals(None);
    if langs.len() > 1 {
        rows.push(
            Row::new(vec![
                "SUM".to_string(),
                human(tot.n_files),
                human(tot.counts.blank),
                human(tot.counts.comment),
                human(tot.counts.code),
            ])
            .style(Style::default().add_modifier(Modifier::BOLD)),
        );
    }
    let title = format!(" {}{} ", n.name, if n.is_dir { "/" } else { "" });
    let table = Table::new(
        rows,
        [
            Constraint::Min(10),
            Constraint::Length(6),
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Length(9),
        ],
    )
    .header(header)
    .block(Block::default().title(title).borders(Borders::NONE));
    f.render_widget(table, area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

fn draw_help(f: &mut Frame, area: Rect) {
    let text = concat!(
        " up/down, k/j     move selection\n",
        " PgUp/PgDn        move one page\n",
        " Home/End, g/G    first / last entry\n",
        " right, l, Enter  open directory\n",
        " left, h, Bksp    parent directory\n",
        " c / m / b / t    sort by code / comment / blank / total\n",
        " f / n            sort by files / name (again: reverse)\n",
        " d                toggle directories first\n",
        " L                choose a language filter (Esc clears it)\n",
        " i                toggle the language panel\n",
        " r                rescan\n",
        " q, Esc           quit (any key closes this help)"
    );

    let r = centered(area, 64, 14);
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(text)
            .block(Block::default().title(" rcloc help ").borders(Borders::ALL))
            .wrap(Wrap { trim: false }),
        r,
    );
}

fn draw_picker(f: &mut Frame, app: &mut App, area: Rect) {
    let langs = app.languages();
    let mut items = vec![ListItem::new("(all languages)")];
    items.extend(langs.iter().map(|l| ListItem::new(l.clone())));
    let h = (items.len() as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(3);
    let r = centered(area, 40, h);
    f.render_widget(Clear, r);
    let list = List::new(items)
        .block(
            Block::default()
                .title(" language filter ")
                .borders(Borders::ALL),
        )
        .highlight_style(Style::default().bg(Color::DarkGray))
        .highlight_symbol(">");
    if let Some(st) = app.lang_picker.as_mut() {
        f.render_stateful_widget(list, r, st);
    }
}

/// Handle a key; returns false to quit.
pub fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers, page: usize) -> bool {
    app.status.clear();
    if app.show_help {
        app.show_help = false;
        return !matches!(code, KeyCode::Char('q'));
    }
    if let Some(st) = app.lang_picker.as_mut() {
        let n = app.tree.nodes[ROOT].by_lang.len() + 1;
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                let i = st.selected().unwrap_or(0);
                st.select(Some(i.saturating_sub(1)));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let i = st.selected().unwrap_or(0);
                st.select(Some((i + 1).min(n - 1)));
            }
            KeyCode::Enter => {
                let i = st.selected().unwrap_or(0);
                let keep = app.selected();
                app.lang_filter = if i == 0 {
                    None
                } else {
                    app.languages().get(i - 1).cloned()
                };
                app.lang_picker = None;
                app.reselect(keep);
            }
            _ => app.lang_picker = None,
        }
        return true;
    }
    match code {
        KeyCode::Char('q') => return false,
        KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return false,
        KeyCode::Esc => {
            if app.lang_filter.is_some() {
                let keep = app.selected();
                app.lang_filter = None;
                app.reselect(keep);
            } else {
                return false;
            }
        }
        KeyCode::Up | KeyCode::Char('k') => app.move_by(-1),
        KeyCode::Down | KeyCode::Char('j') => app.move_by(1),
        KeyCode::PageUp => app.move_by(-(page as isize)),
        KeyCode::PageDown => app.move_by(page as isize),
        KeyCode::Home | KeyCode::Char('g') => app.move_by(isize::MIN / 2),
        KeyCode::End | KeyCode::Char('G') => app.move_by(isize::MAX / 2),
        KeyCode::Right | KeyCode::Enter | KeyCode::Char('l') => app.enter(),
        KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') | KeyCode::Char('u') => app.up(),
        KeyCode::Char('c') => app.set_sort(SortKey::Code),
        KeyCode::Char('m') => app.set_sort(SortKey::Comment),
        KeyCode::Char('b') => app.set_sort(SortKey::Blank),
        KeyCode::Char('t') => app.set_sort(SortKey::Total),
        KeyCode::Char('f') => app.set_sort(SortKey::Files),
        KeyCode::Char('n') => app.set_sort(SortKey::Name),
        KeyCode::Char('d') => {
            let keep = app.selected();
            app.dirs_first = !app.dirs_first;
            app.reselect(keep);
        }
        KeyCode::Char('i') => app.show_langs = !app.show_langs,
        KeyCode::Char('L') => {
            let mut st = ListState::default();
            let idx = match &app.lang_filter {
                Some(l) => app
                    .languages()
                    .iter()
                    .position(|x| x == l)
                    .map(|p| p + 1)
                    .unwrap_or(0),
                None => 0,
            };
            st.select(Some(idx));
            app.lang_picker = Some(st);
        }
        KeyCode::Char('?') => app.show_help = true,
        _ => {}
    }
    true
}

fn scan(
    inputs: &[String],
    vcs: &VcsMode,
    dopts: &DiscoverOpts,
    db: &LangDb,
    eopts: &EngineOpts,
) -> Tree {
    let mut err = std::io::stderr();
    let _ = write!(err, "rcloc: scanning {} ...\r", inputs.join(" "));
    let found = discover::discover(inputs, vcs, dopts);
    let progress = |phase: &str, d: usize, t: usize| {
        let mut e = std::io::stderr();
        let _ = write!(e, "rcloc: {} {}/{} files      \r", phase, d, t);
        let _ = e.flush();
    };
    let res = engine::run(found.files, db, eopts, Some(&progress));
    let _ = write!(err, "\r\x1b[2K");
    Tree::build(inputs, &res.files)
}

pub fn run(
    inputs: &[String],
    vcs: &VcsMode,
    dopts: &DiscoverOpts,
    db: &LangDb,
    eopts: &EngineOpts,
) -> Result<(), String> {
    let tree = scan(inputs, vcs, dopts, db, eopts);
    let mut app = App::new(tree);
    let mut terminal: DefaultTerminal = ratatui::init();
    let _ = terminal.clear();
    let r = event_loop(&mut terminal, &mut app, inputs, vcs, dopts, db, eopts);
    ratatui::restore();
    r
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    inputs: &[String],
    vcs: &VcsMode,
    dopts: &DiscoverOpts,
    db: &LangDb,
    eopts: &EngineOpts,
) -> Result<(), String> {
    loop {
        let mut page = 10;
        terminal
            .draw(|f| {
                page = f.area().height.saturating_sub(4).max(1) as usize;
                draw(f, app)
            })
            .map_err(|e| e.to_string())?;
        match event::read().map_err(|e| e.to_string())? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Char('r') && app.lang_picker.is_none() && !app.show_help {
                    let path: Vec<String> = app
                        .tree
                        .ancestors(app.cwd)
                        .iter()
                        .skip(1)
                        .map(|&i| app.tree.nodes[i].name.clone())
                        .collect();
                    ratatui::restore();
                    let tree = scan(inputs, vcs, dopts, db, eopts);
                    *terminal = ratatui::init();
                    let _ = terminal.clear();
                    let (sort, desc, filt) = (app.sort, app.desc, app.lang_filter.clone());
                    *app = App::new(tree);
                    app.sort = sort;
                    app.desc = desc;
                    app.lang_filter = filt;
                    // restore the directory we were in, as far as it still exists
                    for name in path {
                        match app.tree.nodes[app.cwd]
                            .children
                            .iter()
                            .find(|&&c| app.tree.nodes[c].name == name && app.tree.nodes[c].is_dir)
                        {
                            Some(&c) => app.cwd = c,
                            None => break,
                        }
                    }
                    app.status = "rescanned".into();
                    continue;
                }
                if !handle_key(app, k.code, k.modifiers, page) {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FileResult;
    use crate::filters::Counts;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app() -> App {
        let f = |p: &str, l: &str, c: u64| FileResult {
            path: p.into(),
            lang: l.into(),
            counts: Counts {
                blank: 1,
                comment: 2,
                code: c,
            },
        };
        let files = vec![
            f("./src/a.rs", "Rust", 100),
            f("./src/b/c.rs", "Rust", 50),
            f("./setup.py", "Python", 30),
            f("./docs/x.md", "Markdown", 5),
        ];
        App::new(Tree::build(&[".".into()], &files))
    }

    #[test]
    fn navigation_and_sorting() {
        let mut a = app();
        let names = |a: &App| {
            a.entries()
                .iter()
                .map(|&e| a.tree.nodes[e].name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&a), vec!["src", "setup.py", "docs"]);
        handle_key(&mut a, KeyCode::Enter, KeyModifiers::NONE, 10);
        assert_eq!(a.tree.nodes[a.cwd].name, "src");
        assert_eq!(names(&a), vec!["a.rs", "b"]);
        handle_key(&mut a, KeyCode::Left, KeyModifiers::NONE, 10);
        assert_eq!(a.cwd, ROOT);
        assert_eq!(a.state.selected(), Some(0));
        handle_key(&mut a, KeyCode::Char('n'), KeyModifiers::NONE, 10);
        assert_eq!(names(&a), vec!["docs", "setup.py", "src"]);
        a.lang_filter = Some("Python".into());
        assert_eq!(names(&a), vec!["setup.py"]);
    }

    #[test]
    fn renders() {
        let mut a = app();
        let mut t = Terminal::new(TestBackend::new(100, 20)).unwrap();
        t.draw(|f| draw(f, &mut a)).unwrap();
        let buf = t.backend().buffer().clone();
        let text: String = buf.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("/src"));
        assert!(text.contains("Rust"));
        assert!(text.contains("code: 185"));
    }
}
