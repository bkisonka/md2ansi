#!/usr/bin/env python3
"""Генерирует src/unipunct.rs — таблицу диапазонов Unicode-категорий P* и S*
для правил фланкинга акцентов (аналог \\p{P}\\p{S} из md-editor.js:86).
Запуск: python3 dev/gen_unipunct.py  (результат печатается в stdout > src/unipunct.rs)
"""
import unicodedata
import sys

CATS = {"Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po", "Sm", "Sc", "Sk", "So"}

ranges = []
start = None
prev = None
for cp in range(0x110000):
    if 0xD800 <= cp <= 0xDFFF:
        continue
    ch = chr(cp)
    if unicodedata.category(ch) in CATS:
        if start is None:
            start = cp
        prev = cp
    else:
        if start is not None:
            ranges.append((start, prev))
            start = None
if start is not None:
    ranges.append((start, prev))

out = []
out.append("//! СГЕНЕРИРОВАНО dev/gen_unipunct.py — не править руками.")
out.append("//! Диапазоны кодовых точек Unicode-категорий P* и S* (Pc Pd Ps Pe Pi Pf Po")
out.append("//! Sm Sc Sk So) — эквивалент класса [\\\\p{P}\\\\p{S}] из md-editor.js:86.")
out.append("//! Проверено на Unicode %s." % unicodedata.unidata_version)
out.append("")
out.append("pub static UNI_PUNCT_RANGES: [(u32, u32); %d] = [" % len(ranges))
for a, b in ranges:
    out.append("    (0x%04X, 0x%04X)," % (a, b))
out.append("];")
out.append("")
out.append("/// ASCII-пунктуация из того же класса (перечислена явно, как в JS).")
out.append("#[inline]")
out.append("pub fn is_ascii_punct(c: char) -> bool {")
out.append("    matches!(")
out.append("        c,")
out.append("        '!' | '\"' | '#' | '$' | '%' | '&' | '\\'' | '(' | ')' | '*' | '+' | ',' | '-'")
out.append("            | '.' | '/' | ':' | ';' | '<' | '=' | '>' | '?' | '@' | '[' | '\\\\' | ']'")
out.append("            | '^' | '_' | '`' | '{' | '|' | '}' | '~'")
out.append("    )")
out.append("}")
out.append("")
out.append("/// Пунктуация/символы по правилам фланкинга 0.31.2: ASCII-набор + категории P/S.")
out.append("pub fn is_uni_punct(c: char) -> bool {")
out.append("    if is_ascii_punct(c) {")
out.append("        return true;")
out.append("    }")
out.append("    let cp = c as u32;")
out.append("    UNI_PUNCT_RANGES")
out.append("        .binary_search_by(|&(lo, hi)| {")
out.append("            if cp < lo {")
out.append("                std::cmp::Ordering::Greater")
out.append("            } else if cp > hi {")
out.append("                std::cmp::Ordering::Less")
out.append("            } else {")
out.append("                std::cmp::Ordering::Equal")
out.append("            }")
out.append("        })")
out.append("        .is_ok()")
out.append("}")
sys.stdout.write("\n".join(out) + "\n")
