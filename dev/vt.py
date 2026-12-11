"""Мини-эмулятор терминала для e2e-скриптов md2ansi.

Восстанавливает ЭКРАН (строки, курсор) из потока байтов, который приложение
пишет в pty. Знает только то, что пишут ncurses (mc) и md2ansi --tui:
позиционирование курсора, SGR, очистка, переводы строки, отложенный перенос
в правом нижнем углу (xterm: xenl), табуляция и широкие символы (CJK, эмодзи
занимают 2 клетки).

Проверять нужно по экрану, а не поиском подстрок в сыром потоке: поток
содержит адресацию курсора и escape-коды, и подстрока находится даже тогда,
когда на экране — мусор (так прежний mc-e2e не заметил «.[1;38;2;…m»).
"""

import os
import re

_WIDTH_RS = os.path.join(os.path.dirname(os.path.abspath(__file__)), os.pardir,
                         "src", "width.rs")


def _ranges(name):
    """Диапазоны кодовых точек из src/width.rs.

    Таблица ширины одна на рендер и на этот эмулятор: отдельный набор
    разъезжался с width.rs (〈, 〉 и U+1FA95 считались в клетку, а рендер ставил
    две) — и сверка экрана в e2e показывала сдвиг, которого нет.
    """
    with open(_WIDTH_RS, encoding="utf-8") as f:
        src = f.read()
    m = re.search(r"const %s: &\[\(u32, u32\)\] = &\[(.*?)\];" % name, src, re.S)
    if not m:
        raise SystemExit("vt.py: в %s не найдена таблица %s" % (_WIDTH_RS, name))
    return [(int(lo, 16), int(hi, 16))
            for lo, hi in re.findall(r"\(0x([0-9A-Fa-f]+), 0x([0-9A-Fa-f]+)\)", m.group(1))]


ZERO_WIDTH = _ranges("ZERO_WIDTH")
WIDE = _ranges("WIDE")


def cell_width(ch):
    """Клетки, которые символ занимает на экране — по таблицам src/width.rs."""
    cp = ord(ch[0]) if ch else 0
    if cp < 0x20 or cp == 0x7F:
        return 0
    if cp < 0x7F:
        return 1
    if any(lo <= cp <= hi for lo, hi in ZERO_WIDTH):
        return 0
    return 2 if any(lo <= cp <= hi for lo, hi in WIDE) else 1


def display_width(s):
    return sum(cell_width(ch) for ch in s)


class VT:
    """Экран терминала: ровно настолько, чтобы прочитать вывод ncurses/mc/md2ansi."""

    def __init__(self, rows, cols):
        self.rows, self.cols = rows, cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.x = self.y = 0
        self.pending = bytearray()
        self.state = "text"
        self.csi = ""
        self.wrap_pending = False  # курсор за последней колонкой, переноса ещё не было

    def scroll(self):
        self.grid.pop(0)
        self.grid.append([" "] * self.cols)

    def put(self, ch):
        w = cell_width(ch)
        if w == 0:
            # нулевая ширина (объединяющие) места не занимает: знак дописывается
            # к предыдущей клетке, а не ложится в следующую и не съедает её
            if self.x > 0:
                self.grid[self.y][self.x - 1] += ch
            return
        if self.x + w > self.cols:  # после последней колонки (или широкому тесно)
            self.x = 0
            self.y += 1
            if self.y >= self.rows:
                self.y = self.rows - 1
                self.scroll()
        self.grid[self.y][self.x] = ch
        if w == 2:
            self.grid[self.y][self.x + 1] = ""  # правая половина широкой клетки
        self.x += w
        self.wrap_pending = self.x >= self.cols
        self.x = min(self.x, self.cols)

    def feed(self, data):
        self.pending.extend(data)
        b = self.pending
        i = 0
        complete = True
        while i < len(b):
            c = b[i]
            if self.state == "text":
                if c == 0x1B:
                    self.state = "esc"
                elif c == 0x0D:
                    self.x = 0
                    self.wrap_pending = False
                elif c in (0x0A, 0x0B, 0x0C):
                    pending = self.wrap_pending
                    self.wrap_pending = False
                    # xenl: LF в правом нижнем углу экран не прокручивает
                    if not (pending and self.y == self.rows - 1):
                        self.y += 1
                        if self.y >= self.rows:
                            self.y = self.rows - 1
                            self.scroll()
                elif c == 0x08:
                    self.x = max(0, self.x - 1)
                    self.wrap_pending = False
                elif c == 0x09:
                    self.x = min(self.cols - 1, (self.x // 8 + 1) * 8)
                    self.wrap_pending = False
                elif c < 0x20 or c == 0x7F:
                    pass  # BEL, SI/SO и прочее — не меняют экран
                elif c < 0x80:
                    self.put(chr(c))
                else:
                    n = 4 if c >= 0xF0 else 3 if c >= 0xE0 else 2 if c >= 0xC0 else 0
                    if n == 0:
                        i += 1
                        continue
                    if i + n > len(b):
                        complete = False
                        break
                    self.put(bytes(b[i:i + n]).decode("utf-8", "replace"))
                    i += n
                    continue
            elif self.state == "esc":
                if c == 0x5B:
                    self.state = "csi"
                    self.csi = ""
                elif c == 0x5D:
                    self.state = "osc"
                elif c in (0x28, 0x29, 0x2A, 0x2B):
                    self.state = "charset"
                else:
                    self.state = "text"
            elif self.state == "charset":
                self.state = "text"
            elif self.state == "osc":
                if c == 0x07 or (c == 0x1B and i + 1 < len(b) and b[i + 1] == 0x5C):
                    self.state = "text"
            elif self.state == "csi":
                if 0x40 <= c <= 0x7E:
                    self.csi_dispatch(self.csi, chr(c))
                    self.state = "text"
                else:
                    self.csi += chr(c)
            i += 1
        if self.state == "text" and complete:
            self.pending.clear()
        else:
            del self.pending[:i]

    def csi_dispatch(self, params, final):
        self.wrap_pending = False
        nums = [int(p) if p.isdigit() else 0 for p in params.lstrip("?<>=").split(";")]
        n0 = nums[0] if nums else 0
        row = (nums[1] - 1) if len(nums) > 1 and nums[1] else 0
        if final in "Hf":  # CUP (без параметров — home)
            self.y = min(self.rows - 1, (n0 or 1) - 1)
            self.x = min(self.cols - 1, row)
        elif final == "A":
            self.y = max(0, self.y - (n0 or 1))
        elif final == "B":
            self.y = min(self.rows - 1, self.y + (n0 or 1))
        elif final == "C":
            self.x = min(self.cols - 1, self.x + (n0 or 1))
        elif final == "D":
            self.x = max(0, self.x - (n0 or 1))
        elif final == "J" and n0 == 2:
            self.grid = [[" "] * self.cols for _ in range(self.rows)]
        elif final == "K":
            rng = range(self.x, self.cols) if n0 == 0 else range(0, self.x + 1)
            for x in rng:
                self.grid[self.y][x] = " "
        # SGR, режимы и прочее на текст экрана не влияют

    def row(self, y):
        """Строка экрана как есть: с широкими символами и без хвостовых пробелов."""
        return "".join(self.grid[y]).rstrip()

    def cells(self, y, start, width):
        """Клетки [start, start+width) строки: широкие символы занимают 2 клетки."""
        return "".join(self.grid[y][start:start + width]).rstrip()

    def text(self):
        return "\n".join(self.row(y) for y in range(self.rows))
