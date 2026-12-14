//! Блочная диаграмма (`block`, `block-beta`): блоки и связи; автор сам
//! раскладывает сетку (`columns`), терминал рисует связи графом.
//!
//! Разбор строгий: незакрытый вложенный блок, связь с незнакомым блоком —
//! исходник. Сетки (`columns`), промежутки (`space`), растяжки (`:2`),
//! стрелки-блоки (`a<["метка"]>(right)`) и стили пропускаются: положение
//! задаёт раскладка, а не сетка автора. Фигуры блоков — по обрамлению.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node, Shape};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_NODES: usize = 200;
const MAX_LINKS: usize = 400;

/// фигура блока по обрамлению токена: `id["текст"]`, `id(текст)`,
/// `id((текст))`, `id{{текст}}`, `id[[текст]]`, `id([текст])`, `id[(текст)]`
fn token_shape(token: &str) -> Option<(Option<String>, Shape)> {
    let Some(open) = token.find(['[', '(', '{']) else {
        return Some((None, Shape::Rect));
    };
    let rest = &token[open..];
    let (close, shape): (&str, Shape) = if rest.starts_with("((") {
        ("))", Shape::Circle)
    } else if rest.starts_with("{{") {
        ("}}", Shape::Hexagon)
    } else if rest.starts_with("([") {
        ("])", Shape::Stadium)
    } else if rest.starts_with("[(") {
        (")]", Shape::Cylinder)
    } else if rest.starts_with("[[") {
        ("]]", Shape::Subroutine)
    } else if rest.starts_with('[') {
        ("]", Shape::Rect)
    } else if rest.starts_with('{') {
        ("}", Shape::Decision)
    } else if rest.starts_with('(') {
        (")", Shape::Rounded)
    } else {
        return Some((None, Shape::Rect));
    };
    let end = rest.rfind(close)?;
    // двойные открыватели (`((`, `{{`, `[[`, `([`, `([`) съедают два знака
    let open_len = if close.len() == 2 { 2 } else { 1 };
    let inner = &rest[open_len..end];
    Some((Some(clean_label(inner)), shape))
}

/// строка — связь: содержит стрелку
fn is_link(line: &str) -> bool {
    line.contains("-->")
        || line.contains("──>")
        || line.contains("---")
        || line.contains("~~~")
        || line.contains("--") && !line.contains('[')
}

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut lx = Lexer::new(&s);
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut cluster_ids: HashMap<String, usize> = HashMap::new();
    let mut stack = vec![None];
    let mut headed = false;
    let mut pending: Vec<(String, Option<String>, String, bool)> = Vec::new();
    while lx.i < s.len() {
        lx.ws();
        match lx.peek() {
            None => break,
            Some('%') => {
                lx.line();
                continue;
            }
            Some('}') => {
                if stack.len() > 1 {
                    stack.pop();
                } else {
                    return None;
                }
                lx.statement();
                continue;
            }
            _ => {}
        }
        if !headed {
            // `block-beta` раньше `block`: иначе «block» съест начало имени
            if !(lx.keyword("block-beta") || lx.keyword("block")) {
                return None;
            }
            headed = true;
            continue;
        }
        if lx.keyword("columns") {
            lx.statement();
            continue;
        }
        if lx.keyword("classDef") || lx.keyword("style") || lx.keyword("class") {
            lx.statement();
            continue;
        }
        // вложенный блок: `block`, `block:ID` или `block:ID:2`
        if lx.keyword("block") {
            lx.sp();
            lx.eat(':');
            lx.sp();
            let name = lx.word();
            lx.sp();
            if lx.eat(':') {
                // `:2` — растяжка
                lx.word();
                lx.sp();
            }
            let idx = clusters.len();
            let title = (!name.is_empty()).then(|| clean_label(&name));
            clusters.push(Cluster {
                title,
                members: Vec::new(),
            });
            if !name.is_empty() {
                cluster_ids.insert(name, idx);
            }
            // вложенная рамка — исходник: раскладка умеет один уровень
            if stack.iter().any(|c| c.is_some()) {
                return None;
            }
            stack.push(Some(idx));
            continue;
        }
        if lx.keyword("end") {
            if stack.len() > 1 {
                stack.pop();
            } else {
                return None;
            }
            continue;
        }
        // строка контента целиком: связь или блоки через пробел
        let line = lx.statement();
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        if is_link(&line) {
            // связь по токенам: `A --> B`, `A --- B`, `A -- "метка" --> B`
            let toks: Vec<&str> = line.split_whitespace().collect();
            let arrow_idx = toks
                .iter()
                .position(|t| matches!(*t, "-->" | "---" | "~~~"))?;
            let target = toks.get(arrow_idx + 1)?;
            // метка — токены между началом связи и стрелкой без чистых тире
            let mid: Vec<&str> = toks[1..arrow_idx]
                .iter()
                .filter(|t| !t.chars().all(|c| c == '-'))
                .copied()
                .collect();
            let label = if mid.is_empty() {
                None
            } else {
                Some(clean_label(mid.join(" ").trim_matches('"'))).filter(|l| !l.is_empty())
            };
            // `~~~` — невидимая связь: рисовать нечего; `---` — линия
            // без наконечника, тип связи доезжает до края
            if toks[arrow_idx] != "~~~" {
                pending.push((
                    toks[0].to_string(),
                    label,
                    target.to_string(),
                    toks[arrow_idx] == "---",
                ));
            }
            continue;
        }
        for token in line.split_whitespace() {
            if token == "space" || token.starts_with("space:") {
                continue;
            }
            // стрелки-блоки `id<["метка"]>(right)` — украшение, пропустить
            if token.contains("<[") {
                continue;
            }
            // `id:N` — растяжка в клетках сетки
            let token = token.split(':').next().unwrap_or(token);
            let (name, label, shape) = if let Some(open) = token.find(['[', '(', '{']) {
                let name = token[..open].to_string();
                let (label, shape) = token_shape(token)?;
                (name, label, shape)
            } else {
                // блок без фигуры: голый идентификатор
                if token.is_empty()
                    || !token
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
                {
                    return None;
                }
                (token.to_string(), None, Shape::Rect)
            };
            if name.is_empty() {
                return None;
            }
            let cluster = *stack.last()?;
            if nodes.len() >= MAX_NODES {
                return None;
            }
            let idx = nodes.len();
            nodes.push(Node {
                label: label.unwrap_or_else(|| name.clone()),
                shape,
                cluster,
            });
            if let Some(c) = cluster {
                clusters[c].members.push(idx);
            }
            ids.insert(name, idx);
        }
    }
    if stack.len() > 1 {
        return None;
    }
    for (a, label, b, no_tip) in pending {
        let from = *ids.get(&a)?;
        let to = *ids.get(&b)?;
        if from == to || edges.len() >= MAX_LINKS {
            return None;
        }
        edges.push(Edge {
            from,
            to,
            label: label.filter(|l| !l.is_empty()),
            stroke: Stroke::Solid,
            start: End::None,
            end: if no_tip { End::None } else { End::Arrow },
            from_card: None,
            to_card: None,
        });
    }
    Some(Flow {
        dir: Dir::Tb,
        nodes,
        edges,
        clusters,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mermaid::layout::{self, Output};

    #[test]
    fn blocks_edges_and_groups() {
        let flow = parse(
            "block-beta\n  columns 3\n  a[\"A\"] b c\n  block:ID\n    d e\n  end\n  f\n  a --> f\n  a -- \"да\" --> c\n  style a fill:#969\n",
        )
        .unwrap();
        let names: Vec<&str> = flow.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(names, ["A", "b", "c", "d", "e", "f"]);
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("ID"));
        assert_eq!(flow.edges.len(), 2);
        assert_eq!(flow.edges[1].label.as_deref(), Some("да"));
    }

    #[test]
    fn shapes_by_delimiters() {
        let flow = parse(
            "block-beta\n  a(\"скругл\")\n  b[\"квадрат\"]\n  c((\"круг\"))\n  d{{\"шестигр\"}}\n",
        )
        .unwrap();
        let shapes: Vec<Shape> = flow.nodes.iter().map(|n| n.shape).collect();
        assert_eq!(
            shapes,
            [Shape::Rounded, Shape::Rect, Shape::Circle, Shape::Hexagon]
        );
    }

    #[test]
    fn drawn_as_graph() {
        let flow = parse("block-beta\n  a[\"Откуда\"] b[\"Куда\"]\n  a --> b\n").unwrap();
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
        for label in ["Откуда", "Куда"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn broken_source() {
        // незакрытый вложенный блок
        assert!(parse("block-beta\n  block:ID\n    a\n").is_none());
        // лишний end
        assert!(parse("block-beta\n  a\nend\n").is_none());
        // связь с неизвестным блоком
        assert!(parse("block-beta\n  a\n  a --> нет\n").is_none());
        // стрелка-блок — украшение: пропускается, узла не создаёт
        let d = parse("block-beta\n  a<[\"право\"]>(right)\n  b\n").unwrap();
        assert_eq!(d.nodes.len(), 1);
        assert_eq!(d.nodes[0].label, "b");
        // мусорный токен — не блок
        assert!(parse("block-beta\n  a ?? b\n").is_none());
        // не то
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
        assert!(parse("block-beta\n").unwrap().nodes.is_empty());
    }
}
