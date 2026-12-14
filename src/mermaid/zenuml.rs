//! ZenUML (`zenuml`): последовательность в джава-стиле. Поддерживается ядро
//! синтаксиса: объявления участников (`Alice` или через запятую) и сообщения
//! `A->B: текст` (синхронное), `A->>B: текст`, `A>>B: текст` (асинхронное).
//! Управление (`if`, `for`, `try`, `par`), `return`, создание объектов —
//! не разобрать честно в терминальную последовательность: исходник.
//!
//! Разбор строгий: незнакомая строка — исходник. Комментарии `//` и
//! `autonumber` пропускаются.

use std::collections::HashMap;

use super::label::clean_label;
use super::seq::{self, Head, Step};

/// предел: что больше — исходник
const MAX_STEPS: usize = 400;

/// имя участника: идентификатор (буквы, цифры, `_`)
fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

pub(crate) fn parse(src: &str) -> Option<seq::Diagram> {
    let mut actors: Vec<String> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut steps: Vec<Step> = Vec::new();
    let mut headed = false;
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") || t.starts_with("//") {
            continue;
        }
        if t.eq_ignore_ascii_case("autonumber") {
            continue;
        }
        if !headed {
            if !t.eq_ignore_ascii_case("zenuml") {
                return None;
            }
            headed = true;
            continue;
        }
        let mut ensure = |name: &str| -> Option<usize> {
            if let Some(&i) = ids.get(name) {
                return Some(i);
            }
            let i = actors.len();
            actors.push(name.to_string());
            ids.insert(name.to_string(), i);
            Some(i)
        };
        // сообщение: `A->B: т`, `A->>B: т`, `A>>B: т`
        let arrow = ["->>", ">>", "->"]
            .iter()
            .find_map(|a| t.find(a).map(|i| (*a, i)));
        if let Some((arrow, i)) = arrow {
            let from = &t[..i];
            let rest = &t[i + arrow.len()..];
            let (to, text) = rest.split_once(':')?;
            let to = to.trim();
            if !is_name(from.trim()) || !is_name(to) {
                return None;
            }
            let text = clean_label(text.trim());
            if text.is_empty() {
                return None;
            }
            let from_id = ensure(from.trim())?;
            let to_id = ensure(to)?;
            if from_id == to_id {
                return None;
            }
            if steps.len() >= MAX_STEPS {
                return None;
            }
            steps.push(Step::Msg(seq::simple_msg(
                from_id,
                to_id,
                text,
                false,
                Head::Arrow,
            )));
            continue;
        }
        // объявление: `Alice` или `Alice, Bob`
        let mut declared = false;
        for name in t.split(',') {
            let name = name.trim();
            if !is_name(name) {
                return None;
            }
            ensure(name)?;
            declared = true;
        }
        if !declared {
            return None;
        }
    }
    if !headed || actors.is_empty() {
        return None;
    }
    Some(seq::Diagram {
        actors,
        steps,
        frames: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mermaid::layout::{self, Output};

    #[test]
    fn declarations_and_messages() {
        let d = parse("zenuml\n  Alice, Bob\n  Alice->Bob: Привет\n  Bob->Alice: Привет!\n  Alice>>Bob: Асинхронно\n")
            .unwrap();
        assert_eq!(d.actors, ["Alice", "Bob"]);
        assert_eq!(d.steps.len(), 3);
        assert!(d.frames.is_empty());
        // участники объявляются и использованием
        let d = parse("zenuml\n  A->B: раз\n  C->A: два\n").unwrap();
        assert_eq!(d.actors, ["A", "B", "C"]);
    }

    #[test]
    fn drawn_as_sequence() {
        let d = parse("zenuml\n  Alice->Bob: Привет\n  Bob->Alice: Привет!\n").unwrap();
        let out = seq::draw(&d, 60, layout::Look::Lines, false).expect("нарисована");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Alice", "Bob", "Привет"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn broken_source() {
        // управление и прочее — не ядро: исходник
        assert!(parse("zenuml\n  if (x) {\n    A->B: да\n  }\n").is_none());
        assert!(parse("zenuml\n  return ответ\n").is_none());
        assert!(parse("zenuml\n  A.method()\n").is_none());
        // сообщение без текста
        assert!(parse("zenuml\n  A->B:\n").is_none());
        // сообщение самому себе
        assert!(parse("zenuml\n  A->A: цикл\n").is_none());
        // нет заголовка
        assert!(parse("A->B: раз\n").is_none());
        // не то
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
    }
}
