//! ER-диаграмма (`erDiagram`): разбор исходника в граф — сущности узлами
//! с атрибутами в подписи, связи рёбрами с кардинальностью у концов.
//!
//! Разбор строгий там, где строг сам mermaid: незакрытый блок атрибутов,
//! связь без кардинальности, мусор в хвосте — схема не разобрана, рендерер
//! показывает исходник. Стили (`style`, `classDef`, `:::`) и комментарии
//! пропускаются. Кардинальность рисуется текстом у конца связи (`1`,
//! `0..1`, `0..*`, `1..*`), отождествляющая связь — сплошной линией,
//! не отождествляющая (`..`) — пунктиром.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_ENTITIES: usize = 200;
const MAX_RELATIONSHIPS: usize = 400;

/// операторы оформления — пропускаются до конца строки
const SKIPS: &[&str] = &[
    "classDef", "class", "style", "click", "accTitle", "accDescr",
];

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut b = Builder {
        lx: Lexer::new(&s),
        ids: HashMap::new(),
        cluster_ids: HashMap::new(),
        flow: Flow {
            dir: Dir::Lr,
            nodes: Vec::new(),
            edges: Vec::new(),
            clusters: Vec::new(),
        },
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
    if !b.lx.keyword("erDiagram") {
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
                // конец блока атрибутов или подграфа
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
        if b.lx.keyword("subgraph") {
            b.subgraph();
            continue;
        }
        if b.lx.keyword("end") {
            // `end` закрывает подграф (у атрибутов блок — фигурными)
            if b.stack.len() > 1 {
                b.stack.pop();
            } else {
                b.broken = true;
            }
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
    /// незакрытый блок, связь с подграфом, мусор в хвосте — исходник
    broken: bool,
}

impl<'a> Builder<'a> {
    fn statement(&mut self) -> Option<()> {
        // сущность: `ИМЯ`, `ИМЯ {атрибуты}` или `ИМЯ связь ИМЯ : метка`
        let name = self.lx.word();
        if name.is_empty() {
            return None;
        }
        self.lx.sp();
        // связь начинается маркером кардинальности или линией `..`
        if matches!(
            self.lx.peek(),
            Some('|') | Some('o') | Some('}') | Some('.')
        ) {
            let a = self.entity(&name)?;
            return self.relationship(a);
        }
        if self.lx.peek() == Some('{') {
            self.lx.i += 1;
            let i = self.entity(&name)?;
            // атрибуты дописываются в подпись сущности
            let mut lines = Vec::new();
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
                    Some(_) => {}
                }
                let head = self.lx.statement();
                let attr = attribute_line(head.trim())?;
                lines.push(attr);
            }
            // имя сущности — первая строка подписи, прежние атрибуты
            // сохраняются
            let existing = self.flow.nodes[i].label.clone();
            let (name, prev) = existing.split_once('\n').unwrap_or((&existing, ""));
            let mut all = vec![name.to_string()];
            all.extend(prev.lines().map(String::from));
            all.extend(lines);
            self.flow.nodes[i].label = all.join("\n");
            return Some(());
        }
        // хвост без связи — просто объявление сущности
        if let Some(open) = self.lx.peek() {
            if open != '\n' && open != '\r' && open != ';' {
                // `ИМЯ [псевдоним]`? у mermaid его нет — мусор
                return None;
            }
        }
        self.entity(&name)?;
        Some(())
    }

    /// сущность: узел при первом упоминании
    fn entity(&mut self, id: &str) -> Option<usize> {
        if self.cluster_ids.contains_key(id) {
            // связь с подграфом целиком: рамку не нарисовать
            self.broken = true;
            return None;
        }
        let cluster = *self.stack.last()?;
        Some(match self.ids.get(id) {
            Some(&i) => i,
            None => {
                let i = self.flow.nodes.len();
                if i >= MAX_ENTITIES {
                    self.broken = true;
                    return None;
                }
                self.flow.nodes.push(Node {
                    label: id.to_string(),
                    // Shape по умолчанию ставится ниже вместе с псевдонимом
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

    /// связь: `A ||--o{ B : метка` или `A |o..o| B`
    fn relationship(&mut self, a: usize) -> Option<()> {
        // кардинальность слева: `||`, `|o`, `}o`, `}|`
        let left = self.cardinality()?;
        // линия: `--` отождествляющая, `..` нет
        let stroke = if self.lx.has("--") {
            self.lx.i += 2;
            Stroke::Solid
        } else if self.lx.has("..") {
            self.lx.i += 2;
            Stroke::Dotted
        } else {
            return None;
        };
        // кардинальность справа
        let right = self.cardinality()?;
        self.lx.sp();
        let b = self.lx.word();
        if b.is_empty() {
            return None;
        }
        self.lx.sp();
        let label = if self.lx.peek() == Some(':') {
            self.lx.i += 1;
            let text = self.lx.statement();
            clean_label(&text)
        } else {
            match self.lx.peek() {
                None | Some('\n') | Some('\r') | Some(';') => String::new(),
                _ => return None,
            }
        };
        let b = self.entity(&b)?;
        if a == b || self.flow.edges.len() >= MAX_RELATIONSHIPS {
            self.broken = true;
            return Some(());
        }
        self.flow.edges.push(Edge {
            from: a,
            to: b,
            label: (!label.is_empty()).then_some(label),
            stroke,
            start: End::None,
            end: End::None,
            from_card: Some(left),
            to_card: Some(right),
        });
        Some(())
    }

    /// маркер кардинальности. У mermaid маркеры сторон-specific: `|o`,
    /// `}o`, `}|` — слева, `o|`, `o{`, `|{` — справа, `||` — с обеих; каждый
    /// маркер читается однозначно
    fn cardinality(&mut self) -> Option<String> {
        let card = match (self.lx.peek()?, self.lx.at(1)?) {
            ('|', '|') => "1",
            ('|', 'o') | ('o', '|') => "0..1",
            ('|', '{') => "1..*",
            ('o', '{') | ('}', 'o') => "0..*",
            ('}', '|') => "1..*",
            _ => return None,
        };
        self.lx.i += 2;
        Some(card.to_string())
    }

    fn subgraph(&mut self) {
        let head = self.lx.statement();
        let head = head.trim();
        let idx = match self.cluster_ids.get(head) {
            Some(&i) => i,
            None => {
                let i = self.flow.clusters.len();
                let title = (!head.is_empty()).then(|| clean_label(head));
                self.flow.clusters.push(Cluster {
                    title,
                    members: Vec::new(),
                });
                self.cluster_ids.insert(head.to_string(), i);
                i
            }
        };
        // вложенная рамка — исходник: раскладка умеет один уровень
        if self.stack.iter().any(|c| c.is_some()) {
            self.broken = true;
        }
        self.stack.push(Some(idx));
    }
}

/// строка атрибута: `тип имя [PK|FK|UK…] ["комментарий"]` — в подпись идёт
/// тип и имя, ключи — пометкой
fn attribute_line(line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // комментарий в кавычках в конце — не рисуется
    let line = line.split('"').next().unwrap_or(line).trim_end();
    if line.is_empty() {
        return None;
    }
    let mut words = line.split_whitespace();
    let kind = words.next()?.trim_end_matches('?').to_string();
    let name = words.next()?.to_string();
    let mut out = format!("{kind} {name}");
    let rest = words.collect::<Vec<_>>().join(" ");
    let keys: Vec<&str> = rest
        .split(',')
        .map(|k| k.trim())
        .filter(|k| matches!(*k, "PK" | "FK" | "UK"))
        .collect();
    if !keys.is_empty() {
        out.push_str(&format!(" ({})", keys.join(", ")));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(flow: &Flow) -> Vec<String> {
        flow.nodes.iter().map(|n| n.label.clone()).collect()
    }

    #[test]
    fn relationships_and_cards() {
        let flow =
            parse("erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  CUSTOMER |o..o| CAR : owns\n")
                .unwrap();
        assert_eq!(labels(&flow), ["CUSTOMER", "ORDER", "CAR"]);
        let e = &flow.edges[0];
        assert_eq!(e.from_card.as_deref(), Some("1"));
        assert_eq!(e.to_card.as_deref(), Some("0..*"));
        assert_eq!(e.label.as_deref(), Some("places"));
        assert_eq!(e.stroke, Stroke::Solid);
        let e = &flow.edges[1];
        assert_eq!(e.from_card.as_deref(), Some("0..1"));
        assert_eq!(e.to_card.as_deref(), Some("0..1"));
        assert_eq!(e.stroke, Stroke::Dotted);
    }

    #[test]
    fn attributes_go_into_the_label() {
        let flow = parse(
            "erDiagram\n  CUSTOMER {\n    string name PK \"unique\"\n    string? email\n  }\n  ORDER ||--|| CUSTOMER : by\n",
        )
        .unwrap();
        assert_eq!(labels(&flow)[0], "CUSTOMER\nstring name (PK)\nstring email");
    }

    #[test]
    fn direction_lr_by_default() {
        let flow = parse("erDiagram\n  A ||--|| B\n").unwrap();
        assert_eq!(flow.dir, Dir::Lr);
        // связь без метки — тоже связь
        assert_eq!(flow.edges.len(), 1);
        assert_eq!(flow.edges[0].label, None);
    }

    #[test]
    fn subgraph_is_a_frame() {
        let flow = parse(
            "erDiagram\n  subgraph люди\n    PERSON {\n      string имя\n    }\n  end\n  PERSON ||--o{ CAR : drives\n",
        )
        .unwrap();
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("люди"));
        let p = flow
            .nodes
            .iter()
            .position(|n| n.label.starts_with("PERSON"))
            .unwrap();
        assert_eq!(flow.nodes[p].cluster, Some(0));
    }

    #[test]
    fn skipped_statements() {
        let flow = parse(
            "erDiagram\n  %% комментарий\n  classDef big font-size:30px\n  style A fill:#f9f\n  A ||--o{ B : x\n",
        )
        .unwrap();
        assert_eq!(labels(&flow), ["A", "B"]);
    }

    #[test]
    fn broken_source() {
        // незакрытый блок атрибутов
        assert!(parse("erDiagram\n  A {\n    string x\n").is_none());
        // связь без кардинальности
        assert!(parse("erDiagram\n  A -- B\n").is_none());
        // мусор в хвосте объявления
        assert!(parse("erDiagram\n  A хвост\n").is_none());
        // лишняя фигурная скобка
        assert!(parse("erDiagram\n  }\n").is_none());
        // пустая схема разбирается в пустой граф — отбросит раскладка
        assert!(parse("erDiagram\n").unwrap().nodes.is_empty());
        assert!(parse("flowchart TD\n  A --> B\n").is_none());
    }

    #[test]
    fn limits() {
        let many: String = (0..MAX_RELATIONSHIPS + 1)
            .map(|i| format!("A{i} ||--o{{ B{i} : x\n"))
            .collect();
        assert!(parse(&format!("erDiagram\n{many}")).is_none());
    }
}
