"""Сверка таблицы надстрочных и подстрочных знаков с базой Юникода.

Читает ГОТОВЫЙ Rust-код в src/math.rs — letter_script (буквы), script_char и
массивы SUPER_DIGITS / SUB_DIGITS (цифры и знаки) — и проверяет его по
unicodedata, не по памяти и не по виду глифов:

* каждому глифу — имя знака: букве `a` в степени обязан соответствовать
  MODIFIER LETTER SMALL A, а не соседний по виду (ᴸ и ᴹ в редакторе
  неразличимы — так таблица однажды отдала L чужой глиф);
* всякая надстрочная или подстрочная БУКВА Юникода есть в таблице: перечень
  замкнут, «чего в Юникоде нет» видно из его же данных;
* каждый глиф — один знак шириной в клетку (не объединяющий, не широкий).

Запуск из корня репозитория: python3 -I dev/verify_script_glyphs.py [ФАЙЛ]
(по умолчанию src/math.rs).
Выход: 0 — расхождений нет, 1 — есть (список напечатан).
"""
import re
import sys
import unicodedata

DEFAULT_SRC = "src/math.rs"
# заглавные и строчные «буквенные» имена в блоках надстрочных знаков
LETTER_NAME = re.compile(
    r"^(MODIFIER LETTER (SMALL|CAPITAL) [A-Z]|SUPERSCRIPT LATIN SMALL LETTER [A-Z]"
    r"|LATIN SUBSCRIPT SMALL LETTER [A-Z]|GREEK SUBSCRIPT SMALL LETTER [A-Z])$"
)
# ᵠ и ᵩ названы GREEK PHI — один глиф на обе записи буквы φ
SAME_LAST_NAME = {"φ": "PHI", "ϕ": "PHI"}
NUMBERS = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"]


def letter_table(text):
    """Строки вида `'a' => "\\u{1D43}"` и `'ε' | 'ϵ' => "\\u{1D4B}"`:
    (надстрочные, подстрочные) как списки (буквы, кодовая точка)."""
    a = text.index("fn letter_script(c: char, sup: bool)")
    sup_body, sub_body = text[a:text.index("#[cfg(test)]", a)].split("} else {", 1)
    arm = re.compile(r"""^\s+((?:'[^']+'\s*(?:\|\s*)?)+)=> ".u\{([0-9A-F]+)\}""", re.M)
    rows = lambda body: [(re.findall(r"'([^']+)'", bases), int(cp, 16)) for bases, cp in arm.findall(body)]  # noqa: E731
    return rows(sup_body), rows(sub_body)


def letter_problems(base, cp, sup):
    """Имя глифа против имени буквы; пустой список — порядок."""
    name = unicodedata.name(chr(cp), "?")
    b = base.upper()  # имена знаков в Юникоде — заглавными
    if base.isascii():
        if sup and base.isupper():
            want = ["MODIFIER LETTER CAPITAL " + b]
        elif sup:
            want = ["MODIFIER LETTER SMALL " + b, "SUPERSCRIPT LATIN SMALL LETTER " + b]
        else:
            want = ["LATIN SUBSCRIPT SMALL LETTER " + b]
    elif base in "εϵ" and sup:
        # надстрочного ε в Юникоде нет: ᵋ MODIFIER LETTER SMALL OPEN E — ближайший
        want = ["OPEN E"]
    else:
        want = [SAME_LAST_NAME.get(base) or unicodedata.name(base).split()[-1]]
    return [] if any(name.endswith(w) for w in want) else [
        "%s U+%04X %s — не %s" % (base, cp, name, " | ".join(want))]


def width_problems(base, cp):
    g = chr(cp)
    wide = len(g) != 1 or unicodedata.combining(g) != 0 or unicodedata.east_asian_width(g) not in ("N", "A")
    return ["%s U+%04X %s — не одна клетка" % (base, cp, unicodedata.name(g))] if wide else []


def sign_problems(text):
    """Цифры и знаки: имена по порядку и весь блок U+2070–209F (+ ¹²³) в деле."""
    problems = []
    used = set()
    for kind, row in re.findall(r"const (SUPER|SUB)_DIGITS: \[&str; 10\] = \[([^\]]+)\]", text):
        for d, g in zip(range(10), re.findall(r'"([^"])"', row)):
            used.add(ord(g))
            want = ("SUPERSCRIPT " if kind == "SUPER" else "SUBSCRIPT ") + NUMBERS[d]
            if unicodedata.name(g) != want:
                problems.append("%r — %s, а не %s" % (g, unicodedata.name(g), want))
    used.update(int(cp, 16) for cp in re.findall(r".u\{([0-9A-F]{4})\}", text))
    used.update(ord(g) for g in re.findall(r'"([\u00B9\u00B2\u00B3\u2070-\u209F])"', text))
    for cp in [0xB9, 0xB2, 0xB3] + list(range(0x2070, 0x209F)):
        try:
            name = unicodedata.name(chr(cp))
        except ValueError:
            continue
        if name.startswith(("SUPERSCRIPT", "SUBSCRIPT")) and cp not in used:
            problems.append("U+%04X %s есть в Юникоде, в таблице его нет" % (cp, name))
    return problems


def main():
    text = open(sys.argv[1] if len(sys.argv) > 1 else DEFAULT_SRC, encoding="utf-8").read()
    sup, sub = letter_table(text)
    problems = []
    for rows, is_sup in ((sup, True), (sub, False)):
        for bases, cp in rows:
            for base in bases:
                problems += letter_problems(base, cp, is_sup)
            problems += width_problems(bases, cp)
    # обратная проверка: всякая такая БУКВА Юникода — в таблице
    have = {cp for _, cp in sup} | {cp for _, cp in sub}
    for cp in range(0x80, 0x110000):
        try:
            name = unicodedata.name(chr(cp))
        except ValueError:
            continue
        if LETTER_NAME.match(name) and cp not in have:
            problems.append("U+%04X %s есть в Юникоде, в таблице его нет" % (cp, name))
    problems += sign_problems(text)

    print("Unicode %s: надстрочных букв %d, подстрочных %d" % (unicodedata.unidata_version, len(sup), len(sub)))
    if problems:
        print("расхождения с Юникодом:")
        for p in problems:
            print("   ", p)
        return 1
    print("расхождений с Юникодом нет")
    return 0


if __name__ == "__main__":
    sys.exit(main())
