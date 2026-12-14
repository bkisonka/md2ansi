//! Диаграмма классов (`classDiagram`): разбор исходника в граф — классы
//! узлами с членами в подписи, связи рёбрами: наследование треугольником,
//! композиция и агрегация ромбами, ассоциация стрелкой, зависимость
//! пунктиром.
//!
//! Разбор строгий там, где строг сам mermaid: незакрытый блок членов,
//! мусор в хвосте строки — схема не разобрана, рендерер показывает
//! исходник. Заметки, `style`/`classDef`/`click` и ссылки пропускаются.
//! Направление наследования сохраняется: треугольник стоит у родителя
//! (`A <|-- B` — у A), остриё реализации — у интерфейса (`A ..|> B` — у B).
//! Члены — строки подписи под именем класса; аннотация `<<interface>>`
//! ложится строкой первой. Кардинальности `"1"`, `"*"` — текстом у концов.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_CLASSES: usize = 200;
const MAX_LINKS: usize = 400;

/// операторы оформления — пропускаются до конца строки
const SKIPS: &[&str] = &[
    "classDef", "style", "click", "cssClass", "callback", "link", "accTitle", "accDescr",
];

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut b = Builder {
        lx: Lexer::new(&s),
        ids: HashMap::new(),
        cluster_ids: HashMap::new(),
        flow: Flow {
            dir: Dir::Tb,
            nodes: Vec::new(),
            edges: Vec::new(),
            clusters: Vec::new(),
        },
        stack: vec![None],
        broken: false,
    };
    loop {
        b.lx.ws();
        if b.lx.peek() == Some('%') {
            b.lx.line();
        } else {
            break;
        }
    }
    if !b.lx.keyword("classDiagram") {
        return None;
    }
    loop {
        b.lx.ws();
        match b.lx.peek() {
            None => break,
            Some('%') => {
                b.lx.line();
                continue;
            }
            Some('}') => {
                // конец блока членов или namespace
                if b.stack.len() > 1 {
                    b.stack.pop();
                } else {
                    b.broken = true;
                }
                b.lx.statement();
                continue;
            }
            _ => {}
        }
        if b.lx.keyword("note") {
            // `note "текст"` или `note for Класс "текст"` — пропустить
            b.lx.statement();
            continue;
        }
        if b.lx.keyword("direction") {
            b.lx.sp();
            b.flow.dir = match b.lx.word().to_lowercase().as_str() {
                "tb" | "td" => Dir::Tb,
                "bt" => Dir::Bt,
                "lr" => Dir::Lr,
                "rl" => Dir::Rl,
                _ => return None,
            };
            continue;
        }
        if b.lx.keyword("namespace") {
            b.namespace();
            continue;
        }
        if b.lx.keyword("class") {
            b.statement()?;
            continue;
        }
        if SKIPS.iter().any(|k| b.lx.keyword(k)) {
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

struct Builder<'a> {
    lx: Lexer<'a>,
    ids: HashMap<String, usize>,
    cluster_ids: HashMap<String, usize>,
    flow: Flow,
    stack: Vec<Option<usize>>,
    broken: bool,
}

impl<'a> Builder<'a> {
    fn statement(&mut self) -> Option<()> {
        self.lx.sp();
        let name = self.class_name()?;
        self.lx.sp();
        // кардинальность слева: `Customer "1" --> "* Ticket`
        let mut from_card = None;
        if self.lx.peek() == Some('"') {
            self.lx.i += 1;
            from_card = Some(clean_label(&self.lx.until("\"")?));
            self.lx.sp();
        }
        // связь: `<|--`, `*--`, `o--`, `-->`, `--`, `..>`, `..|>`, `..`,
        // `--|>`, `--*`, `--o`
        if self.link_starts() {
            let a = self.class(&name)?;
            return self.link(a, from_card);
        }
        if self.lx.peek() == Some('{') {
            self.lx.i += 1;
            return self.members(&name);
        }
        // `Класс : член` — одна строка членов
        if self.lx.peek() == Some(':') {
            self.lx.i += 1;
            let member = self.lx.statement();
            let i = self.class(&name)?;
            self.push_member(i, &member);
            return match self.lx.peek() {
                None | Some('\n') | Some('\r') | Some(';') => Some(()),
                _ => None,
            };
        }
        // аннотация: `class Shape <<abstract>>` — первой строкой подписи
        if self.lx.has("<<") {
            self.lx.i += 2;
            let stereo = clean_label(&self.lx.until(">>")?);
            let i = self.class(&name)?;
            self.push_first_member(i, &format!("<<{stereo}>>"));
            return match self.lx.peek() {
                None | Some('\n') | Some('\r') | Some(';') => Some(()),
                _ => None,
            };
        }
        // голое объявление; хвост строки — мусор
        self.class(&name)?;
        match self.lx.peek() {
            None | Some('\n') | Some('\r') | Some(';') => Some(()),
            _ => None,
        }
    }

    /// имя класса: слово с дженериком `Имя~T~`
    fn class_name(&mut self) -> Option<String> {
        let mut name = self.lx.word();
        if name.is_empty() {
            return None;
        }
        if self.lx.has("~") {
            self.lx.i += 1;
            name.push('~');
            name.push_str(&self.lx.until("~")?);
            name.push('~');
        }
        Some(name)
    }

    /// связь начинается с текущей позиции
    fn link_starts(&self) -> bool {
        matches!(self.lx.peek(), Some('<' | '*' | 'o' | '-' | '.'))
            && (self.lx.has("<|--")
                || self.lx.has("..|>")
                || self.lx.has("--|>")
                || self.lx.has("..>")
                || self.lx.has("*--")
                || self.lx.has("o--")
                || self.lx.has("-->")
                || self.lx.has("--*")
                || self.lx.has("--o")
                || self.lx.has("..")
                || self.lx.has("--"))
    }

    /// связь: класс слева, стрелка, класс справа, метка
    fn link(&mut self, a: usize, from_card: Option<String>) -> Option<()> {
        // (текст, пунктир, наконечник слева, наконечник справа)
        let (text, dotted, start, end) = [
            ("<|--", (false, Some(End::Triangle), None)),
            ("..|>", (true, None, Some(End::Triangle))),
            ("--|>", (false, None, Some(End::Triangle))),
            ("..>", (true, None, Some(End::Arrow))),
            ("*--", (false, Some(End::DiamondFill), None)),
            ("o--", (false, Some(End::Diamond), None)),
            ("-->", (false, None, Some(End::Arrow))),
            // ромб композиции/агрегации — у ВЛАДЕЛЬЦА, правого конца:
            // `Wheel --* Car` ставит ромб у Car, как и `Car *-- Wheel`
            ("--*", (false, None, Some(End::DiamondFill))),
            ("--o", (false, None, Some(End::Diamond))),
            ("..", (true, None, None)),
            ("--", (false, None, None)),
        ]
        .into_iter()
        .find(|(p, _)| self.lx.has(p))
        .map(|(p, k)| {
            let (dotted, start, end) = k;
            (p, dotted, start, end)
        })?;
        self.lx.i += text.chars().count();
        self.lx.sp();
        // кардинальность у правого конца
        let mut to_card = None;
        if self.lx.peek() == Some('"') {
            self.lx.i += 1;
            to_card = Some(clean_label(&self.lx.until("\"")?));
            self.lx.sp();
        }
        let name_b = self.class_name()?;
        let b = self.class(&name_b)?;
        self.lx.sp();
        let mut label = None;
        if self.lx.peek() == Some(':') {
            self.lx.i += 1;
            let text = self.lx.statement();
            label = Some(clean_label(&text));
        }
        match self.lx.peek() {
            None | Some('\n') | Some('\r') | Some(';') => {}
            _ => return None,
        }
        if a == b || self.flow.edges.len() >= MAX_LINKS {
            self.broken = true;
            return Some(());
        }
        self.flow.edges.push(Edge {
            from: a,
            to: b,
            label: label.filter(|l| !l.is_empty()),
            stroke: if dotted {
                Stroke::Dotted
            } else {
                Stroke::Solid
            },
            start: start.unwrap_or(End::None),
            end: end.unwrap_or(End::None),
            from_card,
            to_card,
        });
        Some(())
    }

    /// блок членов: `Класс { строки }` — каждая строка в подпись
    fn members(&mut self, name: &str) -> Option<()> {
        let i = self.class(name)?;
        loop {
            self.lx.ws();
            match self.lx.peek() {
                Some('}') => {
                    self.lx.statement();
                    break;
                }
                None => return None,
                Some('%') => {
                    self.lx.line();
                    continue;
                }
                _ => {}
            }
            let member = self.lx.statement();
            self.push_member(i, &member);
        }
        Some(())
    }

    /// строку в НАЧАЛО подписи класса: аннотация живёт над членами
    fn push_first_member(&mut self, i: usize, line: &str) {
        let node = &mut self.flow.nodes[i];
        if node.label.lines().any(|l| l == line) {
            return;
        }
        let mut label = line.to_string();
        if !node.label.is_empty() {
            label.push('\n');
            label.push_str(&node.label);
        }
        node.label = label;
    }

    /// строку члена в подпись класса: видимостями (`+ - # ~`) как есть,
    /// обрамление кавычек снято
    fn push_member(&mut self, i: usize, member: &str) {
        let member = clean_label(member);
        if member.is_empty() {
            return;
        }
        let node = &mut self.flow.nodes[i];
        if !node.label.is_empty() {
            node.label.push('\n');
        }
        node.label.push_str(&member);
    }

    /// класс: узел при первом упоминании
    fn class(&mut self, id: &str) -> Option<usize> {
        if self.cluster_ids.contains_key(id) {
            // связь с namespace целиком: рамку не нарисовать
            self.broken = true;
            return None;
        }
        let cluster = *self.stack.last()?;
        Some(match self.ids.get(id) {
            Some(&i) => i,
            None => {
                let i = self.flow.nodes.len();
                if i >= MAX_CLASSES {
                    self.broken = true;
                    return None;
                }
                self.flow.nodes.push(Node {
                    label: id.to_string(),
                    shape: super::flow::Shape::Rect,
                    cluster,
                });
                if let Some(c) = cluster {
                    self.flow.clusters[c].members.push(i);
                }
                self.ids.insert(id.to_string(), i);
                i
            }
        })
    }

    fn namespace(&mut self) {
        self.lx.sp();
        let name = self.lx.word();
        self.lx.sp();
        if name.is_empty() || self.lx.peek() != Some('{') {
            self.broken = true;
            return;
        }
        self.lx.i += 1;
        let idx = match self.cluster_ids.get(&name) {
            Some(&i) => i,
            None => {
                let i = self.flow.clusters.len();
                self.flow.clusters.push(Cluster {
                    title: Some(clean_label(&name)),
                    members: Vec::new(),
                });
                self.cluster_ids.insert(name.clone(), i);
                i
            }
        };
        // вложенный namespace — исходник: раскладка умеет один уровень
        if self.stack.iter().any(|c| c.is_some()) {
            self.broken = true;
        }
        self.stack.push(Some(idx));
    }
}

#[cfg(test)]
mod dbg {
    use super::*;
    #[test]
    fn dbg_trace() {
        for (k, src) in [
            ("gen", "classDiagram\n  class Square~Shape~\n"),
            (
                "ns",
                "classDiagram\n  namespace Auth {\n    class Login\n  }\n",
            ),
            ("mem", "classDiagram\n  class B{\n    +x\n    -y\n  }\n"),
        ] {
            match parse(src) {
                Some(f) => println!(
                    "{k}: OK {:?}",
                    f.nodes.iter().map(|n| n.label.clone()).collect::<Vec<_>>()
                ),
                None => println!("{k}: None"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(flow: &Flow) -> Vec<&str> {
        flow.nodes.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn inheritance_points_at_the_parent() {
        let flow = parse("classDiagram\n  Animal <|-- Dog\n").unwrap();
        assert_eq!(labels(&flow), ["Animal", "Dog"]);
        let e = &flow.edges[0];
        // треугольник у родителя — слева
        assert_eq!((e.from, e.to), (0, 1));
        assert_eq!(e.start, End::Triangle);
        assert_eq!(e.end, End::None);
        assert_eq!(e.stroke, Stroke::Solid);
    }

    #[test]
    fn composition_aggregation_dependency() {
        let flow = parse(
            "classDiagram\n  Brain *-- Body\n  Wings o-- Bird\n  Fuel ..> Engine\n  A ..|> I\n",
        )
        .unwrap();
        let kinds: Vec<(End, Stroke)> = flow.edges.iter().map(|e| (e.start, e.stroke)).collect();
        assert_eq!(
            kinds,
            [
                (End::DiamondFill, Stroke::Solid),
                (End::Diamond, Stroke::Solid),
                (End::None, Stroke::Dotted),
                (End::None, Stroke::Dotted),
            ]
        );
        // остриё реализации — у интерфейса (справа)
        assert_eq!(flow.edges[3].end, End::Triangle);
    }

    #[test]
    fn members_go_into_the_label() {
        let flow = parse(
            "classDiagram\n  class BankAccount{\n    +String owner\n    -balance\n    +deposit(amount) bool\n  }\n",
        )
        .unwrap();
        assert_eq!(
            labels(&flow),
            ["BankAccount\n+String owner\n-balance\n+deposit(amount) bool"]
        );
        // то же одной строкой на члена
        let flow = parse("classDiagram\n  Foo : +int x\n  Foo : bar()\n").unwrap();
        assert_eq!(labels(&flow), ["Foo\n+int x\nbar()"]);
    }

    #[test]
    fn generics_stay_in_the_name() {
        let flow =
            parse("classDiagram\n  class Square~Shape~\n  Shape <|-- Square~Shape~\n").unwrap();
        assert_eq!(labels(&flow), ["Square~Shape~", "Shape"]);
        assert_eq!(flow.edges.len(), 1);
    }

    #[test]
    fn cardinalities_are_labels() {
        let flow = parse("classDiagram\n  Customer \"1\" --> \"*\" Ticket : buys\n").unwrap();
        let e = &flow.edges[0];
        assert_eq!(e.from_card.as_deref(), Some("1"));
        assert_eq!(e.to_card.as_deref(), Some("*"));
        assert_eq!(e.label.as_deref(), Some("buys"));
        assert_eq!(e.end, End::Arrow);
    }

    #[test]
    fn namespace_is_a_frame() {
        let flow =
            parse("classDiagram\n  namespace Auth {\n    class Login\n  }\n  Login --> Guard\n")
                .unwrap();
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("Auth"));
        let login = flow.nodes.iter().position(|n| n.label == "Login").unwrap();
        assert_eq!(flow.nodes[login].cluster, Some(0));
    }

    #[test]
    fn skipped_statements() {
        let flow = parse(
            "classDiagram\n  %% комментарий\n  note \"заметка\"\n  note for A \"о нём\"\n  classDef big font-size:30px\n  style B fill:#f9f\n  A --> B\n",
        )
        .unwrap();
        assert_eq!(labels(&flow), ["A", "B"]);
        assert_eq!(flow.edges.len(), 1);
    }

    #[test]
    fn broken_source() {
        // незакрытый блок членов
        assert!(parse("classDiagram\n  class A {\n    +int x\n").is_none());
        // незакрытый дженерик
        assert!(parse("classDiagram\n  class A~T\n").is_none());
        // мусор в хвосте объявления
        assert!(parse("classDiagram\n  class A хвост\n").is_none());
        // лишняя скобка
        assert!(parse("classDiagram\n  }\n").is_none());
        // пусто и не то
        assert!(parse("classDiagram\n").unwrap().nodes.is_empty());
        assert!(parse("erDiagram\n  A ||--|| B\n").is_none());
    }

    #[test]
    fn limits() {
        let many: String = (0..MAX_LINKS + 1)
            .map(|i| format!("A{i} --> B{i}\n"))
            .collect();
        assert!(parse(&format!("classDiagram\n{many}")).is_none());
    }
}
