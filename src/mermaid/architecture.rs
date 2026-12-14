//! Архитектурная диаграмма (`architecture-beta`): сервисы, группы и
//! соединения. Автор задаёт связи по сторонам света (`T`/`B`/`L`/`R`),
//! терминал рисует связи графом: раскладку делает sugiyama.
//!
//! Разбор строгий: вложенная группа, соединение с незнакомым именем,
//! незнакомая строка — исходник. Иконки `logos:…` пропускаются — вместо
//! иконки текст; `junction` — точка.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node, Shape};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_NODES: usize = 200;
const MAX_LINKS: usize = 400;

/// сторона соединения у элемента
fn side(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "t" | "b" | "l" | "r")
}

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut lx = Lexer::new(&s);
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut cluster_ids: HashMap<String, usize> = HashMap::new();
    // соединения в порядке написания; имена в индексы — в конце
    let mut pending: Vec<(String, Option<String>, bool, String)> = Vec::new();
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
            if !lx.keyword("architecture-beta") {
                return None;
            }
            headed = true;
            continue;
        }
        // определение: `group`, `service`, `junction`
        let kind = if lx.keyword("group") {
            "group"
        } else if lx.keyword("service") {
            "service"
        } else if lx.keyword("junction") {
            "junction"
        } else {
            // соединение: `a:сторона -- сторона:b [: метка]`
            let a = lx.word();
            if a.is_empty() {
                return None;
            }
            lx.sp();
            if lx.eat(':') {
                lx.sp();
                if !side(&lx.word()) {
                    return None;
                }
                lx.sp();
            }
            let both = if lx.has("<-->") {
                lx.i += 4;
                true
            } else if lx.has("--") {
                lx.i += 2;
                false
            } else {
                return None;
            };
            lx.sp();
            let mut first = lx.word();
            if first.is_empty() {
                return None;
            }
            // сторона у приёмника пишется перед именем: `R:server`
            if lx.eat(':') {
                if !side(&first) {
                    return None;
                }
                lx.sp();
                first = lx.word();
            }
            lx.sp();
            let label = if lx.eat(':') {
                let t = clean_label(lx.statement().trim());
                (!t.is_empty()).then_some(t)
            } else {
                None
            };
            pending.push((a, label, both, first));
            if pending.len() >= MAX_LINKS {
                return None;
            }
            continue;
        };
        lx.sp();
        let id = lx.word();
        if id.is_empty() {
            return None;
        }
        lx.sp();
        // иконка `(…)` — не рисуется
        if lx.eat('(') {
            lx.until(")")?;
            lx.sp();
        }
        // название `[…]`
        let title = if lx.eat('[') {
            let t = clean_label(lx.until("]")?.trim());
            lx.sp();
            Some(t)
        } else {
            None
        };
        let label = title.unwrap_or_else(|| id.clone());
        // `in группа`
        let mut group = None;
        if lx.keyword("in") {
            lx.sp();
            let g = lx.word();
            group = (!g.is_empty()).then_some(g);
        }
        if nodes.len() >= MAX_NODES {
            return None;
        }
        let idx = nodes.len();
        match kind {
            "group" => {
                // вложенная группа — исходник: раскладка умеет один уровень
                if group.is_some() {
                    return None;
                }
                let c = clusters.len();
                clusters.push(Cluster {
                    title: Some(label),
                    members: Vec::new(),
                });
                cluster_ids.insert(id, c);
            }
            _ => {
                let shape = if kind == "junction" {
                    Shape::Dot
                } else {
                    Shape::Rect
                };
                let cluster = group.as_ref().and_then(|g| cluster_ids.get(g).copied());
                // `in` только в объявленную группу
                if group.is_some() && cluster.is_none() {
                    return None;
                }
                nodes.push(Node {
                    label,
                    shape,
                    cluster,
                });
                if let Some(c) = cluster {
                    clusters[c].members.push(idx);
                }
                ids.insert(id, idx);
            }
        }
        continue;
    }
    if !headed {
        return None;
    }
    for (a, label, both, b) in pending {
        let from = *ids.get(&a)?;
        let to = *ids.get(&b)?;
        if from == to {
            return None;
        }
        edges.push(Edge {
            from,
            to,
            label,
            stroke: Stroke::Solid,
            start: if both { End::Arrow } else { End::None },
            end: if both { End::Arrow } else { End::None },
            from_card: None,
            to_card: None,
        });
    }
    Some(Flow {
        dir: Dir::Lr,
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
    fn services_groups_and_links() {
        let flow = parse(
            "architecture-beta\n  group api(cloud)[API]\n  service db(logos:db)[Database] in api\n  service srv[Server]\n  junction j\n  db:L -- R:srv\n  srv:B <--> T:j : канал\n",
        )
        .unwrap();
        let labels: Vec<&str> = flow.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(labels, ["Database", "Server", "j"]);
        // группа: API — кластер с заголовком, Database в нём
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("API"));
        assert_eq!(flow.clusters[0].members, [0]);
        assert_eq!(flow.nodes[2].shape, Shape::Dot, "junction — точка");
        assert_eq!(flow.edges.len(), 2);
        assert!(flow.edges[1].start == End::Arrow && flow.edges[1].end == End::Arrow);
        assert_eq!(flow.edges[1].label.as_deref(), Some("канал"));
    }

    #[test]
    fn drawn_as_graph() {
        let flow = parse(
            "architecture-beta\n  group api[API]\n  service db[\"База\"] in api\n  service srv[\"Сервер\"]\n  db:L -- R:srv\n",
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
        for label in ["База", "Сервер", "API"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn broken_source() {
        // соединение с неизвестным именем
        assert!(parse("architecture-beta\n  service a\n  a -- b\n").is_none());
        // вложенная группа
        assert!(
            parse("architecture-beta\n  group g1\n  group g2 in g1\n  service s in g2\n").is_none()
        );
        // `in` необъявленной группы
        assert!(parse("architecture-beta\n  service s in нет\n").is_none());
        // незнакомая строка
        assert!(parse("architecture-beta\n  коробка k\n").is_none());
        // петля
        assert!(parse("architecture-beta\n  service a\n  a:L -- R:a\n").is_none());
        // не то
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
    }

    #[test]
    fn empty_diagram_parses() {
        assert!(parse("architecture-beta\n").unwrap().nodes.is_empty());
    }
}
