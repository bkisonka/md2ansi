//! Диаграмма требований (`requirementDiagram`): требования и элементы —
//! узлами с полями в подписи, связи (`contains`, `satisfies`, …) — рёбрами
//! с типом в подписи.
//!
//! Разбор строгий: тип блока из известного набора mermaid, незакрытый блок,
//! неизвестная связь — исходник. Стили (`style`, `classDef`) пропускаются.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Dir, Edge, End, Flow, Lexer, Node};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_NODES: usize = 200;
const MAX_LINKS: usize = 400;

/// известные типы блоков; `element` — внешний артефакт
const BLOCK_TYPES: &[&str] = &[
    "requirement",
    "functionalRequirement",
    "interfaceRequirement",
    "performanceRequirement",
    "physicalRequirement",
    "designConstraint",
    "element",
];

/// типы связей
const REL_TYPES: &[&str] = &[
    "contains",
    "copies",
    "derives",
    "satisfies",
    "verifies",
    "refines",
    "traces",
];

/// поля блока, попадающие в подпись (в порядке mermaid)
const FIELDS: &[&str] = &["id", "type", "docref", "text", "risk", "verifymethod"];

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut lx = Lexer::new(&s);
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut dir = Dir::Tb;
    let mut headed = false;
    loop {
        lx.ws();
        match lx.peek() {
            None => break,
            Some('%') => {
                lx.line();
                continue;
            }
            _ => {}
        }
        if !headed {
            if !lx.keyword("requirementDiagram") {
                return None;
            }
            headed = true;
            continue;
        }
        if lx.keyword("direction") {
            lx.sp();
            dir = match lx.word().to_lowercase().as_str() {
                "tb" | "td" => Dir::Tb,
                "bt" => Dir::Bt,
                "lr" => Dir::Lr,
                "rl" => Dir::Rl,
                _ => return None,
            };
            continue;
        }
        if lx.keyword("style") || lx.keyword("classDef") {
            lx.statement();
            continue;
        }
        // тип блока или имя источника связи
        let mut word = lx.word();
        if word.is_empty() {
            return None;
        }
        lx.sp();
        // типы записаны camelCase: сверка без регистра — «functionalRequirement»
        // и «functionalrequirement» один блок, а не исходник
        if BLOCK_TYPES.iter().any(|k| k.eq_ignore_ascii_case(&word)) {
            word = lx.word();
            if word.is_empty() {
                return None;
            }
            lx.sp();
            // блок с полями
            if lx.peek() != Some('{') {
                return None;
            }
            lx.i += 1;
            let mut fields: Vec<String> = Vec::new();
            loop {
                lx.ws();
                match lx.peek() {
                    Some('}') => {
                        lx.statement();
                        break;
                    }
                    None => return None,
                    Some('%') => {
                        lx.line();
                        continue;
                    }
                    _ => {}
                }
                let field = lx.statement();
                let (k, v) = field.split_once(':')?;
                let k = k.trim().to_lowercase();
                if FIELDS.contains(&k.as_str()) {
                    fields.push(format!("{}: {}", k, clean_label(v.trim())));
                }
            }
            if nodes.len() >= MAX_NODES {
                return None;
            }
            // подпись: имя первой строкой, поля — дальше
            let mut label = word.clone();
            for f in &fields {
                label.push('\n');
                label.push_str(f);
            }
            let idx = nodes.len();
            ids.insert(word, idx);
            nodes.push(Node {
                label,
                shape: super::flow::Shape::Rect,
                cluster: None,
            });
            continue;
        }
        // связь: `A - тип -> B` или `B <- тип - A`; слово уже прочитано
        let a = *ids.get(&word)?;
        let (from, to, end, rel) = if lx.has("- ") {
            // прямая: `- тип -> B`
            lx.i += 2;
            lx.sp();
            let rel = lx.word();
            if !REL_TYPES.contains(&rel.to_lowercase().as_str()) {
                return None;
            }
            lx.sp();
            if !lx.has("->") {
                return None;
            }
            lx.i += 2;
            lx.sp();
            let b = *ids.get(&lx.word())?;
            (a, b, End::Arrow, rel)
        } else if lx.has("<-") {
            // обратная: `<- тип - A`; источник связи — A, приёмник — B
            lx.i += 2;
            lx.sp();
            let rel = lx.word();
            if !REL_TYPES.contains(&rel.to_lowercase().as_str()) {
                return None;
            }
            lx.sp();
            if !lx.has("- ") {
                return None;
            }
            lx.i += 2;
            lx.sp();
            let b = *ids.get(&lx.word())?;
            (b, a, End::Arrow, rel)
        } else {
            return None;
        };
        if from == to || edges.len() >= MAX_LINKS {
            return None;
        }
        edges.push(Edge {
            from,
            to,
            label: Some(rel.clone()),
            stroke: Stroke::Solid,
            start: End::None,
            end,
            from_card: None,
            to_card: None,
        });
    }
    Some(Flow {
        dir,
        nodes,
        edges,
        clusters: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mermaid::layout::{self, Output};

    #[test]
    fn blocks_fields_and_links() {
        let flow = parse(
            "requirementDiagram\n  requirement test_req {\n    id: 1\n    text: the test text.\n    risk: high\n    verifymethod: test\n  }\n  element test_entity {\n    type: simulation\n  }\n  test_entity - satisfies -> test_req\n",
        )
        .unwrap();
        assert_eq!(flow.nodes.len(), 2);
        assert_eq!(
            flow.nodes[0].label,
            "test_req\nid: 1\ntext: the test text.\nrisk: high\nverifymethod: test"
        );
        let e = &flow.edges[0];
        // связь от элемента к требованию
        assert_eq!((e.from, e.to), (1, 0));
        assert_eq!(e.label.as_deref(), Some("satisfies"));
        assert_eq!(e.end, End::Arrow);
    }

    #[test]
    fn reversed_link_arrow_at_requirement() {
        let flow = parse(
            "requirementDiagram\n  requirement r {\n    id: 1\n  }\n  element e {\n    type: t\n  }\n  r <- contains - e\n",
        )
        .unwrap();
        // запись `r <- contains - e`: ребро идёт от e к r
        let e = &flow.edges[0];
        assert_eq!((e.from, e.to), (1, 0), "e — источник, r — приёмник");
        assert_eq!(e.end, End::Arrow, "стрелка у требования");
        assert_eq!(e.label.as_deref(), Some("contains"));
    }

    #[test]
    fn skipped_statements() {
        let flow = parse(
            "requirementDiagram\n  %% комментарий\n  style r fill:#f00\n  direction LR\n  element e {\n    type: t\n  }\n",
        )
        .unwrap();
        assert_eq!(flow.dir, Dir::Lr);
        assert_eq!(flow.nodes.len(), 1);
    }

    #[test]
    fn drawn_with_fields_and_link() {
        let flow = parse(
            "requirementDiagram\n  requirement req {\n    id: 1\n    text: тест.\n  }\n  element e {\n    type: sim\n  }\n  e - satisfies -> req\n",
        )
        .unwrap();
        let out =
            layout::draw(&flow, flow.dir, 60, layout::Look::Lines, false).expect("нарисована");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["req", "id: 1", "satisfies", "sim"] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(text.contains('▼'), "стрелка: {text}");
    }

    #[test]
    fn broken_source() {
        // незакрытый блок
        assert!(parse("requirementDiagram\n  requirement r {\n    id: 1\n").is_none());
        // неизвестный тип связи
        assert!(parse(
            "requirementDiagram\n  requirement r {\n  }\n  element e {\n  }\n  e - любит -> r\n"
        )
        .is_none());
        // связь с неизвестным именем
        assert!(parse("requirementDiagram\n  нет - contains -> да\n").is_none());
        // блок не из набора типов
        assert!(parse("requirementDiagram\n  коробка r {\n  }\n").is_none());
        // не то
        assert!(parse("gantt\n  A : 2024-01-01, 5d\n").is_none());
    }
}
