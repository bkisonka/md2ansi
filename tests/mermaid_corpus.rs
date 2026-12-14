//! Диаграммы mermaid через публичный API: рендер в каждом профиле, исходник,
//! HTML, линтер и автофикс, а также случайные схемы — раскладка не паникует.

use md2ansi::ansi::Profile;
use md2ansi::lint::{fix, lint};
use md2ansi::math::{MathMode, Scripts};
use md2ansi::mermaid::MermaidMode;
use md2ansi::render_terminal::{render, Graphics, RenderOpts};
use md2ansi::width::str_width;
use md2ansi::{parse_markdown, MdParser};

fn opts(profile: Profile, width: usize, mermaid: MermaidMode) -> RenderOpts {
    RenderOpts {
        graphics: Graphics::None,
        profile,
        width,
        wrap: true,
        osc8: false,
        math: MathMode::Render,
        mermaid,
        scripts: Scripts::Unicode,
    }
}

fn out(md: &str, profile: Profile, width: usize, mermaid: MermaidMode) -> String {
    render(&parse_markdown(md), &opts(profile, width, mermaid))
}

fn fence(src: &str) -> String {
    format!("```mermaid\n{src}```\n")
}

/// корректные схемы: то, что читатель вставляет в README
const CORPUS: &[&str] = &[
    "flowchart TD\n    S([Start]) --> C{OK?}\n    C -->|yes| P[Process]\n    C -->|no| E([Error])\n    P --> D[(Store)]\n",
    "graph TD\n    A[Christmas] -->|Get money| B(Go shopping)\n    B --> C{Let me think}\n    C -->|One| D[Laptop]\n    C -->|Two| E[iPhone]\n",
    "flowchart TD\n    A[Start] --> B{Is it?}\n    B -- Yes --> C[OK]\n    C --> D[Rethink]\n    D --> B\n    B -- No --> E[End]\n",
    "flowchart LR\n    A[Start] --> B{Ready?}\n    B -- yes --> C[Go]\n    B -- no --> A\n",
    "flowchart TB\n    c1-->a2\n    subgraph one\n    a1-->a2\n    end\n    subgraph two\n    b1-->b2\n    end\n    subgraph three\n    c1-->c2\n    end\n",
    "graph TD\n  A & B --> C & D\n  C --> E[Done]\n",
    "flowchart RL\n  A --o B --x C <--> D o--o E x--x F --- G -.- H === I\n",
    "flowchart BT\n  subgraph нижний [Низ]\n    A --> B\n  end\n  B --> C[[Верх]]\n",
    "%%{ init: { 'theme': 'dark' } }%%\nflowchart TD\n  classDef big font-size:30px\n  class A big\n  style B fill:#f9f\n  A[Сборка]:::big --> B{Тесты}\n  click B \"https://example.com\"\n",
    "graph LR\n  A[Длинная подпись узла, которая не влезает в строку целиком и переносится] --> B[\"Кавычки &quot; и <теги>\"]\n",
    "graph TD\n  a[Rect] --> b(Rounded) --> c([Stadium]) --> d[[Subroutine]] --> e[(Cylinder)] --> f((Go)) --> g{Decision?} --> h{{Hexagon}}\n",
    "graph LR\n  X@{ shape: stadium, label: \"Новая запись\" } --> Y\n",
    "sequenceDiagram\n  Alice->>+Bob: Hi Bob\n  Bob-->>-Alice: Hi!\n  Note over Alice,Bob: встреча\n  loop пока не устали\n    Alice->>Bob: ещё\n  end\n",
    "sequenceDiagram\n  participant A as Алиса\n  A->>A: сама себе\n  A-x B: крест\n  A-->>B: ответ\n",
    "stateDiagram-v2\n  [*] --> Still\n  Still --> Moving : start\n  Moving --> Crash : hit\n  Crash --> [*]\n",
    "stateDiagram-v2\n  state Active {\n    [*] --> Idle\n    Idle --> Busy : work\n  }\n  state check <<choice>>\n  Idle --> check : verify\n  check --> Active : ok\n",
    "stateDiagram\n  [*] --> A\n  A --> [*]\n",
    "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  CUSTOMER {\n    string name PK\n    string email\n  }\n  PERSON }|..|{ CAR : driver\n",
    "erDiagram\n  subgraph люди\n    PERSON\n  end\n  PERSON ||--o{ CAR : drives\n",
    "classDiagram\n  class Shape <<abstract>>\n  Shape <|-- Square\n  Square *-- Line\n  Line o-- Dot\n  Customer \"1\" --> \"*\" Order : buys\n  Fuel ..> Engine\n",
    "classDiagram\n  class BankAccount{\n    +String owner\n    -BigDecimal balance\n    +deposit(amount) bool\n  }\n  namespace Auth {\n    class Login\n  }\n  direction LR\n  Login --> Guard\n",
    "mindmap\n  root((мир))\n    Европа\n      Франция\n    Азия\n      Япония\n",
    "mindmap\n  корень\n    глава\n      id[текст]\n",
    "gitGraph\n  commit id: \"A\"\n  branch dev\n  checkout dev\n  commit tag: \"v1\"\n  checkout main\n  merge dev id: \"M\"\n  commit type: HIGHLIGHT\n",
    "timeline\n  title История\n  2002 : LinkedIn\n  2004 : Facebook : Google\n  section Теперь\n  2020 : Роботы\n",
    "journey\n  title Мой день\n  section Утро\n  Чай: 5: Я\n  Работать: 1: Я, Кот\n",
    "gantt\n  dateFormat YYYY-MM-DD\n  title План\n  section Работа\n  Задача A :a1, 2024-01-01, 10d\n  Задача B :done, after a1, 2d\n  Точка :milestone, m1, 2024-01-20, 0d\n",
    "kanban\n  todo[Todo]\n      id1[Написать доку]\n      id2[Ресёрч]@{ priority: 'High' }\n  done[Done]\n      id3[Фикс]\n",
    "packet\n  0-15: \"Source Port\"\n  16-31: \"Destination Port\"\n  +8: \"Type\"\n",
    "quadrantChart\n  title Кампании\n  x-axis Низкий охват --> Высокий охват\n  y-axis Низкий --> Высокий\n  quadrant-1 Развить\n  quadrant-2 Продвинуть\n  Кампания A: [0.3, 0.6]\n  Кампания B: [0.8, 0.1]\n",
    "pie title Pets\n  \"Dogs\" : 386\n",
    "requirementDiagram\n  requirement req {\n    id: 1\n    text: тест.\n    risk: high\n  }\n  element e {\n    type: sim\n  }\n  e - satisfies -> req\n",
    "block-beta\n  columns 3\n  a[\"A\"] b c\n  block:ID\n    d e\n  end\n  a --> c\n",
    "architecture-beta\n  group api[API]\n  service db[БД] in api\n  service srv[Сервер]\n  db:L -- R:srv\n",
    "C4Context\n  Person(u, \"Клиент\")\n  System(s, \"Сервис\", \"ядро\")\n  Rel(u, s, \"Ходит\")\n",
    "info\n  Важное объявление\nshowInfo\n",
    "zenuml\n  Alice->Bob: Привет\n  Bob->Alice: Привет!\n",
    "flowchart TD\n  A[Start\n",
    "graph TD\n  A --> A\n",
    "graph TD\n  A --> B oops\n",
];

#[test]
fn every_profile_renders_the_corpus() {
    for src in CORPUS {
        let md = format!("до\n\n{}\nпосле\n", fence(src));
        for profile in [Profile::Text, Profile::Plain, Profile::C256] {
            let text = out(&md, profile, 80, MermaidMode::Render);
            assert!(text.contains("до\n") && text.ends_with("после\n"), "{src}");
            if profile == Profile::Text {
                assert!(!text.contains('\x1b'), "{src}");
                if has_boxes(&text) {
                    for line in text.lines() {
                        assert!(str_width(line) <= 80, "{src}\n{line}");
                    }
                    no_dangling(&text);
                }
            }
        }
    }
}

#[test]
fn drawn_diagrams_carry_their_labels() {
    let src = "flowchart TD\n    A[Alpha] -->|yes| B[Beta]\n    B --> C((Gamma))\n";
    let text = out(&fence(src), Profile::Text, 60, MermaidMode::Render);
    for label in ["Alpha", "yes", "Beta", "Gamma"] {
        assert!(text.contains(label), "{label}");
    }
    // картинка, а не исходник: стрелок `-->` в выводе нет
    assert!(!text.contains("-->"));
    assert!(!text.contains("flowchart"));
}

#[test]
fn source_mode_is_the_block_verbatim() {
    let src = "flowchart TD\n    A[Alpha] --> B\n";
    for profile in [Profile::Text, Profile::C256] {
        let text = out(&fence(src), profile, 60, MermaidMode::Source);
        // блок кода: отступ 4 и исходник дословно (в C256 — со стилем блока)
        assert!(text.contains("flowchart TD"), "{profile:?}");
        assert!(text.contains("A[Alpha] --> B"), "{profile:?}");
        if profile == Profile::Text {
            assert_eq!(text, "    flowchart TD\n        A[Alpha] --> B\n");
        }
    }
}

#[test]
fn what_is_not_drawn_is_the_source() {
    // другой тип, не закрылась фигура, петля, мусор в конце оператора;
    // сломанная последовательность — тоже исходник
    for src in [
        "pie title Pets\n  \"Dogs\" : 386\n",
        "sequenceDiagram\n  Alice->>Bob\n",
        "sequenceDiagram\n  loop раз\n    A->>B: без конца\n",
        "stateDiagram-v2\n  state A {\n  A --> B\n",
        "erDiagram\n  A {\n    string x\n",
        "erDiagram\n  A -- B\n",
        "classDiagram\n  class A {\n    +int x\n",
        "classDiagram\n  namespace N\n",
        "mindmap\n  корень\nвыше корня\n",
        "gitGraph\n  cherry-pick id: \"x\"\n",
        "gitGraph\n  checkout неизвестная\n",
        "timeline\n  2002 LinkedIn\n",
        "journey\n  Задача: 6: Я\n",
        "gantt\n  dateFormat DD/MM/YYYY\n  A :01/02/2024, 5d\n",
        "gantt\n  dateFormat YYYY-MM-DD\n  A :2024-02-30, 5d\n",
        "packet\n  0-15: \"A\"\n  10-20: \"B\"\n",
        "quadrantChart\n  A: [1.5, 0.2]\n",
        "sequenceDiagram\n  Alice->>Bob без двоеточия\n",
        "sequenceDiagram\n  Note слева от Alice: текст\n",
        "flowchart TD\n  A[Start\n",
        "graph TD\n  A --> A\n",
        "graph TD\n  A --> B oops\n",
        "graph TD\n",
        "requirementDiagram\n  requirement r {\n    id: 1\n  }\n  нет - contains - r\n",
        "block-beta\n  a\n  a --> нет\n",
        "architecture-beta\n  service a\n  a -- b\n",
        "C4Context\n  System(a, \"A\")\n  Rel(a, b, \"Х\")\n",
        "C4Context\n  Enterprise_Boundary(b, \"Б\") {\n    System(s, \"С\")\n",
        "info\n  текст\n",
        "zenuml\n  if (x) {\n    A->B: да\n  }\n",
    ] {
        let text = out(&fence(src), Profile::Text, 60, MermaidMode::Render);
        let expect = out(&fence(src), Profile::Text, 60, MermaidMode::Source);
        assert_eq!(text, expect, "{src}");
        for line in src.lines() {
            assert!(text.contains(&format!("    {line}\n")), "{src}: {line}");
        }
    }
}

#[test]
fn html_lint_and_fix_do_not_touch_diagrams() {
    // для парсера забор mermaid — обычный блок кода
    let src = "flowchart TD\n  A[Start] --> B\n";
    let html = parse_markdown(&fence(src));
    assert!(
        html.contains("<pre><code class=\"language-mermaid\">"),
        "{html}"
    );
    assert!(
        html.contains("flowchart TD\n  A[Start] --&gt; B\n"),
        "{html}"
    );
    let md = format!("до\n\n{}\nпосле\n", fence(src));
    let parser = MdParser::new();
    let (_, mask) = parser.parse_with_mask(&md);
    assert!(lint(&md, &mask).is_empty());
    assert_eq!(fix(&md, &mask), md);
    // не закрылся, пока печатают, — одна находка, как у любого забора:
    // незакрытый блок кода; про саму схему линтер молчит
    let md = "```mermaid\nflowchart TD\n  A[Star";
    let (_, mask) = parser.parse_with_mask(md);
    let issues = lint(md, &mask);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].msg.contains("Незакрытый блок кода"), "{issues:?}");
}

#[test]
fn picture_is_centred_and_keeps_room_for_indent() {
    let src = "graph LR\n  A --> B\n";
    let md = format!(
        "- пункт\n\n  ```mermaid\n  {}\n  ```\n",
        src.replace('\n', "\n  ")
    );
    let text = out(&md, Profile::Text, 30, MermaidMode::Render);
    // в пункте списка картинке нужна отбивка от его первой строки
    assert!(text.starts_with("- пункт\n\n"), "{text}");
    assert!(text.contains("┌───┐"), "{text}");
    for line in text.lines() {
        assert!(str_width(line) <= 30, "{line}");
    }
}

/// узкий терминал поворачивает схему, ещё уже — исходник
#[test]
fn width_fallback_through_the_renderer() {
    let src = "graph LR\n  A[Alpha] --> B[Beta]\n";
    let wide = out(&fence(src), Profile::Text, 40, MermaidMode::Render);
    assert!(wide.contains("│ Alpha ├────► Beta  │"), "{wide}");
    let turned = out(&fence(src), Profile::Text, 12, MermaidMode::Render);
    assert!(turned.contains("┌───▼───┐"), "{turned}");
    let source = out(&fence(src), Profile::Text, 7, MermaidMode::Render);
    assert!(source.contains("    graph LR\n"), "{source}");
}

/// образец диаграммы в README: исходник в заборе `text` и картинка в
/// следующем заборе
fn readme_sample(doc: &str) -> (String, Vec<String>) {
    let src = &doc[doc.find("```text\nflowchart TD\n").unwrap() + "```text\n".len()..];
    let source = src[..src.find("\n```\n").unwrap()].to_string() + "\n";
    let pic = &src[src.find("\n```\n").unwrap() + "\n```\n".len()..];
    let pic = &pic[pic.find("```\n").unwrap() + "```\n".len()..];
    (
        source,
        pic[..pic.find("\n```\n").unwrap()]
            .lines()
            .map(String::from)
            .collect(),
    )
}

/// картинка в README — та, что печатает программа
#[test]
fn readme_picture_is_what_the_program_prints() {
    for doc in [
        include_str!("../README.md"),
        include_str!("../README.ru.md"),
    ] {
        let (source, picture) = readme_sample(doc);
        let text = out(&fence(&source), Profile::Text, 40, MermaidMode::Render);
        assert_eq!(text.lines().collect::<Vec<_>>(), picture, "{source}");
    }
}

/// генератор без зависимостей: xorshift
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// случайная, но корректная схема: направление, фигуры, виды связей
fn random_flow(rng: &mut Rng) -> String {
    let dirs = ["TD", "LR", "BT", "RL"];
    let shapes = [
        "[{0}]",
        "({0})",
        "([{0}])",
        "[[{0}]]",
        "[({0})]",
        "(({0}))",
        "{{{0}}}",
        "[\"{0}\"]",
    ];
    let links = [
        "-->",
        "---",
        "-.->",
        "==>",
        "<-->",
        "o--o",
        "x--x",
        "--o",
        "--x",
        "<--",
        "-- да -->",
    ];
    let n = 2 + rng.below(9) as usize;
    let mut s = format!("flowchart {}\n", dirs[rng.below(4) as usize]);
    for i in 0..n {
        s.push_str(&format!(
            "  n{i}{}",
            shapes[rng.below(shapes.len() as u64) as usize].replace("{0}", &format!("Узел {i}"))
        ));
        if rng.below(4) == 0 {
            s.push_str(":::к");
        }
        s.push('\n');
    }
    for i in 1..n {
        let a = if rng.below(3) == 0 {
            rng.below(i as u64) as usize
        } else {
            i - 1
        };
        s.push_str(&format!(
            "  n{a} {} n{i}\n",
            links[rng.below(links.len() as u64) as usize]
        ));
    }
    s
}

#[test]
fn random_diagrams_never_panic() {
    let mut rng = Rng(0x5eed);
    let mut drawn = 0;
    for k in 0..600 {
        let mut src = random_flow(&mut rng);
        // половину портим: обрезаем, вставляем мусор — как в редакторе на середине набора
        if k % 2 == 1 {
            let chars: Vec<char> = src.chars().collect();
            src = chars[..rng.below(chars.len() as u64) as usize]
                .iter()
                .collect();
        }
        if k % 7 == 0 {
            src.push_str("  & > } x -- |\" subgraph end class\n");
        }
        let md = fence(&src);
        for profile in [Profile::Text, Profile::C256] {
            for width in [20usize, 80] {
                let text = out(&md, profile, width, MermaidMode::Render);
                if profile == Profile::Text {
                    let drawn_now = has_boxes(&text);
                    drawn += drawn_now as usize;
                    if drawn_now {
                        // картинка — не шире терминала; исходник же — блок кода,
                        // он не переносится, как и любой другой
                        for line in text.lines() {
                            assert!(str_width(line) <= width, "{src}\n{line}");
                        }
                        no_dangling(&text);
                    }
                }
            }
        }
        // исходник не теряется ни при какой схеме: режим исходника — это
        // в точности обычный блок кода
        let source = out(&md, Profile::Text, 80, MermaidMode::Source);
        let code = out(
            &md.replace("```mermaid", "```text"),
            Profile::Text,
            80,
            MermaidMode::Render,
        );
        assert_eq!(source, code, "{src}");
    }
    // что-то при этом должно было нарисоваться, а не уйти в исходник
    assert!(drawn > 100, "нарисовано {drawn}");
}

/// висячий конец линии: клетка с одним плечом. В нарисованном каждое ребро
/// доведено до наконечника, знака фигуры или рамки узла — таких клеток нет
fn no_dangling(text: &str) {
    for stub in ['╶', '╴', '╷', '╵'] {
        assert!(!text.contains(stub), "висячий конец линии:\n{text}");
    }
}

/// нарисована ли хоть одна рамка узла
fn has_boxes(text: &str) -> bool {
    text.lines()
        .any(|l| l.contains("┌") || l.contains("╭") || l.contains("╱"))
}

/// строка без SGR-последовательностей: так её ширину видит терминал
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut sgr = false;
    for c in line.chars() {
        match c {
            '\x1b' => sgr = true,
            'm' if sgr => sgr = false,
            _ if !sgr => out.push(c),
            _ => {}
        }
    }
    out
}

/// С цветом схема рисуется точками суб-сетки (Брайль) цветом линий, без
/// подложек. Случайные схемы укладываются в ширину
#[test]
fn random_diagrams_are_painted() {
    let mut rng = Rng(0x9a1f);
    let mut painted = 0;
    for _ in 0..300 {
        let src = random_flow(&mut rng);
        for profile in [Profile::C256, Profile::TrueColor] {
            let text = out(&fence(&src), profile, 80, MermaidMode::Render);
            let dots = text.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c));
            if profile == Profile::TrueColor && text.contains("38;2;") && dots {
                painted += 1;
            }
            if text.contains("38;2;") {
                assert!(!text.contains("48;2;"), "подложка: {src}");
                for line in text.lines() {
                    assert!(str_width(&plain(line)) <= 80, "{src}\n{line}");
                }
            }
        }
    }
    assert!(painted > 100, "нарисовано точками {painted}");
}
