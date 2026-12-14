//! Mind-карта (`mindmap`): отступное дерево — вложенность задаётся
//! отступом, фигура узла — обрамлением текста: `[…]` квадрат,
//! `(…)` скругление, `((…))` круг, `))…((` удар, `)…(` облако,
//! `{{…}}` шестиугольник.
//!
//! В терминале карта рисуется деревом-списком, как вывод `tree`: направляющие
//! `│ ├ └` и текст узла с его обрамлением — фигуры читаются по скобкам.
//! Иконки `::icon(…)` и классы `:::имя` пропускаются. Корень — первый узел;
//! узел глубже последнего написанного без родителя — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::str_width;

/// пределы: что больше — исходник
const MAX_NODES: usize = 300;
const MAX_CELLS: usize = 120_000;

/// фигура узла: как у mermaid, по обрамлению текста
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Plain,
    Square,
    Rounded,
    Circle,
    Bang,
    Cloud,
    Hexagon,
}

pub(crate) struct Node {
    /// уровень вложенности: корень — 0
    pub depth: usize,
    pub text: String,
    pub shape: Shape,
}

pub(crate) struct Diagram {
    /// узлы в порядке написания (глубина-первый)
    pub nodes: Vec<Node>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut headed = false;
    // отступ корня: глубина считается от него
    let mut base: Option<usize> = None;
    // отступы по текущей ветке: стек фактических отступов уровней
    let mut stack: Vec<usize> = Vec::new();
    // стек открытых узлов: индекс узла-предка для каждого уровня
    for line in src.lines() {
        let t = line.trim_end();
        let raw = t.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("mindmap") {
                return None;
            }
            headed = true;
            continue;
        }
        // иконки и классы не рисуются
        if raw.starts_with("::") {
            continue;
        }
        let indent = t.len() - t.trim_start().len();
        // таб — четыре клетки
        let indent = indent + t.matches('\t').count() * 3;
        // глубина — по СТЕКУ фактических отступов, а не делением на шаг:
        // у галереи шаг отступов не обязан быть ровно INDENT, и деление
        // роняло уровни (A и C становились корнями при 2/3/4/3)
        let base = *base.get_or_insert(indent);
        if indent < base {
            return None;
        }
        // глубина — по стеку фактических отступов открытых уровней: мельче —
        // возврат на ближайший уровень с отступом не глубже; глубже — новый
        // уровень с любым шагом: у mermaid вложенность чисто отступная,
        // и ровный шаг в 4 пробела (как у галереи) — не «перепрыгнутый
        // уровень», а обычная запись. Деление (indent-base)/INDENT ломалось
        // на неравных шагах отступа: у корня 2/3/4/3 уровни A и C
        // становились корнями
        if stack.is_empty() {
            stack.push(indent);
        } else {
            while stack.len() > 1 && indent < *stack.last().unwrap() {
                stack.pop();
            }
            if indent > *stack.last().unwrap() {
                stack.push(indent);
            }
        }
        let depth = stack.len() - 1;
        let (text, shape) = node_text(raw)?;
        if nodes.len() >= MAX_NODES {
            return None;
        }
        // узел глубже 0 без родителя (первая строка глубже) — исходник
        let allowed = match nodes.last() {
            None => depth == 0,
            Some(prev) => depth <= prev.depth + 1,
        };
        if !allowed {
            return None;
        }
        nodes.push(Node { depth, text, shape });
    }
    if !headed || nodes.is_empty() {
        return None;
    }
    Some(Diagram { nodes })
}

/// текст и фигура узла: обрамление снимается, `:::класс` отрезается
fn node_text(raw: &str) -> Option<(String, Shape)> {
    let raw = raw.trim();
    // суффикс класса: `текст ::: имя`
    let raw = match raw.find(":::") {
        Some(i) => raw[..i].trim_end(),
        None => raw,
    };
    if raw.is_empty() {
        return None;
    }
    // обрамление стоит после идентификатора: `id[текст]`; длинные
    // открыватели раньше коротких
    for (open, close, shape) in [
        ("((", "))", Shape::Circle),
        ("))", "((", Shape::Bang),
        ("{{", "}}", Shape::Hexagon),
        ("[", "]", Shape::Square),
        ("(", ")", Shape::Rounded),
        (")", "(", Shape::Cloud),
    ] {
        if let Some(o) = raw.find(open) {
            if let Some(rel) = raw[o + open.len()..].find(close) {
                let inner = &raw[o + open.len()..o + open.len() + rel];
                return Some((clean_label(inner), shape));
            }
        }
    }
    Some((clean_label(raw), Shape::Plain))
}

/// строка рисунка: направляющие и текст узла (без обрамления-скобок)
struct Row {
    /// колонка текста: длина направляющих
    x: usize,
    prefix: String,
    text: String,
    root: bool,
}

fn layout_of(d: &Diagram) -> Vec<Row> {
    let mut rows = Vec::with_capacity(d.nodes.len());
    // есть ли на уровне ещё потомки ниже: направляющая `│` или пробел
    let mut more = vec![false; d.nodes.len() + 1];
    for (i, node) in d.nodes.iter().enumerate() {
        // последний ли это узел на своём уровне до возврата наверх
        let last = !d.nodes[i + 1..]
            .iter()
            .take_while(|next| next.depth >= node.depth)
            .any(|next| next.depth == node.depth);
        let mut x = 0usize;
        let mut prefix = String::new();
        if node.depth > 0 {
            for more_k in &more[1..node.depth] {
                prefix.push_str(if *more_k { "│ " } else { "  " });
            }
            prefix.push_str(if last { "└─" } else { "├─" });
            x = prefix.chars().count();
        }
        let bracket = |t: &str| match node.shape {
            Shape::Plain => t.to_string(),
            Shape::Square => format!("[{t}]"),
            Shape::Rounded => format!("({t})"),
            Shape::Circle => format!("(({t}))"),
            Shape::Bang => format!("){t}("),
            Shape::Cloud => format!("){t}("),
            Shape::Hexagon => format!("{{{t}}}"),
        };
        rows.push(Row {
            x,
            prefix,
            text: bracket(&node.text),
            root: node.depth == 0,
        });
        more[node.depth] = !last;
        for more_k in &mut more[node.depth + 1..] {
            *more_k = false;
        }
    }
    rows
}

pub(crate) fn draw(
    d: &Diagram,
    width: usize,
    look: layout::Look<'_>,
    _roomy: bool,
) -> Option<Output> {
    let rows = layout_of(d);
    let w = MARGIN
        + rows
            .iter()
            .map(|r| r.x + str_width(&r.text))
            .max()
            .unwrap_or(0);
    let h = rows.len();
    if w > width {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    let style = |root: bool| {
        if root {
            Style::default().with_bold()
        } else {
            Style::default()
        }
    };
    let plain = Style::default();
    brief.draw(
        w,
        h,
        |cv| {
            for (k, row) in rows.iter().enumerate() {
                cv.text(MARGIN as isize, k as isize, &row.prefix, Pen::Line);
                cv.text(
                    (MARGIN + row.x) as isize,
                    k as isize,
                    &row.text,
                    if row.root { Pen::Title } else { Pen::Text },
                );
            }
        },
        |_r| {},
        |g, _ink| {
            for (k, row) in rows.iter().enumerate() {
                g.text(MARGIN as isize, k as isize, &row.prefix, plain);
                g.text(
                    (MARGIN + row.x) as isize,
                    k as isize,
                    &row.text,
                    style(row.root),
                );
            }
        },
    )
}

const MARGIN: usize = 1;

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("карта разобрана")
    }

    #[test]
    fn tree_by_indent() {
        let d = parsed("mindmap\n  root\n    Первая\n      Внучка\n    Вторая\n");
        let depths: Vec<usize> = d.nodes.iter().map(|n| n.depth).collect();
        assert_eq!(depths, [0, 1, 2, 1]);
        assert_eq!(d.nodes[0].text, "root");
    }

    #[test]
    fn shapes_by_delimiters() {
        let d = parsed(
            "mindmap\n    корень\n      id[текст]\n      id(скругл)\n      id((круг))\n      id))удар((\n      id)облако(\n      id{{шестигр}}\n",
        );
        let shapes: Vec<Shape> = d.nodes.iter().map(|n| n.shape).collect();
        assert_eq!(
            shapes,
            [
                Shape::Plain,
                Shape::Square,
                Shape::Rounded,
                Shape::Circle,
                Shape::Bang,
                Shape::Cloud,
                Shape::Hexagon
            ]
        );
        assert_eq!(d.nodes[1].text, "текст");
        // отображается содержимое обрамления, как у mermaid
        assert_eq!(d.nodes[1].text, "текст");
    }

    #[test]
    fn icons_and_classes_are_skipped() {
        let d = parsed("mindmap\n  корень\n    ::icon(fa fa-book)\n    глава ::: большой\n");
        assert_eq!(d.nodes.len(), 2);
        assert_eq!(d.nodes[1].text, "глава");
    }

    #[test]
    fn broken_source() {
        // не то и пусто
        assert!(parse("flowchart TD\n  A --> B\n").is_none());
        assert!(parse("mindmap\n").is_none());
        assert!(parse("").is_none());
    }

    /// вложенность чисто отступная: ровный шаг в 4 пробела (как у галереи
    /// и у примеров mermaid) — обычное дерево, а не «перепрыгнутый уровень»
    #[test]
    fn four_space_step_is_a_tree() {
        let d = parsed(
            "mindmap\n    root((мир))\n        Европа\n            Франция\n            Германия\n        Азия\n            Япония\n",
        );
        let depths: Vec<usize> = d.nodes.iter().map(|n| n.depth).collect();
        assert_eq!(depths, [0, 1, 2, 2, 1, 2]);
        assert_eq!(d.nodes[0].text, "мир");
        // отступ меньше корневого — исходник
        assert!(parse("mindmap\n    корень\n  выше корня\n").is_none());
    }

    #[test]
    fn drawn_as_tree() {
        let d = parsed("mindmap\n  root\n    A\n    B\n      C\n");
        let out = draw(&d, 60, layout::Look::Lines, false).expect("нарисована");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], " root");
        assert_eq!(rows[1], " ├─A");
        assert_eq!(rows[2], " └─B");
        assert_eq!(rows[3], "   └─C");
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed("mindmap\n  корень\n    очень длинная ветка с длинным текстом узла\n");
        assert!(draw(&d, 20, layout::Look::Lines, false).is_none());
    }
}
