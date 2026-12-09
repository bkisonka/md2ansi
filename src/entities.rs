//! HTML-entities: числовые — полная грамматика спеки, именованные —
//! распространённый набор (~230), как в md-editor.js:96–145.
//! Порт дословный: неизвестное имя — не entity (литеральный «&»),
//! числовые вне диапазона/суррогаты/ноль → U+FFFD.

use std::collections::HashMap;
use std::sync::OnceLock;

#[rustfmt::skip]
static NAMED_ENTITIES: &[(&str, &str)] = &[
    ("quot", "\""), ("QUOT", "\""), ("amp", "&"), ("AMP", "&"), ("lt", "<"), ("LT", "<"),
    ("gt", ">"), ("GT", ">"), ("apos", "'"),
    ("nbsp", "\u{00a0}"), ("ensp", "\u{2002}"), ("emsp", "\u{2003}"), ("thinsp", "\u{2009}"),
    ("zwnj", "\u{200c}"), ("zwj", "\u{200d}"),
    ("lrm", "\u{200e}"), ("rlm", "\u{200f}"), ("shy", "\u{00ad}"),
    ("copy", "\u{00a9}"), ("COPY", "\u{00a9}"), ("reg", "\u{00ae}"), ("REG", "\u{00ae}"),
    ("trade", "\u{2122}"), ("TRADE", "\u{2122}"), ("hellip", "\u{2026}"), ("mdash", "\u{2014}"),
    ("ndash", "\u{2013}"), ("horbar", "\u{2015}"),
    ("lsquo", "\u{2018}"), ("rsquo", "\u{2019}"), ("sbquo", "\u{201a}"),
    ("ldquo", "\u{201c}"), ("rdquo", "\u{201d}"), ("bdquo", "\u{201e}"),
    ("lsaquo", "\u{2039}"), ("rsaquo", "\u{203a}"), ("laquo", "\u{00ab}"), ("raquo", "\u{00bb}"),
    ("bull", "\u{2022}"), ("dagger", "\u{2020}"),
    ("Dagger", "\u{2021}"), ("permil", "\u{2030}"), ("prime", "\u{2032}"), ("Prime", "\u{2033}"),
    ("deg", "\u{00b0}"), ("plusmn", "\u{00b1}"),
    ("times", "\u{00d7}"), ("divide", "\u{00f7}"), ("middot", "\u{00b7}"), ("sect", "\u{00a7}"),
    ("para", "\u{00b6}"), ("micro", "\u{00b5}"),
    ("ordf", "\u{00aa}"), ("ordm", "\u{00ba}"), ("sup1", "\u{00b9}"), ("sup2", "\u{00b2}"),
    ("sup3", "\u{00b3}"), ("frasl", "\u{2044}"),
    ("frac12", "\u{00bd}"), ("frac13", "\u{2153}"), ("frac14", "\u{00bc}"), ("frac15", "\u{2155}"),
    ("frac16", "\u{2159}"), ("frac18", "\u{215b}"),
    ("frac23", "\u{2154}"), ("frac25", "\u{2156}"), ("frac34", "\u{00be}"), ("frac35", "\u{2157}"),
    ("frac38", "\u{215c}"), ("frac45", "\u{2158}"),
    ("frac56", "\u{215a}"), ("frac58", "\u{215d}"), ("frac78", "\u{215e}"),
    ("euro", "\u{20ac}"), ("pound", "\u{00a3}"), ("yen", "\u{00a5}"),
    ("cent", "\u{00a2}"), ("curren", "\u{00a4}"), ("colon", ":"), ("dollar", "$"), ("excl", "!"),
    ("quest", "?"), ("num", "#"), ("percnt", "%"),
    ("sol", "/"), ("bsol", "\\"), ("ast", "*"), ("commat", "@"), ("lpar", "("), ("rpar", ")"),
    ("lsqb", "["), ("rsqb", "]"), ("lcub", "{"),
    ("rcub", "}"), ("lowbar", "_"), ("grave", "`"), ("semi", ";"), ("equals", "="), ("plus", "+"),
    ("minus", "\u{2212}"), ("lowast", "\u{2217}"),
    ("ne", "\u{2260}"), ("le", "\u{2264}"), ("ge", "\u{2265}"), ("asymp", "\u{2248}"),
    ("equiv", "\u{2261}"), ("infin", "\u{221e}"), ("sum", "\u{2211}"),
    ("prod", "\u{220f}"), ("radic", "\u{221a}"), ("part", "\u{2202}"), ("int", "\u{222b}"),
    ("nabla", "\u{2207}"), ("forall", "\u{2200}"),
    ("exist", "\u{2203}"), ("nexist", "\u{2204}"), ("empty", "\u{2205}"), ("isin", "\u{2208}"),
    ("notin", "\u{2209}"), ("cap", "\u{2229}"),
    ("cup", "\u{222a}"), ("sub", "\u{2282}"), ("sup", "\u{2283}"), ("sube", "\u{2286}"),
    ("supe", "\u{2287}"), ("oplus", "\u{2295}"),
    ("otimes", "\u{2297}"), ("perp", "\u{22a5}"), ("sdot", "\u{22c5}"), ("lceil", "\u{2308}"),
    ("rceil", "\u{2309}"), ("lfloor", "\u{230a}"),
    ("rfloor", "\u{230b}"), ("lang", "\u{27e8}"), ("rang", "\u{27e9}"), ("ang", "\u{2220}"),
    ("and", "\u{2227}"), ("or", "\u{2228}"), ("not", "\u{00ac}"),
    ("larr", "\u{2190}"), ("rarr", "\u{2192}"), ("uarr", "\u{2191}"), ("darr", "\u{2193}"),
    ("harr", "\u{2194}"), ("crarr", "\u{21b5}"),
    ("lArr", "\u{21d0}"), ("rArr", "\u{21d2}"), ("uArr", "\u{21d1}"), ("dArr", "\u{21d3}"),
    ("hArr", "\u{21d4}"), ("check", "\u{2713}"),
    ("cross", "\u{2717}"), ("spades", "\u{2660}"), ("clubs", "\u{2663}"), ("hearts", "\u{2665}"),
    ("diams", "\u{2666}"), ("loz", "\u{25ca}"),
    ("oline", "\u{203e}"), ("weierp", "\u{2118}"), ("image", "\u{2111}"), ("real", "\u{211c}"),
    ("alpha", "\u{03b1}"),
    ("beta", "\u{03b2}"), ("gamma", "\u{03b3}"), ("delta", "\u{03b4}"), ("epsilon", "\u{03b5}"),
    ("varepsilon", "\u{03f5}"), ("zeta", "\u{03b6}"),
    ("eta", "\u{03b7}"), ("theta", "\u{03b8}"), ("vartheta", "\u{03d1}"), ("iota", "\u{03b9}"),
    ("kappa", "\u{03ba}"), ("lambda", "\u{03bb}"),
    ("mu", "\u{03bc}"), ("nu", "\u{03bd}"), ("xi", "\u{03be}"), ("omicron", "\u{03bf}"),
    ("pi", "\u{03c0}"), ("varpi", "\u{03d6}"), ("rho", "\u{03c1}"),
    ("varrho", "\u{03f1}"), ("sigma", "\u{03c3}"), ("sigmaf", "\u{03c2}"), ("varsigma", "\u{03c2}"),
    ("tau", "\u{03c4}"), ("upsilon", "\u{03c5}"),
    ("phi", "\u{03c6}"), ("varphi", "\u{03d5}"), ("chi", "\u{03c7}"), ("psi", "\u{03c8}"),
    ("omega", "\u{03c9}"), ("Alpha", "\u{0391}"),
    ("Beta", "\u{0392}"), ("Gamma", "\u{0393}"), ("Delta", "\u{0394}"), ("Epsilon", "\u{0395}"),
    ("Zeta", "\u{0396}"), ("Eta", "\u{0397}"),
    ("Theta", "\u{0398}"), ("Iota", "\u{0399}"), ("Kappa", "\u{039a}"), ("Lambda", "\u{039b}"),
    ("Mu", "\u{039c}"), ("Nu", "\u{039d}"),
    ("Xi", "\u{039e}"), ("Omicron", "\u{039f}"), ("Pi", "\u{03a0}"), ("Rho", "\u{03a1}"),
    ("Sigma", "\u{03a3}"), ("Tau", "\u{03a4}"),
    ("Upsilon", "\u{03a5}"), ("Phi", "\u{03a6}"), ("Chi", "\u{03a7}"), ("Psi", "\u{03a8}"),
    ("Omega", "\u{03a9}"),
    ("aacute", "\u{00e1}"), ("Aacute", "\u{00c1}"), ("agrave", "\u{00e0}"), ("Agrave", "\u{00c0}"),
    ("acirc", "\u{00e2}"), ("Acirc", "\u{00c2}"),
    ("atilde", "\u{00e3}"), ("Atilde", "\u{00c3}"), ("auml", "\u{00e4}"), ("Auml", "\u{00c4}"),
    ("aring", "\u{00e5}"), ("Aring", "\u{00c5}"),
    ("aelig", "\u{00e6}"), ("AElig", "\u{00c6}"), ("ccedil", "\u{00e7}"), ("Ccedil", "\u{00c7}"),
    ("eacute", "\u{00e9}"), ("Eacute", "\u{00c9}"),
    ("egrave", "\u{00e8}"), ("Egrave", "\u{00c8}"), ("ecirc", "\u{00ea}"), ("Ecirc", "\u{00ca}"),
    ("euml", "\u{00eb}"), ("Euml", "\u{00cb}"),
    ("iacute", "\u{00ed}"), ("Iacute", "\u{00cd}"), ("igrave", "\u{00ec}"), ("Igrave", "\u{00cc}"),
    ("icirc", "\u{00ee}"), ("Icirc", "\u{00ce}"),
    ("iuml", "\u{00ef}"), ("Iuml", "\u{00cf}"), ("ntilde", "\u{00f1}"), ("Ntilde", "\u{00d1}"),
    ("oacute", "\u{00f3}"), ("Oacute", "\u{00d3}"),
    ("ograve", "\u{00f2}"), ("Ograve", "\u{00d2}"), ("ocirc", "\u{00f4}"), ("Ocirc", "\u{00d4}"),
    ("otilde", "\u{00f5}"), ("Otilde", "\u{00d5}"),
    ("ouml", "\u{00f6}"), ("Ouml", "\u{00d6}"), ("oslash", "\u{00f8}"), ("Oslash", "\u{00d8}"),
    ("uacute", "\u{00fa}"), ("Uacute", "\u{00da}"),
    ("ugrave", "\u{00f9}"), ("Ugrave", "\u{00d9}"), ("ucirc", "\u{00fb}"), ("Ucirc", "\u{00db}"),
    ("uuml", "\u{00fc}"), ("Uuml", "\u{00dc}"),
    ("yacute", "\u{00fd}"), ("Yacute", "\u{00dd}"), ("yuml", "\u{00ff}"), ("szlig", "\u{00df}"),
    // редкие именованные из набора примеров спеки (в т.ч. из двух символов)
    ("Dcaron", "\u{010e}"), ("dcaron", "\u{010f}"), ("HilbertSpace", "\u{210b}"),
    ("DifferentialD", "\u{2146}"),
    ("ClockwiseContourIntegral", "\u{2232}"), ("ngE", "\u{2267}\u{0338}"), ("ngt", "\u{226f}"),
    ("ImaginaryI", "\u{2147}"),
    ("ExponentialE", "\u{2107}"), ("ComplexMultiply", "\u{2102}"), ("ContourIntegral", "\u{222e}"),
    ("NotGreaterEqual", "\u{2271}"),
];

fn named() -> &'static HashMap<&'static str, &'static str> {
    static NAMED: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    NAMED.get_or_init(|| NAMED_ENTITIES.iter().copied().collect())
}

/// Грамматика ENTITY_RE (md-editor.js:146): `&(...)` с якорем в начало `src`.
/// Возвращает (замена, длина совпадения в байтах) или None.
pub fn decode_entity(src: &str) -> Option<(String, usize)> {
    let b = src.as_bytes();
    if b.first() != Some(&b'&') {
        return None;
    }
    if b.get(1) == Some(&b'#') {
        let (radix, digits_from, max_digits) = if matches!(b.get(2), Some(b'x' | b'X')) {
            (16u32, 3usize, 6usize)
        } else {
            (10, 2, 7)
        };
        let mut run = 0;
        while run < max_digits
            && matches!(b.get(digits_from + run), Some(c) if c.is_ascii_hexdigit() && (radix == 16 || c.is_ascii_digit()))
        {
            run += 1;
        }
        if run == 0 || b.get(digits_from + run) != Some(&b';') {
            return None;
        }
        let digits = &src[digits_from..digits_from + run];
        let cp = u32::from_str_radix(digits, radix).unwrap_or(0xFFFD);
        let ch = if cp == 0 || cp > 0x10FFFF || (0xD800..=0xDFFF).contains(&cp) {
            '\u{FFFD}'
        } else {
            char::from_u32(cp).unwrap_or('\u{FFFD}')
        };
        return Some((ch.to_string(), digits_from + run + 1));
    }
    // именованная: [a-zA-Z][a-zA-Z0-9]{0,47}; жадный подбор с откатом —
    // ищем самое длинное имя, за которым идёт «;»
    if matches!(b.get(1), Some(c) if c.is_ascii_alphabetic()) {
        let mut run = 1;
        while run < 48 && matches!(b.get(1 + run), Some(c) if c.is_ascii_alphanumeric()) {
            run += 1;
        }
        // если алфавитно-цифровой путь длиннее 47 — совпадение невозможно
        if (run < 48 || !matches!(b.get(1 + run), Some(c) if c.is_ascii_alphanumeric()))
            && b.get(1 + run) == Some(&b';')
        {
            if let Some(ch) = named().get(&src[1..1 + run]) {
                return Some(((*ch).to_string(), run + 2));
            }
        }
    }
    None
}

/// Замена всех валидных entity в строке (md-editor.js:160–169).
pub fn decode_entities(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'&' {
            // копируем символ целиком (байтовый индекс i на границе символа)
            let ch_len = s[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            out.push_str(&s[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        match decode_entity(&s[i..]) {
            Some((ch, len)) => {
                out.push_str(&ch);
                i += len;
            }
            None => {
                out.push('&');
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_entities() {
        assert_eq!(decode_entity("&#65;x"), Some(("A".into(), 5)));
        assert_eq!(decode_entity("&#x41;"), Some(("A".into(), 6)));
        assert_eq!(decode_entity("&#X41;"), Some(("A".into(), 6)));
        assert_eq!(decode_entity("&#0;"), Some(("\u{FFFD}".into(), 4)));
        assert_eq!(decode_entity("&#xD800;"), Some(("\u{FFFD}".into(), 8)));
        assert_eq!(decode_entity("&#1114112;"), Some(("\u{FFFD}".into(), 10)));
        assert_eq!(decode_entity("&#x1F600;"), Some(("\u{1F600}".into(), 9)));
        // 8 десятичных цифр — слишком много: совпадения нет
        assert_eq!(decode_entity("&#12345678;"), None);
        // 8 hex-цифр — тоже
        assert_eq!(decode_entity("&#x12345678;"), None);
    }

    #[test]
    fn named_entities() {
        assert_eq!(decode_entity("&amp;"), Some(("&".into(), 5)));
        assert_eq!(decode_entity("&ngE;"), Some(("\u{2267}\u{0338}".into(), 5)));
        assert_eq!(decode_entity("&Dcaron;"), Some(("Ď".into(), 8)));
        assert_eq!(decode_entity("&nope;"), None);
        assert_eq!(decode_entity("&amp"), None);
        // длиннее 48 символов — мимо
        assert_eq!(decode_entity(&format!("&{};", "a".repeat(49))), None);
        assert_eq!(
            decode_entity(&format!("&{};", "a".repeat(47))),
            None,
            "неизвестное имя из 47 символов"
        );
    }

    #[test]
    fn decode_all() {
        assert_eq!(
            decode_entities("a &amp; b &lt; c &nope;"),
            "a & b < c &nope;"
        );
        assert_eq!(decode_entities("&#65;&#x42;"), "AB");
        assert_eq!(decode_entities("plain"), "plain");
    }
}
