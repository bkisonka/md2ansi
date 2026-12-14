//! Ширина символов в терминале (wcwidth-lite): ASCII — 1, CJK/эмодзи — 2,
//! объединяющие/невидимые — 0. Таблицы — приближение по практичным блокам;
//! точность важна для выравнивания таблиц и переноса строк.

/// Ширина символа в ячейках терминала.
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x20 || cp == 0x7F {
        return 0; // управляющие — не рисуются
    }
    if cp < 0x7F {
        return 1;
    }
    if is_zero_width(cp) {
        return 0;
    }
    if is_wide(cp) {
        return 2;
    }
    1
}

/// Ширина строки в ячейках терминала.
pub fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Начало строки, вмещающееся в `max` клеток; если пришлось резать —
/// последний видимый символ заменяется на «…». Нулевую ширину дают
/// объединяющие и управляющие символы — они не расходуют лимит.
pub fn fit_to_width(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(s.len());
    let mut w = 0;
    let mut cut = false;
    for ch in s.chars() {
        let cw = char_width(ch);
        if w + cw > max {
            cut = true;
            break;
        }
        out.push(ch);
        w += cw;
    }
    if !cut {
        return out;
    }
    let mut trimmed = String::with_capacity(out.len());
    let mut tw = 0;
    for ch in out.chars() {
        let cw = char_width(ch);
        if tw + cw > max - 1 {
            break;
        }
        trimmed.push(ch);
        tw += cw;
    }
    trimmed.push('…');
    trimmed
}

/// Конец строки, вмещающийся в `max` клеток (для правых частей строк статуса).
pub fn tail_to_width(s: &str, max: usize) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut w = 0;
    for ch in s.chars().rev() {
        let cw = char_width(ch);
        if w + cw > max {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.into_iter().rev().collect()
}

const ZERO_WIDTH: &[(u32, u32)] = &[
    (0x0300, 0x036F), // combining diacritical marks
    (0x0483, 0x0489),
    // ивритские огласовки: точно по kitty — пунктуация (0x5BE, 0x5C0,
    // 0x5C3, 0x5C6) занимает клетку
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DD),
    (0x06DF, 0x06E4),
    (0x06E8, 0x06E8),
    (0x06EC, 0x06ED),
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x07A6, 0x07B0),
    // диакритики kitty для рядов/колонок картинок-заполнителей: нулевая
    // ширина ровно у тех, кого kitty меряет нулём (её таблицы, Unicode 17);
    // диакритики-буквы и несоставные знаки (0x370, 0x6E5, 0x81A…) — клетка
    (0x07EC, 0x07F2),
    // самаритянские объединяющие: точно по kitty — Lm-буквы (0x81A, 0x824,
    // 0x828) и несоставные занимают клетку
    (0x0816, 0x0819),
    (0x081B, 0x0823),
    (0x0825, 0x0827),
    (0x0829, 0x082D),
    (0x0900, 0x0902),
    (0x093A, 0x093A),
    (0x093C, 0x093C),
    (0x0941, 0x0948),
    (0x094D, 0x094D),
    (0x0951, 0x0957),
    (0x0E31, 0x0E31), // тайские гласные/тональные
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0F83, 0x0F84),
    (0x0F87, 0x0F87),
    (0x135E, 0x135F),
    (0x193B, 0x193B),
    (0x1A18, 0x1A18),
    (0x1A76, 0x1A7C),
    // объединяющие extended: точно по kitty — несоставные (0x1ADE..0x1AFF
    // в Unicode 17) занимают клетку
    (0x1AB0, 0x1ADD),
    (0x1AE0, 0x1AEB),
    (0x1B6C, 0x1B6C),
    (0x1B6E, 0x1B73),
    (0x1CD1, 0x1CD2),
    (0x1CDB, 0x1CDC),
    (0x1CE1, 0x1CE1),
    (0x1DC0, 0x1DFF),
    (0x200B, 0x200F), // ZWSP..RLM
    (0x202A, 0x202E), // bidi-управляющие
    (0x2060, 0x2064),
    (0x206A, 0x206F),
    (0x20D0, 0x20F0),
    (0x2CF0, 0x2CF1),
    (0x2DE1, 0x2DFF),
    (0xA670, 0xA670),
    (0xA67D, 0xA67D),
    (0xA6F1, 0xA6F1),
    (0xA8E1, 0xA8F1),
    (0xAAB3, 0xAAB4),
    (0xAAB8, 0xAAB8),
    (0xAABF, 0xAABF),
    (0xFE00, 0xFE0F), // variation selectors
    (0xFE20, 0xFE2F),
    (0xFEFF, 0xFEFF), // BOM
    (0x10A39, 0x10A39),
    (0x1D186, 0x1D18A),
    (0x1D1AB, 0x1D1AD),
    (0x1D243, 0x1D244),
    (0x1F3FB, 0x1F3FF), // модификаторы тона эмодзи: не рисуются сами
];

const WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115F), // Hangul Jamo
    (0x2329, 0x232A),
    (0x2E80, 0x303E), // CJK радикалы и символы
    (0x3041, 0x33FF), // хирагана/катакана/совместимость
    (0x3400, 0x4DBF), // CJK расширение A
    (0x4E00, 0x9FFF), // CJK унифицированные
    (0xA000, 0xA4CF), // ии
    (0xA960, 0xA97F),
    (0xAC00, 0xD7A3), // хангыль слоги
    (0xF900, 0xFAFF), // совместимость CJK
    (0xFE10, 0xFE19),
    (0xFE30, 0xFE6F),
    (0xFF00, 0xFF60), // полноширинные формы
    (0xFFE0, 0xFFE6),
    (0x16FE0, 0x16FE4),
    (0x17000, 0x187F7),
    (0x18800, 0x18CD5),
    (0x1B000, 0x1B2FB),
    (0x1F004, 0x1F004), // эмодзи (широкие)
    (0x1F0CF, 0x1F0CF),
    (0x1F18E, 0x1F18E),
    (0x1F191, 0x1F19A),
    (0x1F200, 0x1F320),
    (0x1F32D, 0x1F335),
    (0x1F337, 0x1F37C),
    (0x1F37E, 0x1F393),
    (0x1F3A0, 0x1F3CA),
    (0x1F3CF, 0x1F3D3),
    (0x1F3E0, 0x1F3F0),
    (0x1F3F4, 0x1F3F4),
    (0x1F3F8, 0x1F43E),
    (0x1F440, 0x1F440),
    (0x1F442, 0x1F4FC),
    (0x1F4FF, 0x1F53D),
    (0x1F54B, 0x1F54E),
    (0x1F550, 0x1F567),
    (0x1F57A, 0x1F57A),
    (0x1F595, 0x1F596),
    (0x1F5A4, 0x1F5A4),
    (0x1F5FB, 0x1F64F),
    (0x1F680, 0x1F6C5),
    (0x1F6CC, 0x1F6CC),
    (0x1F6D0, 0x1F6D2),
    (0x1F6EB, 0x1F6EC),
    (0x1F6F4, 0x1F6FA),
    (0x1F7E0, 0x1F7EB),
    (0x1F90D, 0x1F971),
    (0x1F973, 0x1F976),
    (0x1F97A, 0x1F9A2),
    (0x1F9A5, 0x1F9AA),
    (0x1F9AE, 0x1F9CA),
    (0x1F9CD, 0x1F9FF),
    (0x1FA70, 0x1FA95),
    (0x20000, 0x2FFFD), // CJK расширения B–F
    (0x30000, 0x3FFFD),
];

fn in_ranges(cp: u32, ranges: &[(u32, u32)]) -> bool {
    ranges
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn is_zero_width(cp: u32) -> bool {
    in_ranges(cp, ZERO_WIDTH)
}

fn is_wide(cp: u32) -> bool {
    in_ranges(cp, WIDE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths() {
        assert_eq!(str_width("abc"), 3);
        assert_eq!(str_width("привет"), 6);
        assert_eq!(str_width("мир"), 3);
        assert_eq!(str_width("中文"), 4);
        assert_eq!(str_width("カタカナ"), 8);
        assert_eq!(str_width("😀"), 2);
        assert_eq!(str_width("a\u{0301}"), 1, "объединяющее ударение — нулевое");
        assert_eq!(str_width("\u{200B}"), 0, "ZWSP нулевая");
        assert_eq!(str_width("→"), 1);
        assert_eq!(str_width(""), 0);
    }

    #[test]
    fn fit_and_tail_by_cells() {
        assert_eq!(fit_to_width("привет", 10), "привет", "влезает целиком");
        assert_eq!(fit_to_width("привет", 6), "привет");
        assert_eq!(fit_to_width("привет", 5), "прив…", "режем по клеткам");
        assert_eq!(
            fit_to_width("世界人", 4),
            "世…",
            "широкий символ не разрезается"
        );
        assert_eq!(fit_to_width("世界人", 6), "世界人");
        assert_eq!(
            fit_to_width("世界人", 2),
            "…",
            "один широкий не влезает с многоточием"
        );
        assert_eq!(fit_to_width("abc", 0), "");
        assert_eq!(fit_to_width("", 5), "");
        assert_eq!(tail_to_width("abc.def", 3), "def");
        assert_eq!(tail_to_width("abc.def", 10), "abc.def");
        assert_eq!(tail_to_width("世界人", 4), "界人", "хвост по клеткам");
        assert_eq!(tail_to_width("abc", 0), "");
    }
}

#[cfg(test)]
mod diacritic_width_tests {
    use super::*;

    /// ширина диакритик — как их меряет kitty (её таблицы ширины):
    /// нулевая у годных номеров, кроме U+06DD и U+1CE1 — они не приклеиваются
    /// к заполнителю (не Extend), но kitty рисует их невидимыми; негодные же
    /// диакритики-буквы занимают клетку
    #[test]
    fn diacritics_have_the_width_kitty_gives_them() {
        for n in 1..=crate::render_terminal::DIACRITICS {
            let cp = crate::render_terminal::diacritic(n);
            let w = char_width(cp);
            let expected = if crate::render_terminal::diacritic_joins(n) {
                0
            } else {
                1
            };
            // исключение — не-Extend, но нулевой ширины: 77 = U+06DD, 165 = U+1CE1
            if matches!(n, 77 | 165) {
                assert_eq!(w, 0, "диакритика {n}");
            } else {
                assert_eq!(w, expected, "диакритика {n}");
            }
        }
        // сам заполнитель — одна клетка
        assert_eq!(char_width('\u{10EEEE}'), 1);
    }
}
