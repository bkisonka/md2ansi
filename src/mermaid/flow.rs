//! Блок-схема (`flowchart`, `graph`): разбор исходника в граф.
//!
//! Разбор строгий там, где строг сам mermaid: не закрылась фигура, связь без
//! узла, петля — схема не разобрана, и рендерер показывает исходник.
//! Оформление (`classDef`, `style`, `click`…) и комментарии пропускаются:
//! в терминале им нет места, на структуру схемы они не влияют.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::label::{clean_label, quoted};

/// Направление потока: сверху вниз (`TD` и `TB`, по умолчанию), снизу вверх,
/// слева направо, справа налево.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dir {
    Tb,
    Bt,
    Lr,
    Rl,
}

impl Dir {
    /// главная ось вертикальна
    pub(crate) fn vertical(self) -> bool {
        matches!(self, Dir::Tb | Dir::Bt)
    }

    /// повернуть на 90°: запасной ход, когда схема не влезла в ширину
    pub(crate) fn turned(self) -> Self {
        match self {
            Dir::Tb => Dir::Lr,
            Dir::Bt => Dir::Rl,
            Dir::Lr => Dir::Tb,
            Dir::Rl => Dir::Bt,
        }
    }
}

/// Фигура узла. Что реже встречается, рисуется прямоугольником.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Rect,
    Rounded,
    Stadium,
    Subroutine,
    Cylinder,
    Circle,
    Decision,
    Hexagon,
    /// точка начала/конца диаграммы состояний: маленький кружок без подписи
    Dot,
    /// полоса fork/join: толстая линия поперёк потока, без подписи
    Bar,
}

/// Наконечник на конце ребра. Реже встречающиеся рисуются знаком-глифом.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    None,
    Arrow,
    Circle,
    Cross,
    /// пустой треугольник наследования/реализации (`<|--`, `..|>`)
    Triangle,
    /// пустой ромб агрегации (`o--`)
    Diamond,
    /// закрашенный ромб композиции (`*--`)
    DiamondFill,
}

pub(crate) struct Node {
    pub label: String,
    pub shape: Shape,
    pub cluster: Option<usize>,
}

pub(crate) struct Edge {
    pub from: usize,
    pub to: usize,
    pub label: Option<String>,
    pub stroke: Stroke,
    /// наконечник у узла `from`
    pub start: End,
    /// наконечник у узла `to`
    pub end: End,
    /// кардинальность у узла `from` и у узла `to`: короткая метка (`1`,
    /// `0..1`, `0..*`), пишется у порта, если там есть свободная клетка
    pub from_card: Option<String>,
    pub to_card: Option<String>,
}

pub(crate) struct Cluster {
    pub title: Option<String>,
    pub members: Vec<usize>,
}

pub(crate) struct Flow {
    pub dir: Dir,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub clusters: Vec<Cluster>,
}

/// Пределы: что больше — исходник. Раскладка на больших графах теряет
/// предсказуемое время, а рисунок в терминале — читаемость.
const MAX_NODES: usize = 200;
const MAX_EDGES: usize = 400;

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut b = Builder {
        lx: Lexer { s: &s, i: 0 },
        ids: HashMap::new(),
        cluster_ids: HashMap::new(),
        flow: Flow {
            dir: Dir::Tb,
            nodes: Vec::new(),
            edges: Vec::new(),
            clusters: Vec::new(),
        },
        // None — вне подграфов
        stack: vec![None],
        broken: false,
    };
    // перед заголовком бывают комментарий и директива `%%{ … }%%`
    loop {
        b.lx.ws();
        if b.lx.peek() == Some('%') {
            b.lx.line();
        } else {
            break;
        }
    }
    if !(b.lx.keyword("flowchart") || b.lx.keyword("graph")) {
        return None;
    }
    b.lx.sp();
    b.flow.dir = match b.lx.word().to_lowercase().as_str() {
        "" | "td" | "tb" => Dir::Tb,
        "bt" => Dir::Bt,
        "lr" => Dir::Lr,
        "rl" => Dir::Rl,
        _ => return None,
    };
    loop {
        b.lx.ws();
        let Some(c) = b.lx.peek() else { break };
        // комментарий `%%` и директива `%%{ … }%%`
        if c == '%' {
            b.lx.line();
            continue;
        }
        if b.lx.keyword("subgraph") {
            b.subgraph();
            continue;
        }
        if b.lx.keyword("end") {
            if b.stack.len() > 1 {
                b.stack.pop();
            }
            continue;
        }
        if b.lx.keyword("direction") || SKIPS.iter().any(|k| b.lx.keyword(k)) {
            b.lx.statement();
            continue;
        }
        b.statement()?;
    }
    if b.broken {
        return None;
    }
    Some(b.flow)
}

/// операторы оформления — пропускаются до конца строки
const SKIPS: &[&str] = &[
    "classDef",
    "class",
    "style",
    "linkStyle",
    "click",
    "accTitle",
    "accDescr",
    "graph",
    "flowchart",
];

struct Builder<'a> {
    lx: Lexer<'a>,
    ids: HashMap<String, usize>,
    cluster_ids: HashMap<String, usize>,
    flow: Flow,
    stack: Vec<Option<usize>>,
    /// петля, связь с подграфом, превышение пределов — рисунок невозможен
    broken: bool,
}

impl<'a> Builder<'a> {
    /// `узел [& узел] связь [& узел] …` в одной строке
    fn statement(&mut self) -> Option<()> {
        let mut left = self.side()?;
        while self.lx.at_link() {
            let link = self.lx.link()?;
            let right = self.side()?;
            for &a in &left {
                for &b in &right {
                    self.edge(a, b, &link);
                }
            }
            left = right;
            self.lx.sp();
        }
        // за оператором — конец строки, «;» или конец текста
        match self.lx.peek() {
            None | Some('\n') | Some('\r') | Some(';') => Some(()),
            _ => None,
        }
    }

    /// узел или список `узел & узел`
    fn side(&mut self) -> Option<Vec<usize>> {
        self.lx.sp();
        let mut out = vec![self.node()?];
        loop {
            self.lx.sp();
            if self.lx.eat('&') {
                self.lx.sp();
                out.push(self.node()?);
            } else {
                return Some(out);
            }
        }
    }

    fn edge(&mut self, a: usize, b: usize, link: &Link) {
        if a == b || self.flow.edges.len() >= MAX_EDGES {
            self.broken = true;
        }
        self.flow.edges.push(Edge {
            from: a,
            to: b,
            label: link
                .label
                .as_deref()
                .filter(|l| !l.is_empty())
                .map(clean_label),
            stroke: link.stroke,
            start: link.start,
            end: link.end,
            from_card: None,
            to_card: None,
        });
    }

    /// идентификатор, фигура с текстом, класс; первый раз — объявление
    fn node(&mut self) -> Option<usize> {
        let id = self.lx.word();
        if id.is_empty() || self.cluster_ids.contains_key(&id) {
            // связь с подграфом целиком: рамку не нарисовать
            self.broken = true;
            return None;
        }
        let cluster = *self.stack.last()?;
        let idx = match self.ids.get(&id) {
            // узел, упомянутый внутри подграфа, становится его членом —
            // как у mermaid; из другого подграфа его никто не забирает
            Some(&i) => {
                if self.flow.nodes[i].cluster.is_none() {
                    if let Some(c) = cluster {
                        self.flow.nodes[i].cluster = Some(c);
                        self.flow.clusters[c].members.push(i);
                    }
                }
                i
            }
            None => {
                let i = self.flow.nodes.len();
                if i >= MAX_NODES {
                    self.broken = true;
                    return None;
                }
                self.flow.nodes.push(Node {
                    label: id.clone(),
                    shape: Shape::Rect,
                    cluster,
                });
                if let Some(c) = cluster {
                    self.flow.clusters[c].members.push(i);
                }
                self.ids.insert(id, i);
                i
            }
        };
        let spec = self.shape()?;
        self.class();
        // позднейшее объявление задаёт фигуру и текст — как у mermaid;
        // без уточнения (ребро, конец строки) прежние форма и текст не трогаются
        if let Some((shape, text)) = spec {
            let node = &mut self.flow.nodes[idx];
            node.shape = shape;
            if let Some(text) = text {
                node.label = clean_label(&text);
            }
        }
        Some(idx)
    }

    /// уточнение формы после идентификатора. Внешний `None` — разбор формы
    /// не удался (незакрытая скобка); внутренний `None` — уточнения нет
    /// (конец строки, пробел, обычный символ): форма узла не меняется.
    /// Конец строки — не ошибка: Markdown добавляет перевод, и через API
    /// схема без него не рисовалась вовсе
    fn shape(&mut self) -> Option<Option<(Shape, Option<String>)>> {
        let Some(a) = self.lx.peek() else {
            return Some(None);
        };
        let b = self.lx.at(1);
        // (фигура, длина открывателя, закрыватель); параллелограммы и
        // трапеции узнаются, но рисуются прямоугольником
        let (shape, open, close): (Shape, usize, &str) = match (a, b) {
            ('[', Some('[')) => (Shape::Subroutine, 2, "]]"),
            ('[', Some('(')) => (Shape::Cylinder, 2, ")]"),
            ('[', Some('/')) => (Shape::Rect, 2, "/]"),
            ('[', Some('\\')) => (Shape::Rect, 2, "\\]"),
            ('(', Some('[')) => (Shape::Stadium, 2, "])"),
            ('(', Some('(')) => (Shape::Circle, 2, "))"),
            ('(', _) => (Shape::Rounded, 1, ")"),
            ('{', Some('{')) => (Shape::Hexagon, 2, "}}"),
            ('{', _) => (Shape::Decision, 1, "}"),
            (_, _) if a == '[' => (Shape::Rect, 1, "]"),
            (_, _) if a == '>' => (Shape::Rect, 1, "]"),
            ('@', Some('{')) => return self.props().map(Some),
            // прочий знак за идентификатором — не форма
            _ => return Some(None),
        };
        self.lx.i += open;
        Some(Some((shape, Some(self.lx.until(close)?))))
    }

    /// новая запись фигуры: `A@{ shape: rect, label: "текст" }`
    fn props(&mut self) -> Option<(Shape, Option<String>)> {
        self.lx.i += 2;
        let body = self.lx.until("}")?;
        let shape = match prop(&body, "shape").trim() {
            "rounded" => Shape::Rounded,
            "stadium" => Shape::Stadium,
            "subroutine" => Shape::Subroutine,
            "cylinder" => Shape::Cylinder,
            "circle" => Shape::Circle,
            "diamond" => Shape::Decision,
            "hexagon" => Shape::Hexagon,
            _ => Shape::Rect,
        };
        let label = prop(&body, "label");
        Some((shape, (!label.is_empty()).then_some(label)))
    }

    fn class(&mut self) {
        self.lx.sp();
        if self.lx.has(":::") {
            self.lx.i += 3;
            while self
                .lx
                .peek()
                .is_some_and(|c| id_char(c) || c == ',' || c == '-')
            {
                self.lx.i += 1;
            }
        }
    }

    fn subgraph(&mut self) {
        let head = self.lx.statement();
        let head = head.trim();
        let (id, title) = subgraph_header(head);
        let idx = match id.as_deref().and_then(|id| self.cluster_ids.get(id)) {
            Some(&i) => i,
            None => {
                let i = self.flow.clusters.len();
                self.flow.clusters.push(Cluster {
                    title,
                    members: Vec::new(),
                });
                if let Some(id) = id {
                    self.cluster_ids.insert(id, i);
                }
                i
            }
        };
        // вложенная рамка — исходник: раскладка умеет один уровень подграфов
        if self.stack.iter().any(|c| c.is_some()) {
            self.broken = true;
        }
        self.stack.push(Some(idx));
    }
}

/// заголовок `subgraph`: `id [заголовок]`, `"заголовок"`, `заголовок` или пусто
fn subgraph_header(head: &str) -> (Option<String>, Option<String>) {
    let head = head.trim();
    if head.is_empty() {
        return (None, None);
    }
    if let Some(inner) = quoted(head) {
        let text = (!inner.trim().is_empty()).then(|| inner.trim().to_string());
        return (text.clone(), text);
    }
    // `id [заголовок]`: первая скобка открывает, последняя закрывает
    if let Some(open) = head.find(['[', '(', '{']) {
        let id = head[..open].trim();
        let title = head[open + 1..].trim_end_matches([')', ']', '}']).trim();
        return (
            (!id.is_empty()).then(|| id.to_string()),
            (!title.is_empty()).then(|| clean_label(title)),
        );
    }
    (Some(head.to_string()), Some(head.to_string()))
}

/// части тела `@{ … }` — по запятым ВНЕ кавычек: метка `"a,b"` не рвётся
fn prop_parts(body: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quote = false;
    let mut start = 0;
    for (i, c) in body.char_indices() {
        match c {
            '"' => in_quote = !in_quote,
            ',' if !in_quote => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    parts
}

/// значение ключа в `A@{ … }`: в кавычках или до запятой
fn prop(body: &str, key: &str) -> String {
    prop_parts(body)
        .iter()
        .filter_map(|part| part.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map(|(_, v)| {
            let v = v.trim();
            clean_label(quoted(v).unwrap_or(v))
        })
        .unwrap_or_default()
}

fn id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn link_char(c: char) -> bool {
    matches!(c, '-' | '.' | '=')
}

pub(crate) struct Link {
    pub(crate) stroke: Stroke,
    pub(crate) start: End,
    pub(crate) end: End,
    pub(crate) label: Option<String>,
}

pub(crate) struct Lexer<'a> {
    pub(crate) s: &'a [char],
    pub(crate) i: usize,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(s: &'a [char]) -> Self {
        Self { s, i: 0 }
    }

    pub(crate) fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    pub(crate) fn at(&self, k: usize) -> Option<char> {
        self.s.get(self.i + k).copied()
    }

    pub(crate) fn has(&self, w: &str) -> bool {
        w.chars().enumerate().all(|(k, c)| self.at(k) == Some(c))
    }

    /// пробелы, табы, концы строк и «;»
    pub(crate) fn ws(&mut self) {
        while self.peek().is_some_and(|c| c.is_whitespace() || c == ';') {
            self.i += 1;
        }
    }

    /// пробелы и табы в пределах строки
    pub(crate) fn sp(&mut self) {
        while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
    }

    pub(crate) fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// слово из знаков идентификатора; пустое, если курсор не на слове.
    /// Дефис внутри — часть имени (`api-gateway`), если с него не начинается
    /// оператор связи: раньше слово обрывалось, и одинокий `-` сканера связи
    /// делал из одного узла два фиктивных
    pub(crate) fn word(&mut self) -> String {
        let a = self.i;
        while self
            .peek()
            .is_some_and(|c| id_char(c) || (c == '-' && !self.starts_edge(self.i)))
        {
            self.i += 1;
        }
        self.s[a..self.i].iter().collect()
    }

    /// начинается ли с позиции `at` оператор связи. Длинные операции идут
    /// на `--`/`-.`; одиночный дефис — стрелки диаграммы последовательности
    /// (`->`, `-x`, `-)`) и её же `->>`
    fn starts_edge(&self, at: usize) -> bool {
        matches!(self.s.get(at + 1), Some('-' | '.' | '>' | 'x' | ')'))
    }

    /// ключевое слово целиком и без учёта регистра; за ним — не идентификатор
    pub(crate) fn keyword(&mut self, kw: &str) -> bool {
        let n = kw.chars().count();
        let ok = self.i + n <= self.s.len()
            && self.s[self.i..self.i + n]
                .iter()
                .zip(kw.chars())
                .all(|(a, b)| a.eq_ignore_ascii_case(&b))
            && !self.at(n).is_some_and(id_char);
        if ok {
            self.i += n;
        }
        ok
    }

    /// связь начинается здесь: тело или открывающий наконечник `<`, `o`, `x`
    pub(crate) fn at_link(&self) -> bool {
        self.peek().is_some_and(link_char)
            || matches!(self.peek(), Some('<' | 'o' | 'x') if self.at(1).is_some_and(link_char))
    }

    /// текст до конца оператора (конец строки или «;»); кавычки перепрыгиваются
    pub(crate) fn statement(&mut self) -> String {
        let a = self.i;
        let mut quote = false;
        while let Some(c) = self.peek() {
            match c {
                '"' => quote = !quote,
                '\n' | '\r' | ';' if !quote => break,
                _ => {}
            }
            self.i += 1;
        }
        self.s[a..self.i].iter().collect()
    }

    /// до конца строки
    pub(crate) fn line(&mut self) {
        while self.peek().is_some_and(|c| c != '\n') {
            self.i += 1;
        }
    }

    /// текст до закрывающей последовательности (включительно); `None` — не закрылась
    pub(crate) fn until(&mut self, close: &str) -> Option<String> {
        let close: Vec<char> = close.chars().collect();
        let mut j = self.i;
        while j + close.len() <= self.s.len() {
            if self.s[j..j + close.len()] == close[..] {
                let text = self.s[self.i..j].iter().collect();
                self.i = j + close.len();
                return Some(text);
            }
            j += 1;
        }
        None
    }

    /// закрывающий наконечник связи
    pub(crate) fn tip(&mut self) -> End {
        match self.peek() {
            Some('>') => {
                self.i += 1;
                End::Arrow
            }
            // `o` и `x` — наконечник, только если дальше не идентификатор узла
            Some('o') if !self.at(1).is_some_and(id_char) => {
                self.i += 1;
                End::Circle
            }
            Some('x') if !self.at(1).is_some_and(id_char) => {
                self.i += 1;
                End::Cross
            }
            _ => End::None,
        }
    }

    /// связь: `-->`, `---`, `-.->`, `==>`, `<-->`, `--o`, `--x`, `-- текст -->`,
    /// `-->|текст|`. Текст между половинами — только у двухзнаковой связи
    /// без наконечника: `A -- B --> C` несёт подпись, а `A --- B --> C` — нет
    pub(crate) fn link(&mut self) -> Option<Link> {
        let save = self.i;
        let mut start = End::None;
        let mut bare = true;
        match self.peek() {
            Some(c @ ('<' | 'o' | 'x')) if self.at(1).is_some_and(link_char) => {
                start = match c {
                    '<' => End::Arrow,
                    'o' => End::Circle,
                    _ => End::Cross,
                };
                bare = false;
                self.i += 1;
            }
            _ => {}
        }
        let mut stroke = Stroke::Solid;
        let mut len = 0;
        while let Some(c) = self.peek() {
            if !link_char(c) {
                break;
            }
            if c == '.' {
                stroke = Stroke::Dotted;
            } else if c == '=' && stroke != Stroke::Dotted {
                stroke = Stroke::Thick;
            }
            len += 1;
            self.i += 1;
        }
        if len == 0 {
            self.i = save;
            return None;
        }
        let mut end = self.tip();
        let mut label = None;
        if len == 2 && bare && end == End::None {
            self.sp();
            let second = self.second_half()?;
            let text: String = self.s[self.i..second].iter().collect();
            label = Some(text.trim().to_string());
            self.i = second;
            while self.peek().is_some_and(link_char) {
                self.i += 1;
            }
            end = self.tip();
        }
        self.sp();
        if self.eat('|') {
            label = Some(self.until("|")?);
        }
        Some(Link {
            stroke,
            start,
            end,
            label: label.filter(|l| !l.trim().is_empty()),
        })
    }

    /// где на этой строке начинается вторая половина связи с текстом
    pub(crate) fn second_half(&self) -> Option<usize> {
        let mut j = self.i;
        while j < self.s.len() && !matches!(self.s[j], '\n' | '\r' | ';') {
            if link_char(self.s[j]) {
                let run = self.s[j..].iter().take_while(|&&c| link_char(c)).count();
                if run >= 2 {
                    return Some(j);
                }
                j += run.max(1);
            } else {
                j += 1;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(flow: &Flow) -> Vec<&str> {
        flow.nodes.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn simple_chain_with_direction() {
        let f = parse("flowchart LR\n  A --> B --> C\n").unwrap();
        assert_eq!(f.dir, Dir::Lr);
        assert_eq!(ids(&f), ["A", "B", "C"]);
        assert_eq!(
            f.edges.iter().map(|e| (e.from, e.to)).collect::<Vec<_>>(),
            [(0, 1), (1, 2)]
        );
        assert_eq!(f.edges[0].end, End::Arrow);
        assert_eq!(f.edges[0].start, End::None);
        assert_eq!(parse("graph TD\nA-->B\n").unwrap().dir, Dir::Tb);
        assert_eq!(parse("graph\nA-->B\n").unwrap().dir, Dir::Tb);
    }

    #[test]
    fn link_kinds() {
        let f = parse("graph LR\nA --> B\nA --- B\nA -.-> B\nA ==> B\nA <--> B\nA o--o B\nA x--x B\nA --o B\nA --x B\nA <-- B\nA === B\n")
            .unwrap();
        let ends = |i: usize| (f.edges[i].start, f.edges[i].end, f.edges[i].stroke);
        assert_eq!(ends(0), (End::None, End::Arrow, Stroke::Solid));
        assert_eq!(ends(1), (End::None, End::None, Stroke::Solid));
        assert_eq!(ends(2), (End::None, End::Arrow, Stroke::Dotted));
        assert_eq!(ends(3), (End::None, End::Arrow, Stroke::Thick));
        assert_eq!(ends(4), (End::Arrow, End::Arrow, Stroke::Solid));
        assert_eq!(ends(5), (End::Circle, End::Circle, Stroke::Solid));
        assert_eq!(ends(6), (End::Cross, End::Cross, Stroke::Solid));
        assert_eq!(ends(7), (End::None, End::Circle, Stroke::Solid));
        assert_eq!(ends(8), (End::None, End::Cross, Stroke::Solid));
        assert_eq!(ends(9), (End::Arrow, End::None, Stroke::Solid));
        assert_eq!(ends(10), (End::None, End::None, Stroke::Thick));
    }

    #[test]
    fn edge_labels() {
        let f = parse(
            "graph TD\nA -->|yes| B\nC -- no --> D\nE -. maybe .-> F\nG == sure ==> H\nI --- J\n",
        )
        .unwrap();
        let labels: Vec<Option<&str>> = f.edges.iter().map(|e| e.label.as_deref()).collect();
        assert_eq!(
            labels,
            [Some("yes"), Some("no"), Some("maybe"), Some("sure"), None]
        );
        assert_eq!(f.edges[2].stroke, Stroke::Dotted);
        assert_eq!(f.edges[3].stroke, Stroke::Thick);
        // три знака — связь без текста, `B` — узел
        let f = parse("graph TD\nA --- B --> C\n").unwrap();
        assert_eq!(ids(&f), ["A", "B", "C"]);
        assert_eq!(f.edges[0].label, None);
    }

    #[test]
    fn ampersand_lists_make_every_pair() {
        let f = parse("graph TD\nA & B --> C & D\n").unwrap();
        assert_eq!(ids(&f), ["A", "B", "C", "D"]);
        assert_eq!(
            f.edges.iter().map(|e| (e.from, e.to)).collect::<Vec<_>>(),
            [(0, 2), (0, 3), (1, 2), (1, 3)]
        );
    }

    #[test]
    fn shapes_and_labels() {
        let f = parse(concat!(
            "graph TD\n",
            "a[Rectangle]\nb(Rounded)\nc([Stadium])\nd[[Subroutine]]\ne[(Database)]\n",
            "f((Circle))\ng{Decision?}\nh{{Hexagon}}\ni[/Parallelogram/]\n",
            "j[\"Quoted text\"]\nk[Two<br/>lines]\nl[a &amp; b &lt;tags&gt;]\n",
            "m[#9829;]\nn[\"#quot;quoted#quot;\"]\no@{ shape: stadium, label: \"New form\" }\n",
            "p[**bold** and `code`]\n"
        ))
        .unwrap();
        let shapes: Vec<Shape> = f.nodes.iter().map(|n| n.shape).collect();
        assert_eq!(
            shapes,
            [
                Shape::Rect,
                Shape::Rounded,
                Shape::Stadium,
                Shape::Subroutine,
                Shape::Cylinder,
                Shape::Circle,
                Shape::Decision,
                Shape::Hexagon,
                Shape::Rect,
                Shape::Rect,
                Shape::Rect,
                Shape::Rect,
                Shape::Rect,
                Shape::Rect,
                Shape::Stadium,
                Shape::Rect
            ]
        );
        let label = |i: usize| f.nodes[i].label.as_str();
        assert_eq!(label(9), "Quoted text");
        assert_eq!(label(10), "Two\nlines");
        assert_eq!(label(11), "a & b <tags>");
        assert_eq!(label(12), "\u{2665}");
        assert_eq!(label(13), "\"quoted\"");
        assert_eq!(label(14), "New form");
        assert_eq!(label(15), "bold and code");
        // иконка — не текст
        let f = parse("graph TD\na[fa:fa-car Car]\nb[fa:fa-car]\n").unwrap();
        assert_eq!(f.nodes[0].label, "Car");
        assert_eq!(f.nodes[1].label, "fa:fa-car");
    }

    #[test]
    fn later_declaration_sets_label_and_shape() {
        let f = parse("graph TD\nA[Start] --> B\nB(again) --> A\n").unwrap();
        assert_eq!(f.nodes.len(), 2);
        assert_eq!(f.nodes[1].label, "again");
        assert_eq!(f.nodes[1].shape, Shape::Rounded);
        assert_eq!(f.nodes[0].label, "Start");
    }

    #[test]
    fn decoration_and_comments_are_skipped() {
        let f = parse(concat!(
            "%%{ init: { 'theme': 'dark' } }%%\n",
            "graph TD\n",
            "  %% comment\n",
            "  classDef big font-size:30px\n",
            "  class A big\n",
            "  style B fill:#f9f,stroke:#333\n",
            "  linkStyle 0 stroke-width:2px\n",
            "  click A \"https://example.com\" \"tooltip\"\n",
            "  A:::big --> B\n",
            "  accTitle: title\n",
            "  accDescr: description\n",
        ))
        .unwrap();
        assert_eq!(ids(&f), ["A", "B"]);
        assert_eq!(f.edges.len(), 1);
    }

    #[test]
    fn subgraphs_collect_members() {
        let f = parse(concat!(
            "graph TD\n",
            "  subgraph one [First]\n",
            "    A --> B\n",
            "  end\n",
            "  subgraph two\n",
            "    C\n",
            "  end\n",
            "  A --> C\n",
            "  subgraph \"Quoted title\"\n",
            "    D\n",
            "  end\n",
        ))
        .unwrap();
        assert_eq!(f.clusters.len(), 3);
        assert_eq!(f.clusters[0].title.as_deref(), Some("First"));
        assert_eq!(f.clusters[1].title.as_deref(), Some("two"));
        assert_eq!(f.clusters[2].title.as_deref(), Some("Quoted title"));
        assert_eq!(f.clusters[0].members, [0, 1]);
        assert_eq!(f.clusters[1].members, [2]);
        let clusters: Vec<Option<usize>> = f.nodes.iter().map(|n| n.cluster).collect();
        assert_eq!(clusters, [Some(0), Some(0), Some(1), Some(2)]);
        // узел, упомянутый внутри подграфа, — его член
        let f = parse(concat!(
            "flowchart TB\n",
            "  c1-->a2\n",
            "  subgraph one\n    a1-->a2\n  end\n",
            "  subgraph three\n    c1-->c2\n  end\n",
            "  subgraph four\n    c1\n  end\n",
        ))
        .unwrap();
        let clusters: Vec<Option<usize>> = f.nodes.iter().map(|n| n.cluster).collect();
        // c1 → three, a2 упомянут в one, a1 → one, c2 → three; четыре узла
        assert_eq!(clusters, [Some(1), Some(0), Some(0), Some(1)]);
        assert!(f.clusters[2].members.is_empty());
    }

    #[test]
    fn not_a_flowchart() {
        assert!(parse("").is_none());
        assert!(parse("sequenceDiagram\n").is_none());
        assert!(parse("pie title x\n").is_none());
        assert!(parse("flowchart XX\nA --> B\n").is_none());
    }

    #[test]
    fn broken_source_is_not_parsed() {
        // не закрылась фигура; связь без узла; мусор в конце оператора; петля;
        // связь с подграфом
        assert!(parse("graph TD\nA[Start\n").is_none());
        assert!(parse("graph TD\nA -->\n").is_none());
        assert!(parse("graph TD\nA --> B oops\n").is_none());
        assert!(parse("graph TD\nA --> A\n").is_none());
        assert!(parse("graph TD\nsubgraph S\nA\nend\nB --> S\n").is_none());
        assert!(parse("graph TD\nsubgraph S\nsubgraph T\nA\nend\nB\nend\n").is_none());
        // пустая схема
        assert!(parse("graph TD\n").unwrap().nodes.is_empty());
    }

    #[test]
    fn limits() {
        let mut src = String::from("graph TD\n");
        for i in 0..201 {
            src.push_str(&format!("n{i}\n"));
        }
        assert!(parse(&src).is_none());
    }
}
