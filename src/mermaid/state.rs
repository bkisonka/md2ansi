//! Диаграмма состояний (`stateDiagram-v2`, `stateDiagram`): разбор исходника
//! в граф — состояния узлами, переходы рёбрами, композиты рамками.
//!
//! Разбор строгий там, где строг сам mermaid: незакрытый композит, переход с
//! мусором в хвосте, вложенный композит — схема не разобрана, и рендерер
//! показывает исходник. Заметки (`note`), стили (`classDef`, `style`,
//! `class`, `click`) и `direction` внутри композитов пропускаются: в
//! терминале им нет места, на структуру они не влияют. Параллельные секции
//! (`--`) и переходы между композитами целиком не рисуются — исходник.

use std::collections::{HashMap, HashSet};

use super::canvas::Stroke;
use super::flow::{Cluster, Dir, Edge, End, Flow, Lexer, Node, Shape};
use super::label::clean_label;

/// пределы: что больше — исходник
const MAX_STATES: usize = 200;
const MAX_TRANSITIONS: usize = 400;

/// операторы оформления — пропускаются до конца строки
const SKIPS: &[&str] = &[
    "classDef", "class", "style", "click", "accTitle", "accDescr",
];

/// идентификаторы композитов по строкам `state id {` / `state "…" as id {`:
/// ссылки на них до объявления не создают узлов-заглушек (D14)
fn composite_ids(src: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for line in src.lines() {
        let Some(mut rest) = line.trim().strip_prefix("state ") else {
            continue;
        };
        rest = rest.trim_start();
        // необязательное отображаемое имя в кавычках, потом `as`
        if rest.starts_with('"') {
            let Some((_, tail)) = rest.split_once('"') else {
                continue;
            };
            let Some(tail) = tail.trim_start().strip_prefix("as") else {
                continue;
            };
            rest = tail.trim_start();
        }
        let id: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        // композит открывается фигурной скобкой сразу после идентификатора
        if !id.is_empty() && rest[id.len()..].trim_start().starts_with('{') {
            out.insert(id);
        }
    }
    out
}

pub(crate) fn parse(src: &str) -> Option<Flow> {
    let s: Vec<char> = src.chars().collect();
    let mut b = Builder {
        lx: Lexer::new(&s),
        ids: HashMap::new(),
        descs: HashMap::new(),
        cluster_ids: HashMap::new(),
        composites: composite_ids(src),
        deferred: Vec::new(),
        step_pending: Vec::new(),
        placeholders: 0,
        flow: Flow {
            dir: Dir::Tb,
            nodes: Vec::new(),
            edges: Vec::new(),
            clusters: Vec::new(),
        },
        stack: vec![None],
        start: HashMap::new(),
        stop: HashMap::new(),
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
    if !b.lx.keyword("stateDiagram") {
        return None;
    }
    // суффикс новой нотации: её язык — надмножество старой
    let _ = b.lx.keyword("-v2");
    loop {
        b.lx.ws();
        match b.lx.peek() {
            None => break,
            // комментарий `%%` и директива `%%{ … }%%`
            Some('%') => {
                b.lx.line();
                continue;
            }
            // конец композита
            Some('}') => {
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
            b.note();
            continue;
        }
        if b.lx.keyword("state") {
            b.state_stmt();
            continue;
        }
        if b.lx.keyword("direction") {
            b.lx.sp();
            let dir = b.lx.word().to_lowercase();
            // `direction` внутри композита не поддержан — пропустить
            if b.stack.len() == 1 {
                b.flow.dir = match dir.as_str() {
                    "tb" | "td" => Dir::Tb,
                    "bt" => Dir::Bt,
                    "lr" => Dir::Lr,
                    "rl" => Dir::Rl,
                    _ => return None,
                };
            } else {
                b.lx.statement();
            }
            continue;
        }
        if SKIPS.iter().any(|k| b.lx.keyword(k)) {
            b.lx.statement();
            continue;
        }
        b.transition()?;
    }
    // отложенные концы переходов к композитам: первый член рамки (D14).
    // Пустая рамка или композит, так и не открытый, — исходник
    for (ei, right, id) in std::mem::take(&mut b.deferred) {
        let target = b
            .cluster_ids
            .get(&id)
            .and_then(|&c| b.flow.clusters[c].members.first().copied());
        let Some(target) = target else {
            b.broken = true;
            break;
        };
        let edge = &mut b.flow.edges[ei];
        if right {
            edge.to = target;
        } else {
            edge.from = target;
        }
    }
    if b.broken {
        return None;
    }
    Some(b.flow)
}

/// левая или правая сторона перехода: `[*]` или состояние
enum Side {
    Star,
    Id(String),
}

struct Builder<'a> {
    lx: Lexer<'a>,
    ids: HashMap<String, usize>,
    /// описания состояний (`id : текст`) — становятся подписями, а для
    /// композитов — заголовками рамок
    descs: HashMap<String, String>,
    cluster_ids: HashMap<String, usize>,
    /// композиты по предскану объявлений: ссылка до открытия не порождает
    /// узел, конец перехода откладывается до конца разбора (D14)
    composites: HashSet<String>,
    /// отложенные концы переходов: (индекс ребра, сторона, id композита)
    deferred: Vec<(usize, bool, String)>,
    /// отложенные концы текущего перехода: (правая сторона?, id)
    step_pending: Vec<(bool, String)>,
    /// счётчик выданных заполнителей: уникальный маркер каждому концу,
    /// чтобы `from == to` не счесть петлёй два отложенных конца одного ребра
    placeholders: usize,
    flow: Flow,
    stack: Vec<Option<usize>>,
    /// `[*]` начала и `[*]` конца — по одной на область: в композите своя
    /// точка, как у mermaid
    start: HashMap<Option<usize>, usize>,
    stop: HashMap<Option<usize>, usize>,
    /// переход-петля, незакрытый композит, вложенный композит — исходник
    broken: bool,
}

impl<'a> Builder<'a> {
    /// сторона перехода: `[*]` или имя состояния
    fn side(&mut self) -> Option<Side> {
        self.lx.sp();
        if self.lx.has("[*]") {
            self.lx.i += 3;
            return Some(Side::Star);
        }
        let id = self.lx.word();
        if id.is_empty() {
            return None;
        }
        Some(Side::Id(id))
    }

    /// переход `A --> B : метка` или описание `id : текст`
    fn transition(&mut self) -> Option<()> {
        let left = self.side()?;
        self.lx.sp();
        // `id : описание` — не переход, а подпись состояния
        if self.lx.peek() == Some(':') {
            self.lx.i += 1;
            let Side::Id(id) = left else {
                return None;
            };
            let text = self.lx.statement();
            self.describe(&id, &text);
            return Some(());
        }
        if !self.lx.has("-->") {
            // у диаграмм состояний других связей нет
            return None;
        }
        self.lx.i += 3;
        let right = self.side()?;
        self.lx.sp();
        let label = match self.lx.peek() {
            None | Some('\n') | Some('\r') | Some(';') => None,
            Some(':') => {
                self.lx.i += 1;
                Some(self.lx.statement())
            }
            // хвост после правой стороны — не по языку
            Some(_) => return None,
        };
        let (from, to) = match (left, right) {
            (Side::Star, Side::Id(id)) => (Some(self.pseudo(false)?), self.endpoint(&id, true)),
            (Side::Id(id), Side::Star) => (self.endpoint(&id, false), Some(self.pseudo(true)?)),
            (Side::Id(a), Side::Id(b)) => (self.endpoint(&a, false), self.endpoint(&b, true)),
            (Side::Star, Side::Star) => return None,
        };
        let (Some(from), Some(to)) = (from, to) else {
            return None;
        };
        if from == to || self.flow.edges.len() >= MAX_TRANSITIONS {
            self.broken = true;
        }
        // заполнители отложенных концов стоят в только что добавленном ребре
        let ei = self.flow.edges.len();
        for (side, id) in self.step_pending.drain(..) {
            self.deferred.push((ei, side, id));
        }
        self.flow.edges.push(Edge {
            from,
            to,
            label: label
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(clean_label),
            stroke: Stroke::Solid,
            start: End::None,
            end: End::Arrow,
            from_card: None,
            to_card: None,
        });
        Some(())
    }

    /// `id : описание` — подпись состояния или заголовок композита
    fn describe(&mut self, id: &str, text: &str) {
        let text = clean_label(text);
        if let Some(&c) = self.cluster_ids.get(id) {
            self.flow.clusters[c].title = Some(text);
            return;
        }
        match self.descs.get_mut(id) {
            // описания складываются в строки подписи, как у mermaid
            Some(prev) => {
                prev.push('\n');
                prev.push_str(&text);
            }
            None => {
                self.descs.insert(id.to_string(), text);
            }
        }
        let label = self.descs.get(id).cloned().unwrap_or_default();
        if self.composites.contains(id) && !self.cluster_ids.contains_key(id) {
            // описание ещё не открытого композита станет заголовком рамки;
            // узла быть не должно (D14)
            return;
        }
        match self.ids.get(id) {
            Some(&i) => self.flow.nodes[i].label = label,
            None => {
                self.state(id);
            }
        }
    }

    /// конец перехода по id: узел или заполнитель ещё не открытого
    /// композита — ссылка до объявления не порождает заглушку (D14)
    fn endpoint(&mut self, id: &str, right: bool) -> Option<usize> {
        if self.composites.contains(id) && !self.cluster_ids.contains_key(id) {
            self.placeholders += 1;
            self.step_pending.push((right, id.to_string()));
            return Some(usize::MAX - self.placeholders);
        }
        self.state(id)
    }

    /// узел состояния: создаётся при первом упоминании. Переход к композиту
    /// целиком приходит к его первому состоянию: рамку раскладка рёбрами не
    /// подводит (у mermaid стрелка к рамке, здесь — внутрь, к состоянию)
    fn state(&mut self, id: &str) -> Option<usize> {
        if let Some(&c) = self.cluster_ids.get(id) {
            return self.flow.clusters[c].members.first().copied();
        }
        let cluster = *self.stack.last()?;
        Some(match self.ids.get(id) {
            Some(&i) => i,
            None => {
                let i = self.flow.nodes.len();
                if i >= MAX_STATES {
                    self.broken = true;
                    return None;
                }
                self.flow.nodes.push(Node {
                    label: self
                        .descs
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| id.to_string()),
                    shape: Shape::Rect,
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

    /// узел `[*]` в текущей области: начало или конец
    fn pseudo(&mut self, stop: bool) -> Option<usize> {
        let scope = *self.stack.last()?;
        let map = if stop {
            &mut self.stop
        } else {
            &mut self.start
        };
        if let Some(&i) = map.get(&scope) {
            return Some(i);
        }
        let i = self.flow.nodes.len();
        if i >= MAX_STATES {
            self.broken = true;
            return None;
        }
        self.flow.nodes.push(Node {
            label: String::new(),
            shape: Shape::Dot,
            cluster: scope,
        });
        if let Some(c) = scope {
            self.flow.clusters[c].members.push(i);
        }
        map.insert(scope, i);
        Some(i)
    }

    /// оператор `state`: объявление, стереотип, композит
    fn state_stmt(&mut self) -> Option<()> {
        self.lx.sp();
        // `state "Заголовок" as id`
        let display = if self.lx.peek() == Some('"') {
            self.lx.i += 1; // открывающая кавычка — искать закрывающую дальше
            let text = self.lx.until("\"")?;
            self.lx.sp();
            if !self.lx.keyword("as") {
                return None;
            }
            self.lx.sp();
            Some(clean_label(&text))
        } else {
            None
        };
        let id = self.lx.word();
        if id.is_empty() {
            return None;
        }
        self.lx.sp();
        // композит: `state id { … }` или `state "Заголовок" as id { … }`
        if self.lx.peek() == Some('{') {
            self.lx.i += 1;
            return self.open_composite(&id, display);
        }
        // стереотип: `state id <<choice>>`
        if self.lx.has("<<") {
            self.lx.i += 2;
            let name = self.lx.until(">>")?;
            let shape = match name.trim() {
                "choice" => Shape::Decision,
                "fork" | "join" => Shape::Bar,
                // неизвестный стереотип — обычное состояние, как у mermaid
                _ => Shape::Rect,
            };
            if let Some(i) = self.plain_node(&id) {
                self.flow.nodes[i].shape = shape;
            }
            self.lx.sp();
            match self.lx.peek() {
                None | Some('\n') | Some('\r') | Some(';') => {}
                _ => return None,
            }
            return Some(());
        }
        self.lx.sp();
        if self.lx.peek() == Some(':') {
            // `state id : описание` — как `id : описание`
            self.lx.i += 1;
            let text = self.lx.statement();
            self.describe(&id, &text);
            return Some(());
        }
        if let Some(display) = display {
            // `state "Заголовок" as id` без композита — подпись состояния
            self.descs.insert(id.clone(), display);
            self.desc_label(&id);
        }
        let _ = self.plain_node(&id);
        match self.lx.peek() {
            None | Some('\n') | Some('\r') | Some(';') => Some(()),
            _ => None,
        }
    }

    /// узел состояния, кроме ещё не открытого композита: ссылка до
    /// объявления не порождает заглушку (D14); None — не ошибка
    fn plain_node(&mut self, id: &str) -> Option<usize> {
        if self.composites.contains(id) && !self.cluster_ids.contains_key(id) {
            return None;
        }
        self.state(id)
    }

    /// подпись из описаний применить к существующему узлу
    fn desc_label(&mut self, id: &str) {
        let label = self.descs.get(id).cloned();
        if let (Some(&i), Some(label)) = (self.ids.get(id), label) {
            self.flow.nodes[i].label = label;
        }
    }

    fn open_composite(&mut self, id: &str, display: Option<String>) -> Option<()> {
        // вложенная рамка — исходник: раскладка умеет один уровень
        if self.stack.iter().any(|c| c.is_some()) {
            self.broken = true;
        }
        let idx = self.flow.clusters.len();
        let title = display
            .or_else(|| self.descs.get(id).cloned())
            .or_else(|| Some(id.to_string()));
        self.flow.clusters.push(Cluster {
            title,
            members: Vec::new(),
        });
        self.cluster_ids.insert(id.to_string(), idx);
        // состояние, описанное до открытия, становится членом рамки
        if let Some(&i) = self.ids.get(id) {
            self.flow.nodes[i].cluster = Some(idx);
            self.flow.clusters[idx].members.push(i);
        }
        self.stack.push(Some(idx));
        Some(())
    }

    /// заметка: одна строка с `:` или многострочная до `end note`
    fn note(&mut self) -> Option<()> {
        let head = self.lx.statement();
        if head.contains(':') {
            return Some(());
        }
        loop {
            self.lx.ws();
            self.lx.peek()?;
            if self.lx.keyword("end") {
                self.lx.sp();
                if !self.lx.keyword("note") {
                    return None;
                }
                self.lx.statement();
                return Some(());
            }
            self.lx.line();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(flow: &Flow) -> Vec<&str> {
        flow.nodes.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn states_and_transitions() {
        let flow =
            parse("stateDiagram-v2\n    [*] --> Still\n    Still --> Moving : start\n").unwrap();
        assert_eq!(flow.dir, Dir::Tb);
        assert_eq!(names(&flow), ["", "Still", "Moving"]);
        assert_eq!(flow.nodes[0].shape, Shape::Dot);
        let e = &flow.edges[0];
        assert_eq!((e.from, e.to), (0, 1));
        let e = &flow.edges[1];
        assert_eq!((e.from, e.to), (1, 2));
        assert_eq!(e.label.as_deref(), Some("start"));
        assert_eq!(e.end, End::Arrow);
        assert_eq!(e.stroke, Stroke::Solid);
    }

    #[test]
    fn stop_is_the_pseudo_on_the_right() {
        let flow = parse("stateDiagram-v2\n  A --> [*]\n").unwrap();
        // A — первый узел, точка конца — второй
        assert_eq!(names(&flow), ["A", ""]);
        assert_eq!(flow.edges[0].to, 1);
    }

    #[test]
    fn descriptions_and_aliases() {
        let flow = parse(
            "stateDiagram-v2\n  s2 : Второе\n  s2 : ещё строка\n  state \"Первое\" as s1\n  s1 --> s2\n",
        )
        .unwrap();
        // узлы в порядке первого упоминания: s2 объявлен описанием раньше
        assert_eq!(names(&flow), ["Второе\nещё строка", "Первое"]);
    }

    #[test]
    fn composite_is_a_frame() {
        let flow = parse("stateDiagram-v2\n  [*] --> A\n  state Active {\n    [*] --> Idle\n  }\n")
            .unwrap();
        assert_eq!(flow.clusters.len(), 1);
        assert_eq!(flow.clusters[0].title.as_deref(), Some("Active"));
        let idle = flow.nodes.iter().position(|n| n.label == "Idle").unwrap();
        assert_eq!(flow.nodes[idle].cluster, Some(0));
        // точек `[*]` две: общая снаружи и своя в композите
        let dots: Vec<_> = flow
            .nodes
            .iter()
            .filter(|n| n.shape == Shape::Dot)
            .map(|n| n.cluster)
            .collect();
        assert_eq!(dots, [None, Some(0)]);
    }

    #[test]
    fn choice_fork_join() {
        let flow = parse(
            "stateDiagram-v2\n  state c <<choice>>\n  state f <<fork>>\n  state j <<join>>\n  A --> c\n",
        )
        .unwrap();
        assert_eq!(flow.nodes[0].shape, Shape::Decision);
        assert_eq!(flow.nodes[1].shape, Shape::Bar);
        assert_eq!(flow.nodes[2].shape, Shape::Bar);
    }

    #[test]
    fn skipped_statements() {
        let flow = parse(
            "stateDiagram-v2\n  %% комментарий\n  note right of A : заметка\n  note left of A\n    многострочная\n  end note\n  classDef bad fill:#f00\n  class A bad\n  direction LR\n  A --> B\n",
        )
        .unwrap();
        assert_eq!(flow.dir, Dir::Lr);
        assert_eq!(names(&flow), ["A", "B"]);
        assert_eq!(flow.edges.len(), 1);
    }

    #[test]
    fn not_a_state_diagram() {
        assert!(parse("flowchart TD\n  A --> B\n").is_none());
        assert!(parse("").is_none());
    }

    #[test]
    fn broken_source_is_not_parsed() {
        // незакрытый композит
        assert!(parse("stateDiagram-v2\n  state A {\n  A --> B\n").is_none());
        // лишняя скобка
        assert!(parse("stateDiagram-v2\n  }\n").is_none());
        // параллельные секции
        assert!(parse("stateDiagram-v2\n  state A {\n    --\n  }\n").is_none());
        // переход с мусором
        assert!(parse("stateDiagram-v2\n  A --> B хвост\n").is_none());
        // вложенный композит
        assert!(parse("stateDiagram-v2\n  state A {\n    state B {\n    }\n  }\n").is_none());
        // переход между композитами — к первому состоянию каждого; пустой
        // композит не рисуется
        let flow = parse("stateDiagram-v2\n  state A {\n    a1 --> a2\n  }\n  state B {\n    b1 --> b2\n  }\n  A --> B\n").unwrap();
        let a1 = flow.nodes.iter().position(|n| n.label == "a1").unwrap();
        let b1 = flow.nodes.iter().position(|n| n.label == "b1").unwrap();
        let e = flow.edges.last().unwrap();
        assert_eq!((e.from, e.to), (a1, b1));
        assert!(parse("stateDiagram-v2\n  state A {\n  }\n  X --> A\n").is_none());
    }

    #[test]
    fn limits() {
        let many: String = (0..MAX_STATES + 1)
            .map(|i| format!("s{i} --> t\n"))
            .collect();
        assert!(parse(&format!("stateDiagram-v2\n{many}")).is_none());
    }

    /// ссылка на композит до объявления — тот же граф, что после: узла-заглушки
    /// внутри рамки нет, переход приходит к первому члену (D14)
    #[test]
    fn composite_reference_order_independent() {
        let early =
            parse("stateDiagram-v2\n[*] --> Work\nstate Work {\nActive --> Done\n}\n").unwrap();
        let late =
            parse("stateDiagram-v2\nstate Work {\nActive --> Done\n}\n[*] --> Work\n").unwrap();
        // каноническая форма графа: пары подписей концов рёбер, отсортированы
        let canon = |f: &Flow| -> Vec<(String, String)> {
            let mut es: Vec<(String, String)> = f
                .edges
                .iter()
                .map(|e| (f.nodes[e.from].label.clone(), f.nodes[e.to].label.clone()))
                .collect();
            es.sort();
            es
        };
        assert_eq!(canon(&early), canon(&late));
        assert_eq!(early.nodes.len(), late.nodes.len());
        // узла Work не существует ни в одной из перестановок: Work — рамка
        for f in [&early, &late] {
            assert!(
                f.nodes.iter().all(|n| n.label != "Work"),
                "заглушка композита: {:?}",
                names(f)
            );
            assert!(
                f.clusters
                    .iter()
                    .any(|c| c.title.as_deref() == Some("Work")),
                "рамка Work потеряна"
            );
        }
        // переход к композиту до его объявления находит первого члена
        let e = early.edges.first().expect("переход [*] --> Work");
        assert_eq!(early.nodes[e.to].label, "Active");
    }

    /// описание композита до его объявления — заголовок рамки, без узла
    #[test]
    fn composite_description_before_opening() {
        let flow =
            parse("stateDiagram-v2\nWork : Обработка\n[*] --> Work\nstate Work {\nA --> B\n}\n")
                .unwrap();
        assert!(
            flow.nodes.iter().all(|n| n.label != "Work"),
            "{:?}",
            names(&flow)
        );
        assert_eq!(flow.clusters[0].title.as_deref(), Some("Обработка"));
    }
}
