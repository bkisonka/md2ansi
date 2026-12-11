//! Файловое дерево для Ctrl+O в TUI: загрузка с ограничениями (всё дерево
//! строится сразу, но не больше MAX_NODES узлов и не глубже MAX_DEPTH),
//! фильтр по имени файла (по умолчанию подставляется «.md»), visible rows.
//!
//! Правила, чтобы дерево не съедало диск:
//!  - каталоги, начинающиеся с точки, пропускаются (.git и прочие);
//!  - node_modules пропускается по имени (для md-просмотрщика это всегда шум);
//!  - всего узлов ≤ MAX_NODES, глубина ≤ MAX_DEPTH — дальше не спускаемся.
//!
//! Режимы раскрытия: при пустом фильтре раскрытие ручное (Enter/→);
//! при непустом — автоматическое: каталог виден, если в его поддереве
//! есть файл по фильтру, и раскрыт.

use std::path::{Path, PathBuf};

pub const MAX_NODES: usize = 5000;
pub const MAX_DEPTH: usize = 12;

const SKIP_DIRS: &[&str] = &["node_modules"];

#[derive(Debug, Clone)]
struct Node {
    name: String,
    path: PathBuf,
    is_dir: bool,
    expanded: bool,
    children: Vec<Node>,
}

/// Строка дерева, видимая на экране.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    /// глубина для отступа (корень дерева — 0)
    pub depth: usize,
    /// специальная строка «..» — поднять корень
    pub up: bool,
}

pub struct FileTree {
    root: PathBuf,
    root_children: Vec<Node>,
    pub filter: String,
    pub selected: usize,
    nodes_built: usize,
    /// фильтр подставлен, а не набран: первый же символ заменяет его, иначе
    /// набор имени начинался бы с «.md» и дерево пустело
    prefilled: bool,
}

impl FileTree {
    /// Построить дерево из каталога (без точечных каталогов, с ограничениями).
    pub fn build(dir: &Path) -> Self {
        let mut nodes_built = 0usize;
        let root_children = build_children(dir, 1, &mut nodes_built);
        Self {
            root: dir.to_path_buf(),
            root_children,
            filter: String::new(),
            selected: 0,
            nodes_built,
            prefilled: false,
        }
    }

    /// Корень поднят на уровень выше.
    pub fn root_up(&mut self) -> Result<(), String> {
        let parent = self
            .root
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "выше некуда".to_string())?;
        // фильтр не переносится: новое дерево раскрывается в ручном режиме
        *self = Self::build(&parent);
        Ok(())
    }

    /// Подставить фильтр (например, «.md» при открытии диалога): он показан, но
    /// считается неподтверждённым — ввод его заменяет, а не дополняет.
    pub fn set_filter(&mut self, f: &str) {
        self.filter = f.to_lowercase();
        self.prefilled = true;
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    fn matches(&self, name: &str) -> bool {
        self.filter.is_empty() || name.to_lowercase().contains(&self.filter)
    }

    /// Есть ли в поддереве файл, подходящий под фильтр.
    fn subtree_has_match(&self, node: &Node) -> bool {
        if !node.is_dir {
            return self.matches(&node.name);
        }
        node.children.iter().any(|c| self.subtree_has_match(c))
    }

    /// Раскрыт ли каталог (с учётом режима фильтра).
    fn expanded(&self, node: &Node) -> bool {
        if !self.filter.is_empty() {
            return self.subtree_has_match(node);
        }
        node.expanded
    }

    /// Виден ли каталог как строка дерева.
    fn dir_visible(&self, node: &Node) -> bool {
        self.filter.is_empty() || self.subtree_has_match(node)
    }

    /// Видимые строки: «..», затем обход дерева.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row {
            path: self
                .root
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("/")),
            name: "..".to_string(),
            is_dir: true,
            depth: 0,
            up: true,
        }];
        for node in &self.root_children {
            self.emit(node, 0, &mut rows);
        }
        rows
    }

    fn emit(&self, node: &Node, depth: usize, rows: &mut Vec<Row>) {
        if node.is_dir {
            if !self.dir_visible(node) {
                return;
            }
        } else if !self.matches(&node.name) {
            return;
        }
        rows.push(Row {
            path: node.path.clone(),
            name: node.name.clone(),
            is_dir: node.is_dir,
            depth,
            up: false,
        });
        if node.is_dir && self.expanded(node) {
            for c in &node.children {
                self.emit(c, depth + 1, rows);
            }
        }
    }

    pub fn selected_row(&self) -> Option<Row> {
        self.rows().get(self.selected).cloned()
    }

    pub fn move_down(&mut self) {
        let n = self.rows().len();
        if self.selected + 1 < n {
            self.selected += 1;
        }
    }

    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn move_end(&mut self) {
        self.selected = self.rows().len().saturating_sub(1);
    }

    pub fn move_home(&mut self) {
        self.selected = 0;
    }

    /// Enter на строке: раскрыть/свернуть каталог (в ручном режиме —
    /// при пустом фильтре), «..» — поднять корень.
    pub fn activate(&mut self) -> Activate {
        let Some(row) = self.selected_row() else {
            return Activate::Nothing;
        };
        if row.up {
            if self.root_up().is_ok() {
                return Activate::Rerooted;
            }
            return Activate::Nothing;
        }
        if row.is_dir {
            if self.filter.is_empty() {
                toggle_expand(&mut self.root_children, &row.path);
            }
            return Activate::Nothing;
        }
        Activate::File(row.path.clone())
    }

    /// →: раскрыть каталог (в ручном режиме).
    pub fn expand(&mut self) {
        if self.filter.is_empty() {
            if let Some(row) = self.selected_row() {
                if row.is_dir {
                    set_expand(&mut self.root_children, &row.path, true);
                }
            }
        }
    }

    /// ←: свернуть каталог (в ручном режиме).
    pub fn collapse(&mut self) {
        if self.filter.is_empty() {
            if let Some(row) = self.selected_row() {
                if row.is_dir {
                    set_expand(&mut self.root_children, &row.path, false);
                }
            }
        }
    }

    /// Печать в фильтр.
    pub fn filter_push(&mut self, c: char) {
        if self.prefilled {
            // подставленный фильтр не дополняется: «.md» + «readme» не находит
            // ничего, а пользователь ждёт поиск по набранному
            self.filter.clear();
            self.prefilled = false;
        }
        self.filter.push(c);
        let f = std::mem::take(&mut self.filter);
        self.filter = f.to_lowercase();
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    /// Backspace в фильтре.
    pub fn filter_pop(&mut self) {
        // правка подставленного фильтра — осознанная: дальше он обычный
        self.prefilled = false;
        self.filter.pop();
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    /// Всего узлов построено (для тестов и диагностики).
    pub fn nodes_built(&self) -> usize {
        self.nodes_built
    }

    /// Каталог-корень дерева (для отображения в диалоге).
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activate {
    File(PathBuf),
    Rerooted,
    Nothing,
}

fn toggle_expand(children: &mut [Node], path: &Path) {
    for n in children.iter_mut() {
        if n.path == path {
            n.expanded = !n.expanded;
            return;
        }
        toggle_expand(&mut n.children, path);
    }
}

fn set_expand(children: &mut [Node], path: &Path, v: bool) {
    for n in children.iter_mut() {
        if n.path == path {
            n.expanded = v;
            return;
        }
        set_expand(&mut n.children, path, v);
    }
}

fn build_children(dir: &Path, depth: usize, budget: &mut usize) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    if depth > MAX_DEPTH {
        return out;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut dirs: Vec<Node> = Vec::new();
    let mut files: Vec<Node> = Vec::new();
    for entry in entries.flatten() {
        if *budget >= MAX_NODES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        *budget += 1;
        let path = entry.path();
        if ft.is_dir() {
            // глубина +2: содержимое подкаталога на уровень глубже
            let children = build_children(&path, depth + 1, budget);
            dirs.push(Node {
                name,
                path,
                is_dir: true,
                expanded: false,
                children,
            });
        } else if ft.is_file() {
            files.push(Node {
                name,
                path,
                is_dir: false,
                expanded: false,
                children: Vec::new(),
            });
        }
    }
    let by_name = |a: &Node, b: &Node| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    dirs.sort_by(by_name);
    files.sort_by(by_name);
    out.append(&mut dirs);
    out.append(&mut files);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Фикстура:
    /// FIXTURE/{notes/{a.md, deep/{b.md}}, readme.md, sketch.txt,
    ///          .hidden/c.md, node_modules/x.md}
    fn fixture(name: &str) -> PathBuf {
        // имя теста в пути: тесты идут параллельно, общий каталог = гонка
        let base = std::env::temp_dir().join(format!("md2ansi-tree-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["notes/deep", ".hidden", "node_modules"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in [
            "notes/a.md",
            "notes/deep/b.md",
            "readme.md",
            "sketch.txt",
            ".hidden/c.md",
            "node_modules/x.md",
        ] {
            std::fs::write(base.join(f), "# t\n").unwrap();
        }
        base
    }

    #[test]
    fn build_skips_hidden_and_node_modules() {
        let base = fixture("skip");
        let t = FileTree::build(&base);
        let names: Vec<String> = t
            .rows()
            .iter()
            .filter(|r| !r.up)
            .map(|r| r.name.clone())
            .collect();
        assert!(names.contains(&"notes".to_string()));
        assert!(names.contains(&"readme.md".to_string()));
        assert!(!names.iter().any(|n| n.starts_with('.')), "точечные скрыты");
        assert!(!names.contains(&"node_modules".to_string()));
        assert!(t.nodes_built() < MAX_NODES);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn dirs_first_sorted() {
        let base = fixture("sort");
        let t = FileTree::build(&base);
        let names: Vec<String> = t
            .rows()
            .iter()
            .filter(|r| !r.up)
            .map(|r| r.name.clone())
            .collect();
        let notes = names.iter().position(|n| n == "notes").unwrap();
        let readme = names.iter().position(|n| n == "readme.md").unwrap();
        assert!(notes < readme, "каталоги раньше файлов");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn manual_expand_and_activate() {
        let base = fixture("expand");
        let mut t = FileTree::build(&base);
        // раскрываем notes: ищем строку каталога и жмём activate
        let pos = t.rows().iter().position(|r| r.name == "notes").unwrap();
        t.selected = pos;
        assert_eq!(t.activate(), Activate::Nothing);
        let names: Vec<String> = t
            .rows()
            .iter()
            .filter(|r| !r.up)
            .map(|r| r.name.clone())
            .collect();
        assert!(
            names.contains(&"a.md".to_string()),
            "notes раскрыт: {names:?}"
        );
        // a.md не виден, пока deep не раскрыт (он на другом пути — deep внутри notes)
        assert!(!names.contains(&"b.md".to_string()));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn filter_auto_expands_and_hides() {
        let base = fixture("filter");
        let mut t = FileTree::build(&base);
        t.set_filter(".md");
        let names: Vec<String> = t
            .rows()
            .iter()
            .filter(|r| !r.up)
            .map(|r| r.name.clone())
            .collect();
        assert!(names.contains(&"readme.md".to_string()));
        assert!(
            names.contains(&"a.md".to_string()),
            "notes авто-раскрыт: {names:?}"
        );
        assert!(
            names.contains(&"b.md".to_string()),
            "deep авто-раскрыт: {names:?}"
        );
        assert!(
            !names.contains(&"sketch.txt".to_string()),
            "не по фильтру скрыт"
        );
        // каталоги «старый текст» без совпадений исчезают... notes виден, т.к. содержит a.md
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn selection_moves_within_rows() {
        let base = fixture("select");
        let mut t = FileTree::build(&base);
        let n = t.rows().len();
        t.move_end();
        assert_eq!(t.selected, n - 1);
        t.move_down();
        assert_eq!(t.selected, n - 1, "вниз за пределами — на месте");
        t.move_home();
        assert_eq!(t.selected, 0);
        t.move_up();
        assert_eq!(t.selected, 0);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn filter_pop_and_push_case_insensitive() {
        let base = fixture("case");
        let mut t = FileTree::build(&base);
        for c in ".MD".chars() {
            t.filter_push(c);
        }
        assert_eq!(t.filter, ".md");
        let rows = t.rows();
        assert!(rows.iter().any(|r| r.name == "readme.md"));
        t.filter_pop();
        t.filter_pop();
        assert_eq!(t.filter, ".");
        std::fs::remove_dir_all(&base).ok();
    }

    /// Подставленный «.md» — подсказка, а не начало ввода: первый символ
    /// заменяет его. Было: «.md» + «readme» = «.mdreadme», дерево пустое.
    #[test]
    fn prefilled_filter_is_replaced_by_typing() {
        let base = fixture("prefill");
        let mut t = FileTree::build(&base);
        t.set_filter(".md");
        for c in "read".chars() {
            t.filter_push(c);
        }
        assert_eq!(t.filter, "read");
        assert!(t.rows().iter().any(|r| r.name == "readme.md"));
        // набранный фильтр дальше дополняется как обычно
        t.filter_push('m');
        assert_eq!(t.filter, "readm");
        // Backspace по подставленному — осознанная правка: он становится обычным
        let mut t = FileTree::build(&base);
        t.set_filter(".md");
        t.filter_pop();
        t.filter_push('x');
        assert_eq!(t.filter, ".mx");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn root_up_walks_to_parent() {
        let base = fixture("rootup");
        let mut t = FileTree::build(&base.join("notes"));
        // первая строка — «..»
        assert!(t.rows()[0].up);
        t.selected = 0;
        assert_eq!(t.activate(), Activate::Rerooted);
        assert_eq!(t.root, base);
        std::fs::remove_dir_all(&base).ok();
    }
}
