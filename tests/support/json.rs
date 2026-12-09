//! Мини-парсер JSON для spec-файлов крейта — ethos проекта «без зависимостей».
//!
//! Поддерживает ровно то, что нужно для commonmark-spec.json: массив плоских
//! объектов со строковыми и числовыми полями. Строки — полный набор escape'ей
//! JSON, включая пары суррогатов \uD83D\uDE00 для символов за пределами BMP.

/// Одна запись spec-набора: { n, section, md, html }.
pub struct SpecExample {
    #[allow(dead_code)] // номер примера — для отладки по MD2ANSI_EXAMPLE
    pub n: u32,
    pub section: String,
    pub md: String,
    pub html: String,
}

pub fn parse_examples(src: &str) -> Result<Vec<SpecExample>, String> {
    let mut p = P {
        s: src.as_bytes(),
        i: 0,
    };
    p.ws();
    p.expect(b'[')?;
    let mut out = Vec::new();
    p.ws();
    if p.peek() == Some(b']') {
        p.bump();
        return Ok(out);
    }
    loop {
        p.ws();
        p.expect(b'{')?;
        let mut n = None;
        let mut section = None;
        let mut md = None;
        let mut html = None;
        loop {
            p.ws();
            if p.peek() == Some(b'}') {
                p.bump();
                break;
            }
            p.expect(b'"')?;
            let key = p.string_body()?;
            p.ws();
            p.expect(b':')?;
            p.ws();
            match key.as_str() {
                "n" => n = Some(p.u32_val()?),
                "section" => section = Some(p.string_val()?),
                "md" => md = Some(p.string_val()?),
                "html" => html = Some(p.string_val()?),
                other => return Err(format!("неизвестное поле «{other}»")),
            }
            p.ws();
            match p.peek() {
                Some(b',') => {
                    p.bump();
                }
                Some(b'}') => {
                    p.bump();
                    break;
                }
                _ => return Err(format!("ожидались «,» или «}}» на смещении {}", p.i)),
            }
        }
        let (n, section, md, html) = match (n, section, md, html) {
            (Some(n), Some(section), Some(md), Some(html)) => (n, section, md, html),
            _ => return Err(format!("запись {} с неполными полями", out.len() + 1)),
        };
        out.push(SpecExample {
            n,
            section,
            md,
            html,
        });
        p.ws();
        match p.peek() {
            Some(b',') => {
                p.bump();
            }
            Some(b']') => {
                p.bump();
                return Ok(out);
            }
            _ => return Err(format!("ожидались «,» или «]» на смещении {}", p.i)),
        }
    }
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn bump(&mut self) {
        self.i += 1;
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.bump();
        }
    }
    fn expect(&mut self, b: u8) -> Result<(), String> {
        if self.peek() == Some(b) {
            self.bump();
            Ok(())
        } else {
            Err(format!("ожидался «{}» на смещении {}", b as char, self.i))
        }
    }
    fn u32_val(&mut self) -> Result<u32, String> {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.bump();
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()
            .and_then(|d| d.parse().ok())
            .ok_or_else(|| format!("плохое число на смещении {start}"))
    }
    fn string_val(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        self.string_body()
    }
    /// Тело строки после открывающей кавычки; съедает закрывающую.
    fn string_body(&mut self) -> Result<String, String> {
        let mut out = String::new();
        loop {
            let b = self.peek().ok_or("строка не закрыта")?;
            self.bump();
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let e = self.peek().ok_or("обрыв после «\\\\»")?;
                    self.bump();
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let ch = if (0xD800..0xDC00).contains(&hi) {
                                // пара суррогатов: \uXXXX\uYYYY
                                if self.peek() == Some(b'\\') {
                                    self.bump();
                                    self.expect(b'u')?;
                                    let lo = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&lo) {
                                        let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                                        char::from_u32(cp).unwrap_or('\u{FFFD}')
                                    } else {
                                        '\u{FFFD}'
                                    }
                                } else {
                                    '\u{FFFD}'
                                }
                            } else if (0xDC00..0xE000).contains(&hi) {
                                // одиночный нижний суррогат — String его не переживёт
                                '\u{FFFD}'
                            } else {
                                char::from_u32(hi).unwrap_or('\u{FFFD}')
                            };
                            out.push(ch);
                        }
                        other => return Err(format!("неизвестный escape «\\{}»", other as char)),
                    }
                }
                _ => {
                    // обычный кусок копируем как валидный UTF-8 до кавычки/обратного слэша
                    let start = self.i - 1; // b уже съеден
                    while let Some(nb) = self.peek() {
                        if nb == b'"' || nb == b'\\' {
                            break;
                        }
                        self.bump();
                    }
                    let chunk = std::str::from_utf8(&self.s[start..self.i])
                        .map_err(|_| "невалидный UTF-8 в JSON-строке")?;
                    out.push_str(chunk);
                }
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..4 {
            let b = self.peek().ok_or("обрыв в \\uXXXX")?;
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                b'A'..=b'F' => (b - b'A' + 10) as u32,
                _ => return Err(format!("плохая hex-цифра «{}»", b as char)),
            };
            self.bump();
            v = v * 16 + d;
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escaped_strings_and_surrogates() {
        let v = parse_examples(
            r#"[{"n":1,"section":"a\u00bb","md":"x\t\"y\\z\u00e9\uD83D\uDE00","html":"&amp;"}]"#,
        )
        .unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].section, "a\u{bb}");
        assert_eq!(v[0].md, "x\t\"y\\z\u{e9}\u{1F600}");
        assert_eq!(v[0].html, "&amp;");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_examples("[{").is_err());
        assert!(parse_examples("[{\"x\":1}]").is_err());
    }
}
