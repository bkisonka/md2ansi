//! Мини-токенизатор HTML (md2ansi): парсит РОВНО то, что рождает парсер —
//! whitelist тегов и атрибутов, значения атрибутов без сырых кавычек
//! (экранированы как &quot;). Блоки кода <pre><code>…</code></pre> схлопываются
//! в одно событие CodeBlock, чтобы рендер не собирал состояние вручную;
//! формула <code class="language-math">…</code> — в одно событие Math.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    P,
    Br,
    Hr,
    H(u8),
    Pre,
    Code,
    Blockquote,
    Ul,
    Ol,
    Li,
    Table,
    Thead,
    Tbody,
    Tr,
    Th,
    Td,
    A,
    Img,
    Strong,
    Em,
    Del,
}

#[derive(Debug, Clone, Default)]
pub struct Attrs {
    pub href: Option<String>,
    pub title: Option<String>,
    pub alt: Option<String>,
    pub align: Option<String>,
    pub start: Option<u64>,
    /// язык из class="language-X"
    pub lang: Option<String>,
    /// `<li>` и сразу перевод строки: тело пункта начинается с блока — так
    /// парсер печатает пункты loose-списка и пункты, начатые с блока
    pub block_start: bool,
}

#[derive(Debug)]
pub enum Ev {
    Start(Tag, Attrs),
    End(Tag),
    /// экранированный текст (&amp; &lt; &gt; &quot;)
    Text(String),
    /// <pre><code[ class="language-X"]>…</code></pre>
    CodeBlock {
        lang: Option<String>,
        text: String,
    },
    /// <code class="language-math">…</code> — формула (`$…$`, `\(…\)`)
    /// целиком, с разделителями; для рендера это одно слово, которое нельзя
    /// разорвать
    Math(String),
}

fn tag_name(s: &str) -> Option<(Tag, usize)> {
    let b = s.as_bytes();
    let read = |n: &str| -> Option<()> {
        // сравнение по байтам: строковый срез паниковал бы на кириллице
        let nb = n.as_bytes();
        if b.len() >= nb.len() && &b[..nb.len()] == nb {
            // граница тега: не буква/цифра после имени
            match b.get(nb.len()) {
                None | Some(b'>' | b' ' | b'\t' | b'\n' | b'/' | b'"' | b'=') => Some(()),
                Some(c) if c.is_ascii_alphanumeric() => None,
                Some(_) => Some(()),
            }
        } else {
            None
        }
    };
    for (n, lvl) in [
        ("h1", 1),
        ("h2", 2),
        ("h3", 3),
        ("h4", 4),
        ("h5", 5),
        ("h6", 6),
    ] {
        if read(n).is_some() {
            return Some((Tag::H(lvl), n.len()));
        }
    }
    let pairs: [(&str, Tag); 16] = [
        ("p", Tag::P),
        ("br", Tag::Br),
        ("hr", Tag::Hr),
        ("pre", Tag::Pre),
        ("code", Tag::Code),
        ("blockquote", Tag::Blockquote),
        ("ul", Tag::Ul),
        ("ol", Tag::Ol),
        ("li", Tag::Li),
        ("table", Tag::Table),
        ("thead", Tag::Thead),
        ("tbody", Tag::Tbody),
        ("tr", Tag::Tr),
        ("th", Tag::Th),
        ("td", Tag::Td),
        ("a", Tag::A),
    ];
    for (n, t) in pairs {
        if read(n).is_some() {
            return Some((t, n.len()));
        }
    }
    if read("img").is_some() {
        return Some((Tag::Img, 3));
    }
    if read("strong").is_some() {
        return Some((Tag::Strong, 6));
    }
    if read("em").is_some() {
        return Some((Tag::Em, 2));
    }
    if read("del").is_some() {
        return Some((Tag::Del, 3));
    }
    None
}

/// Разбор строки атрибутов (до «>»): key="value" — значения без сырых кавычек.
fn parse_attrs(s: &str) -> Attrs {
    let mut attrs = Attrs::default();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // пропустить пробельные
        while matches!(b.get(i), Some(b' ' | b'\t' | b'\n')) {
            i += 1;
        }
        // имя атрибута
        let start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
            i += 1;
        }
        if i == start {
            break; // мусор — дальше нет атрибутов
        }
        let name = &s[start..i];
        if b.get(i) != Some(&b'=') || b.get(i + 1) != Some(&b'"') {
            continue; // атрибут без значения — игнорируем
        }
        i += 2;
        let vstart = i;
        while i < b.len() && b[i] != b'"' {
            i += 1;
        }
        // значения парсер экранирует тем же esc(), что и текст (`alt="a &amp; b"`,
        // `href="/x?b=1&amp;c=2"`): без раскрытия они уходят в вывод как есть
        let value = unescape(&s[vstart..i.min(b.len())]);
        i += 1; // закрывающая кавычка
        match name {
            "href" => attrs.href = Some(value),
            "title" => attrs.title = Some(value),
            "alt" => attrs.alt = Some(value),
            "align" => attrs.align = Some(value),
            "start" => attrs.start = value.parse().ok(),
            "class" => {
                // class="language-X"
                if let Some(lang) = value.strip_prefix("language-") {
                    if !lang.is_empty() {
                        attrs.lang = Some(lang.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    attrs
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Токенизация HTML-фрагмента парсера.
pub fn tokenize(html: &str) -> Vec<Ev> {
    let mut out: Vec<Ev> = Vec::new();
    let b = html.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            // текстовый прогон до следующего '<'
            let lt = html[i..].find('<').map(|p| p + i).unwrap_or(b.len());
            out.push(Ev::Text(unescape(&html[i..lt])));
            i = lt;
            continue;
        }
        // '<' в конце — текст
        if i + 1 >= b.len() {
            out.push(Ev::Text("<".to_string()));
            break;
        }
        if b[i + 1] == b'/' {
            // закрывающий тег
            let Some(gt) = html[i..].find('>') else {
                out.push(Ev::Text(unescape(&html[i..])));
                break;
            };
            if let Some((tag, _)) = tag_name(&html[i + 2..]) {
                out.push(Ev::End(tag));
            } else {
                out.push(Ev::Text(unescape(&html[i..i + gt + 1])));
            }
            i += gt + 1;
            continue;
        }
        // открывающий тег: имя, атрибуты, «>» или «/>»
        if let Some((tag, nlen)) = tag_name(&html[i + 1..]) {
            // CodeBlock: <pre><code …>текст</code></pre>
            if tag == Tag::Pre {
                let (ev, next) = parse_code_block(html, i);
                if let Some(ev) = ev {
                    out.push(ev);
                    i = next;
                    continue;
                }
            }
            // конец тега: '>' или '/>'
            let mut j = i + 1 + nlen;
            let mut self_closing = false;
            while j < b.len() && b[j] != b'>' {
                if b[j] == b'/' && b.get(j + 1) == Some(&b'>') {
                    self_closing = true;
                    break;
                }
                j += 1;
            }
            if j >= b.len() {
                out.push(Ev::Text(unescape(&html[i..])));
                break;
            }
            let mut attrs = parse_attrs(&html[i + 1 + nlen..j]);
            // Math: <code class="language-math">…</code> схлопывается в одно событие.
            // Содержимое экранировано, поэтому первый же «</code>» — закрывающий
            let math_close = if tag == Tag::Code && attrs.lang.as_deref() == Some("math") {
                html[j + 1..].find("</code>")
            } else {
                None
            };
            if let (false, Some(close)) = (self_closing, math_close) {
                out.push(Ev::Math(unescape(&html[j + 1..j + 1 + close])));
                i = j + 1 + close + "</code>".len();
                continue;
            }
            if tag == Tag::Li && b.get(j + 1) == Some(&b'\n') {
                attrs.block_start = true;
            }
            out.push(Ev::Start(tag, attrs));
            // <br />, <hr />, <img … /> — самозакрытые: пара Start/End сразу
            if self_closing {
                out.push(Ev::End(tag));
            }
            i = j + if self_closing { 2 } else { 1 };
            continue;
        }
        // '<' не начинается тег (не бывает в самопорождённом HTML) — текст
        out.push(Ev::Text("<".to_string()));
        i += 1;
    }
    out
}

/// Разбор <pre><code …>…</code></pre>; возвращает (событие, следующий индекс).
fn parse_code_block(html: &str, start: usize) -> (Option<Ev>, usize) {
    let mut i = start + 4; // после "<pre" ждём '>'
    let Some(gt) = html[i..].find('>') else {
        return (None, start);
    };
    i += gt + 1;
    // ожидаем <code …>
    if !html[i..].starts_with("<code") {
        return (None, start);
    }
    i += 5;
    let Some(gt2) = html[i..].find('>') else {
        return (None, start);
    };
    let attrs = parse_attrs(&html[i..i + gt2]);
    i += gt2 + 1;
    // текст до </code></pre>
    let Some(close) = html[i..].find("</code></pre>") else {
        return (None, start);
    };
    let text = unescape(&html[i..i + close]);
    let next = i + close + "</code></pre>".len();
    (
        Some(Ev::CodeBlock {
            lang: attrs.lang,
            text,
        }),
        next,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(html: &str) -> Vec<String> {
        tokenize(html)
            .into_iter()
            .map(|e| match e {
                Ev::Start(t, _) => format!("S({t:?})"),
                Ev::End(t) => format!("E({t:?})"),
                Ev::Text(s) => format!("T({s})"),
                Ev::CodeBlock { lang, text } => format!("C({lang:?},{text:?})"),
                Ev::Math(s) => format!("M({s})"),
            })
            .collect()
    }

    #[test]
    fn basic_stream() {
        assert_eq!(tags("<p>a &amp; b</p>"), vec!["S(P)", "T(a & b)", "E(P)"]);
        assert_eq!(
            tags("<h1>Заголовок</h1>"),
            vec!["S(H(1))", "T(Заголовок)", "E(H(1))"]
        );
        assert_eq!(
            tags("<a href=\"https://x\">текст</a>"),
            vec!["S(A)", "T(текст)", "E(A)"]
        );
    }

    #[test]
    fn self_closing() {
        assert_eq!(tags("a<br />b"), vec!["T(a)", "S(Br)", "E(Br)", "T(b)"]);
        assert_eq!(tags("<hr />"), vec!["S(Hr)", "E(Hr)"]);
        assert_eq!(
            tags("<img src=\"/i.png\" alt=\"картинка\" />"),
            vec!["S(Img)", "E(Img)"]
        );
    }

    #[test]
    fn code_block_collapse() {
        assert_eq!(
            tags("<pre><code class=\"language-js\">x &lt; y\n</code></pre>"),
            vec!["C(Some(\"js\"),\"x < y\\n\")"]
        );
        assert_eq!(
            tags("<pre><code>plain\n</code></pre>"),
            vec!["C(None,\"plain\\n\")"]
        );
    }

    #[test]
    fn math_events() {
        // инлайн-формула — одно событие, содержимое расэкранировано и дословно
        assert_eq!(
            tags("a<code class=\"language-math\">$a &lt; b$</code>b"),
            vec!["T(a)", "M($a < b$)", "T(b)"]
        );
        // блок формулы — тот же код-блок с языком math, что и забор ```math
        assert_eq!(
            tags("<pre><code class=\"language-math\">x\n</code></pre>"),
            vec!["C(Some(\"math\"),\"x\\n\")"]
        );
        // код-спан с другим языком (парсер такой не порождает) остаётся тегом
        assert_eq!(
            tags("<code class=\"language-x\">y</code>"),
            vec!["S(Code)", "T(y)", "E(Code)"]
        );
    }

    #[test]
    fn attrs() {
        let evs = tokenize("<ol start=\"5\"><td align=\"right\">x</td></ol>");
        match &evs[0] {
            Ev::Start(Tag::Ol, a) => assert_eq!(a.start, Some(5)),
            e => panic!("{e:?}"),
        }
        match &evs[1] {
            Ev::Start(Tag::Td, a) => assert_eq!(a.align.as_deref(), Some("right")),
            e => panic!("{e:?}"),
        }
    }

    /// Значения парсер экранирует тем же esc(), что и текст: без раскрытия
    /// `alt="a &amp; b"` уходил в вывод как есть, а `&amp;` в href ломал OSC 8.
    #[test]
    fn attribute_values_are_unescaped() {
        let evs = tokenize("<img src=\"/i.png\" alt=\"a &amp; b &lt;c&gt;\" />");
        match &evs[0] {
            Ev::Start(Tag::Img, a) => assert_eq!(a.alt.as_deref(), Some("a & b <c>")),
            e => panic!("{e:?}"),
        }
        let evs = tokenize("<a href=\"/x?b=1&amp;c=2\" title=\"t &amp; t\">x</a>");
        match &evs[0] {
            Ev::Start(Tag::A, a) => {
                assert_eq!(a.href.as_deref(), Some("/x?b=1&c=2"));
                assert_eq!(a.title.as_deref(), Some("t & t"));
            }
            e => panic!("{e:?}"),
        }
        // язык берётся из class, раскрытие его не портит
        let evs = tokenize("<code class=\"language-js\">x</code>");
        match &evs[0] {
            Ev::Start(Tag::Code, a) => assert_eq!(a.lang.as_deref(), Some("js")),
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn li_block_start() {
        let evs = tokenize("<ul>\n<li>один</li>\n<li>\n<p>a</p>\n</li>\n</ul>\n");
        let starts: Vec<bool> = evs
            .iter()
            .filter_map(|e| match e {
                Ev::Start(Tag::Li, a) => Some(a.block_start),
                _ => None,
            })
            .collect();
        assert_eq!(
            starts,
            vec![false, true],
            "tight-пункт и пункт, начатый с блока"
        );
    }
}
