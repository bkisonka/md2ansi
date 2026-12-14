//! Диаграммы C4 (`C4Context`, `C4Container`, `C4Component`, `C4Dynamic`,
//! `C4Deployment`): люди, системы, контейнеры и компоненты — узлами,
//! границы (`*_Boundary`, `Deployment_Node`) — рамками, связи `Rel` —
//! рёбрами с меткой.
//!
//! Разбор строгий: неверные аргументы структурного вызова, незакрытая
//! граница, связь с незнакомым именем — исходник. Служебные вызовы
//! (`SHOW_LEGEND()`, `UPDATE_*`, `title`) пропускаются — они не о структуре.
//! Направление `LAYOUT_LEFT_RIGHT` поворачивает раскладку.

use std::collections::HashMap;

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node, Shape};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_NODES: usize = 200;
const MAX_LINKS: usize = 400;

/// типы элементов: имя → фигура. `_Ext` — внешние: та же фигура
fn shape_of(fn_name: &str) -> Option<Shape> {
    let base = fn_name.strip_suffix("_Ext").unwrap_or(fn_name);
    match base {
        "Person" => Some(Shape::Stadium),
        "SystemDb" | "SystemQueue" | "ContainerDb" | "ContainerQueue" | "ComponentDb"
        | "ComponentQueue" => Some(Shape::Cylinder),
        "System" | "Container" | "Component" => Some(Shape::Rect),
        _ => None,
    }
}

/// словарь структурных вызовов C4: незнакомое имя из него — исходник, а не
/// молчаливая потеря элемента (D15)
fn is_structural(fn_name: &str) -> bool {
    [
        "Person",
        "System",
        "Container",
        "Component",
        "Deployment",
        "Enterprise",
    ]
    .iter()
    .any(|p| fn_name.starts_with(p))
}

/// границы и узлы развёртывания — рамки
fn is_boundary(fn_name: &str) -> bool {
    matches!(
        fn_name,
        "Enterprise_Boundary" | "System_Boundary" | "Container_Boundary" | "Deployment_Node"
    )
}

/// связи: `(обратная, двунаправленная)`; суффиксы направления `_U`/`_D`/… —
/// раскладка решает сама
fn rel_kind(fn_name: &str) -> Option<(bool, bool)> {
    let (back, bi, tail) = if let Some(rest) = fn_name.strip_prefix("Rel_Back") {
        (true, false, rest)
    } else if let Some(rest) = fn_name.strip_prefix("BiRel") {
        (false, true, rest)
    } else {
        (false, false, fn_name.strip_prefix("Rel")?)
    };
    match tail {
        "" | "_U" | "_D" | "_L" | "_R" => Some((back, bi)),
        _ => None,
    }
}

/// аргументы вызова `Имя(a, "б", в)`: кавычки снимаются, идентификаторы — как есть
fn args(lx: &mut Lexer<'_>) -> Option<Vec<String>> {
    if !lx.eat('(') {
        return None;
    }
    let mut out = Vec::new();
    loop {
        lx.sp();
        if lx.eat('"') {
            out.push(clean_label(&lx.until("\"")?));
        } else {
            out.push(lx.word());
        }
        lx.sp();
        if lx.eat(',') {
            continue;
        }
        if lx.eat(')') {
            break;
        }
        return None;
    }
    Some(out)
}

/// подпись узла: имя первой строкой, дальше — технологии и описание
fn label_of(name: &str, rest: &[String]) -> String {
    let mut label = name.to_string();
    for line in rest.iter().filter(|l| !l.is_empty()).take(2) {
        label.push('\n');
        label.push_str(line);
    }
    label
}

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut lx = Lexer::new(&s);
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut stack = vec![None];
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
            if !(lx.keyword("C4Context")
                || lx.keyword("C4Container")
                || lx.keyword("C4Component")
                || lx.keyword("C4Dynamic")
                || lx.keyword("C4Deployment")
                || lx.keyword("C4Static"))
            {
                return None;
            }
            headed = true;
            continue;
        }
        // направление раскладки
        if lx.keyword("LAYOUT_LEFT_RIGHT") {
            dir = Dir::Lr;
            lx.statement();
            continue;
        }
        if lx.keyword("LAYOUT_TOP_DOWN") {
            dir = Dir::Tb;
            lx.statement();
            continue;
        }
        // имя вызова; `1. Rel(…)` — нумерованная связь динамики: номер
        // сохраняется и попадает в метку (D15)
        let mut fn_name = lx.word();
        let mut call_no: Option<u64> = None;
        if fn_name.chars().all(|c| c.is_ascii_digit()) && lx.eat('.') {
            lx.sp();
            call_no = fn_name.parse().ok();
            fn_name = lx.word();
        }
        if fn_name.is_empty() {
            return None;
        }
        let Some(a) = args(&mut lx) else {
            // служебное слово без вызова (устаревшие директивы) — до конца строки
            if fn_name.starts_with("LAYOUT_") || fn_name == "SHOW_LEGEND" || fn_name == "title" {
                lx.statement();
                continue;
            }
            return None;
        };
        // служебные вызовы: не о структуре
        if fn_name == "title"
            || fn_name == "SHOW_LEGEND"
            || fn_name == "SHOW_PERSON_SPRITE"
            || fn_name.starts_with("UPDATE_")
            || fn_name.starts_with("LAYOUT_")
            || fn_name.starts_with("SKEL_")
        {
            continue;
        }
        if is_boundary(&fn_name) {
            // граница: `{` обязателен, вложенная — исходник
            lx.sp();
            if lx.peek() != Some('{') || stack.iter().any(|c| c.is_some()) {
                return None;
            }
            lx.i += 1;
            if nodes.len() >= MAX_NODES {
                return None;
            }
            let title = a
                .get(1)
                .filter(|t| !t.is_empty())
                .or_else(|| a.first().filter(|t| !t.is_empty()))
                .cloned();
            let c = clusters.len();
            clusters.push(Cluster {
                title,
                members: Vec::new(),
            });
            stack.push(Some(c));
            continue;
        }
        lx.statement();
        let cluster = *stack.last()?;
        let Some(shape) = shape_of(&fn_name) else {
            let Some((back, bi)) = rel_kind(&fn_name) else {
                if is_structural(&fn_name) {
                    // незнакомый структурный вызов — исходник, не потеря
                    return None;
                }
                // не о структуре
                continue;
            };
            // связь: `Rel(от, до, метка)`; обратная — ребро наоборот
            let from = a.first()?.clone();
            let to = a.get(1)?.clone();
            let label = a.get(2)?.clone();
            if label.is_empty() {
                return None;
            }
            let label = match call_no {
                Some(n) => format!("{n}. {label}"),
                None => label,
            };
            let from_id = *ids.get(&from)?;
            let to_id = *ids.get(&to)?;
            let (from_id, to_id) = if back {
                (to_id, from_id)
            } else {
                (from_id, to_id)
            };
            if from_id == to_id || edges.len() >= MAX_LINKS {
                return None;
            }
            edges.push(Edge {
                from: from_id,
                to: to_id,
                label: Some(label),
                stroke: Stroke::Solid,
                start: if bi { End::Arrow } else { End::None },
                end: End::Arrow,
                from_card: None,
                to_card: None,
            });
            continue;
        };
        // элемент: `Person(id, "имя", "описание")` — id для связей
        let id = a.first()?.clone();
        if id.is_empty() {
            return None;
        }
        if nodes.len() >= MAX_NODES {
            return None;
        }
        let idx = nodes.len();
        nodes.push(Node {
            label: label_of(&a.get(1)?.clone(), &a[2..]),
            shape,
            cluster,
        });
        if let Some(c) = cluster {
            clusters[c].members.push(idx);
        }
        ids.insert(id, idx);
    }
    if !headed || stack.len() > 1 {
        return None;
    }
    Some(Flow {
        dir,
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
    fn elements_boundaries_and_rels() {
        let flow = parse(
            "C4Context\n  title Пример\n  Person(client, \"Клиент\", \"пользователь\")\n  Enterprise_Boundary(b0, \"Банк\") {\n    System(core, \"Ядро\", \"транзакции\")\n    SystemDb(db, \"БД\")\n  }\n  Rel(client, core, \"Ходит\")\n  BiRel(core, db, \"Читает\")\n  SHOW_LEGEND()\n",
        )
        .unwrap();
        assert_eq!(flow.nodes.len(), 3);
        assert_eq!(flow.nodes[0].shape, Shape::Stadium, "человек — стадион");
        assert_eq!(flow.nodes[1].label, "Ядро\nтранзакции");
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("Банк"));
        assert_eq!(flow.clusters[0].members, [1, 2]);
        assert_eq!(flow.nodes[2].shape, Shape::Cylinder, "БД — цилиндр");
        assert_eq!(flow.edges.len(), 2);
        assert_eq!(flow.edges[0].label.as_deref(), Some("Ходит"));
        assert_eq!(flow.edges[1].start, End::Arrow, "BiRel — обе стрелки");
    }

    #[test]
    fn direction_and_rels() {
        let flow = parse(
            "C4Container\n  LAYOUT_LEFT_RIGHT()\n  System(a, \"A\")\n  System(b, \"B\")\n  Rel_Back(a, b, \"Отдаёт\")\n  Rel_U(a, b, \"Сверху\")\n",
        )
        .unwrap();
        assert_eq!(flow.dir, Dir::Lr);
        // обратная связь: ребро от b к a
        assert_eq!((flow.edges[0].from, flow.edges[0].to), (1, 0));
        assert_eq!(flow.edges[0].end, End::Arrow);
        // направление связи `Rel_U` — раскладке не указ: обычное ребро
        assert_eq!(flow.edges[1].start, End::None);
    }

    #[test]
    fn drawn_as_graph() {
        let flow = parse(
            "C4Context\n  Person(u, \"Клиент\")\n  System(s, \"Сервис\", \"ядро\")\n  Rel(u, s, \"Ходит\")\n",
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
        for label in ["Клиент", "Сервис", "Ходит", "ядро"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn broken_source() {
        // незакрытая граница
        assert!(
            parse("C4Context\n  Enterprise_Boundary(b, \"Б\") {\n    System(s, \"С\")\n").is_none()
        );
        // вложенная граница
        assert!(parse(
            "C4Context\n  Enterprise_Boundary(b, \"Б\") {\n    System_Boundary(s, \"С\") {\n    }\n  }\n"
        )
        .is_none());
        // связь с незнакомым именем
        assert!(parse("C4Context\n  System(a, \"A\")\n  Rel(a, нет, \"Х\")\n").is_none());
        // связь без метки — у mermaid метка обязательна
        assert!(
            parse("C4Context\n  System(a, \"A\")\n  System(b, \"B\")\n  Rel(a, b)\n").is_none()
        );
        // лишняя }
        assert!(parse("C4Context\n  System(a, \"A\")\n}\n").is_none());
        // элемент без имени
        assert!(parse("C4Context\n  System(a)\n").is_none());
        // не то
        assert!(parse("mindmap\n  корень\n").is_none());
    }

    #[test]
    fn dynamic_numbered_rels() {
        let flow = parse(
            "C4Dynamic\n  System(a, \"A\")\n  System(b, \"B\")\n  1. Rel(a, b, \"Первый\")\n  2. Rel(b, a, \"Второй\")\n",
        )
        .unwrap();
        assert_eq!(flow.edges.len(), 2);
        // номер вызова — в метке, а не потерян (D15)
        assert_eq!(flow.edges[0].label.as_deref(), Some("1. Первый"));
        assert_eq!(flow.edges[1].label.as_deref(), Some("2. Второй"));
    }

    /// очереди всех уровней — цилиндры, _Ext на них тоже работает (D15)
    #[test]
    fn queues_and_ext_are_cylinders() {
        let flow = parse(
            "C4Container\n  Container(a, \"Frontend\", \"React\")\n  ContainerQueue(q, \"Broker\", \"Kafka\")\n  ComponentQueue(cq, \"Job\", \"Redis\")\n  SystemQueue_Ext(s, \"MQ\", \"IBM\")\n",
        )
        .unwrap();
        assert_eq!(flow.nodes.len(), 4, "очереди не потеряны");
        for i in 1..4 {
            assert_eq!(flow.nodes[i].shape, Shape::Cylinder, "узел {i}");
        }
        assert_eq!(flow.nodes[0].shape, Shape::Rect);
    }

    /// незнакомый структурный вызов — исходник, а не молчаливая потеря (D15)
    #[test]
    fn unknown_structural_call_is_source() {
        assert!(parse("C4Container\n  ContainerDb_R(a, \"DB\", \"pg\")\n").is_none());
        // неструктурные вызовы пропускаются как раньше
        let flow =
            parse("C4Container\n  Container(a, \"App\", \"Rust\")\n  AddElementTag(\"x\")\n")
                .unwrap();
        assert_eq!(flow.nodes.len(), 1);
    }
}
