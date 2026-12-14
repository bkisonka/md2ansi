#!/usr/bin/env python3
"""E2E-проверка --tui: mc-подобный прогон в pty.

Прогоны 1–6 — по подстрокам потока: старт (две панели + статус), набор
текста с живым превью, стрелки, Ctrl+S с записью на диск, двойной Ctrl+Q
с предупреждением, Ctrl+O, режимы правки/просмотра.

Прогоны 7–15 — по ЭКРАНУ (dev/vt.py восстанавливает строки и курсор):
Esc и пакеты клавиш, изменение размера окна, строка статуса ровно в
ширину терминала, курсор в клетках (табы, широкие символы), файлы с CRLF,
нарисованные формулы в живом превью, перенос строк в панели правки,
мышь (клик и колесо; отчёты терминала в форматах SGR и X10; --no-mouse).
нарисованные диаграммы mermaid в живом превью (--mermaid=source),
поиск по F3: поле в строке статуса, прыжки по совпадениям с заворотом.
По подстрокам этого не проверить: кадр — это адресация курсора и текст.

Запуск: python3 -I dev/tui-e2e.py
        (тестирует установленный бинарник; MD2ANSI_BIN — свежая сборка)
"""
import os
import pty
import re
import shutil
import tempfile
import signal
import struct
import sys
import termios
import time
import fcntl
import select

# -I не добавляет каталог скрипта в sys.path — добавляем сами (это код репозитория)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vt import VT, display_width  # noqa: E402

# корень создаётся на прогон (tempfile): фиксированный /tmp-каталог
# удалял чужие данные и ломал параллельные прогоны
HOME_TEST = os.path.join(tempfile.gettempdir(), "md2ansi-tui-test")
FRAME_START = b"\x1b[?25l\x1b[H"   # начало кадра md2ansi: спрятать курсор, домой
# тестируется установленный бинарник; MD2ANSI_BIN — свежая сборка до установки
# путь абсолютный: прогон с относительным путём запускает бинарник из другого cwd
BIN = os.path.abspath(os.environ.get("MD2ANSI_BIN") or os.path.expanduser("~/.local/bin/md2ansi"))


def spawn(path):
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.environ["COLUMNS"] = "120"
        os.environ["LINES"] = "30"
        os.environ["MD2ANSI_TUI_TRACE"] = "1"
        argv = [BIN, "--tui"] + ([path] if path else [])
        os.execvp(BIN, argv)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))
    return pid, fd


def make_pump(fd, buf):
    def pump(seconds):
        end = time.time() + seconds
        while time.time() < end:
            r, _, _ = select.select([fd], [], [], 0.05)
            if r:
                try:
                    d = os.read(fd, 65536)
                except OSError:
                    return False
                if not d:
                    return False
                buf.extend(d)
        return True

    return pump


def key(fd, buf, seq, pause=0.35):
    # во время паузы ОБЯЗАТЕЛЬНО читаем pty (иначе переполняется буфер вывода,
    # приложение блокируется в отрисовке) — и слитое дописываем в общий поток
    try:
        os.write(fd, seq)
    except OSError:
        return  # процесс уже вышел (pty закрыт): проверки по кадрам провалятся сами
    end = time.time() + pause
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                return
            if d:
                buf.extend(d)  # слитое — часть общего потока кадра


class Screen:
    """Сессия --tui в pty заданного размера + восстановленный экран."""

    def __init__(self, path, rows, cols, flags=()):
        self.rows, self.cols = rows, cols
        pid, fd = pty.fork()
        if pid == 0:
            os.environ["TERM"] = "xterm-256color"
            os.execvp(BIN, [BIN, "--tui"] + list(flags) + ([path] if path else []))
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.pid, self.fd = pid, fd
        self.vt = VT(rows, cols)
        self.frames = 0      # сколько кадров приложение нарисовано с момента создания
        self.carry = b""
        self.raw = bytearray()  # весь вывод приложения: режимы терминала в кадр не входят

    def pump(self, seconds, quiet=0.0):
        """Читать pty до `seconds` секунд; при quiet>0 — раньше, если настала
        такая тишина. Во время пауз читать ОБЯЗАТЕЛЬНО: иначе буфер pty
        переполняется и приложение блокируется в write()."""
        end = time.time() + seconds
        last = time.time()
        while time.time() < end:
            r, _, _ = select.select([self.fd], [], [], 0.05)
            if r:
                try:
                    d = os.read(self.fd, 65536)
                except OSError:
                    return
                if not d:
                    return
                self.raw.extend(d)
                # начало кадра может разрезаться между чтениями — считаем с перекрытием
                joined = self.carry + d
                self.frames += joined.count(FRAME_START)
                self.carry = joined[-(len(FRAME_START) - 1):]
                self.vt.feed(d)
                last = time.time()
            elif quiet and time.time() - last >= quiet:
                return

    def send(self, seq, pause=0.4):
        """Нажать клавишу и дать приложению время ответить. Если процесс уже
        вышел, запись в pty падает с EIO — дальнейшие проверки этого прогона
        провалятся сами, аварийно обрывать весь скрипт не нужно."""
        try:
            os.write(self.fd, seq)
        except OSError:
            return
        self.pump(pause)

    def resize(self, rows, cols):
        """Изменить окно: SIGWINCH → приложение перерисовывает кадр целиком,
        так что экран заводим заново под новый размер."""
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.rows, self.cols = rows, cols
        self.vt = VT(rows, cols)

    def row(self, y):
        return self.vt.row(y)

    def editor(self, y):
        """Левая панель строки экрана (до разделителя), без хвостовых пробелов."""
        return self.vt.cells(y, 0, (self.cols - 1) // 2)

    def alive(self):
        try:
            done, _ = os.waitpid(self.pid, os.WNOHANG)
            return done == 0
        except ChildProcessError:
            return False

    def kill(self):
        if self.alive():
            try:
                os.kill(self.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            os.waitpid(self.pid, 0)
        except ChildProcessError:
            pass
        try:
            os.close(self.fd)
        except OSError:
            pass


def fresh_dir():
    shutil.rmtree(HOME_TEST, ignore_errors=True)
    os.makedirs(HOME_TEST)


def open_screen(name, rows=24, cols=80, flags=()):
    s = Screen(HOME_TEST + "/" + name if name else None, rows, cols, flags)
    s.pump(2.0, 0.3)
    return s


def esc_run(results):
    """Седьмой прогон: Esc и пакеты клавиш. Одиночный Esc ничего не значит
    (выход — Ctrl+Q), но не должен ни съедать следующую клавишу, ни попадать
    в текст; правка в одном пакете с Esc должна попасть на экран сразу.
    Курсор: строка 1, за гуттером «1 » → экранная колонка 3 (с нуля: 2)."""
    fresh_dir()
    path = HOME_TEST + "/esc.md"
    original = "# Esc\n\nстрока два\n\nстрока четыре\n"
    open(path, "w").write(original)
    s = open_screen("esc.md")
    results["Esc: старт — курсор в первой строке за гуттером"] = (s.vt.x, s.vt.y) == (2, 0)

    mark = s.frames
    s.send(b"x\x1b", 0.6)                     # правка + Esc одним пакетом
    results["Esc: правка одним пакетом с Esc — кадр нарисован сразу"] = (
        s.frames > mark and s.editor(0) == "1 x# Esc"
    )

    s.send(b"\x1b", 0.3)                       # одиночный Esc: таймаут (40 мс) истёк
    s.send(b"\x1bOB", 0.4)                     # стрелка вниз — на пустую строку 2
    results["Esc: после одиночного Esc стрелка двигает курсор"] = (s.vt.x, s.vt.y) == (2, 1)

    for _ in range(3):                         # стрелка разрезана на два чтения
        os.write(s.fd, b"\x1b")
        os.write(s.fd, b"[B")
        s.pump(0.3)
    results["Esc: стрелка, разрезанная на части, — три шага вниз, без мусора"] = (
        s.vt.y == 4 and "OB" not in s.vt.text() and "[B" not in s.vt.text()
    )

    s.send(b"\x1bOF", 0.4)                     # End: за «строка четыре»
    s.send(b"\x1b", 0.3)                       # одиночный Esc
    s.send(b"Q", 0.4)                          # буква после него — набирается
    results["Esc: после одиночного Esc буква набирается"] = (
        s.editor(4) == "5 строка четыреQ" and (s.vt.x, s.vt.y) == (16, 4)
    )

    s.send(b"\x1b", 0.3)
    s.send(b"\x1b[15~", 0.6)                   # F5 → просмотр
    view = "view" in s.row(23) and s.editor(0) != "1 x# Esc"
    s.send(b"\x1b[15~", 0.6)                   # F5 → правка
    results["Esc: после одиночного Esc F5 переключает режим"] = (
        view and "EDIT" in s.row(23) and s.editor(0) == "1 x# Esc"
    )

    s.send(b"\x13", 0.8)                       # Ctrl+S
    s.kill()
    expected = original.replace("# Esc", "x# Esc").replace("строка четыре", "строка четыреQ")
    results["Esc: на диске ровно исходный текст с двумя правками"] = (
        open(path, "rb").read() == expected.encode()
    )


def resize_run(results):
    """Восьмой прогон: изменение окна и строка статуса. Перерисовка — по
    SIGWINCH, без клавиши. Строка статуса — ровно cols клеток: хвост, который
    не влез, терминал перенёс бы на новую строку и прокрутил экран."""
    fresh_dir()
    open(HOME_TEST + "/doc.md", "w").write("# Заголовок\n\nпервая строка\n")
    open(HOME_TEST + "/other.md", "w").write("# Другой\n\nтекст\n")
    s = open_screen("doc.md")
    editor_w = (100 - 1) // 2

    mark = s.frames
    s.resize(30, 100)
    s.pump(2.0, 0.3)                           # ни одной клавиши не нажимаем
    results["resize: окно изменилось — кадр без нажатия клавиши"] = s.frames > mark
    results["resize: разделитель панелей пересчитан (100 колонок)"] = (
        s.vt.grid[0][editor_w] == "│" and s.editor(0) == "1 # Заголовок"
    )

    s.resize(24, 50)
    s.pump(2.0, 0.3)
    s.send(b"x", 0.4)                          # правка → буфер грязный
    # строка режима не влезает: слева имя и позиция курсора, правее — что влезло
    results["статус: узкий терминал — строка режима с имени и позиции курсора"] = (
        s.row(23).startswith(" doc.md 1:2 ●") and display_width(s.row(23)) == 50
    )
    s.send(b"\x0f", 0.6)                       # Ctrl+O — диалог
    s.send(b"\x1bOB", 0.4)                     # «..» → файл каталога (любой: буфер грязный)
    s.send(b"\r", 0.8)                         # Enter → длинное предупреждение
    last = s.row(23)
    results["статус: длинное сообщение обрезано по ширину терминала"] = (
        last.startswith(" unsaved changes") and last.endswith("…")
        and display_width(last) == 50
    )
    # диалог занимает строки 4–21, первая и предпоследняя строки экрана — панели
    results["статус: экран не прокрутился — первая строка на месте"] = (
        s.editor(0) == "1 x# Заголовок" and s.vt.grid[22][(50 - 1) // 2] == "│"
    )

    s.resize(3, 10)                            # меньше минимума (6×20)
    s.pump(1.0)
    results["resize: сжатие до 3×10 — редактор жив"] = s.alive()
    s.resize(24, 80)
    s.pump(2.0, 0.3)
    results["resize: возврат размера — кадр и текст на месте"] = (
        s.editor(0) == "1 x# Заголовок" and s.vt.grid[0][(80 - 1) // 2] == "│"
    )

    s.send(b"\x0f", 0.6)                       # закрыть диалог
    s.send(b"y", 0.5)                          # правка: сообщение статуса сброшено
    # пять подсказок в 80 колонок не влезают целиком: режим — всегда,
    # предупреждение «несохранённых» сменено строкой режима
    results["статус: после правки вместо сообщения — строка режима"] = (
        s.row(23).startswith(" doc.md 1:3 ●")
        and "│ EDIT │" in s.row(23)
        and "unsaved" not in s.row(23)
    )
    s.kill()


def cursor_run(results):
    """Девятый прогон: курсор в КЛЕТКАХ. Таб добивается до стопки, широкие
    символы (эмодзи, CJK) занимают две клетки — иначе курсор встаёт левее
    текста и правка попадает не туда."""
    fresh_dir()
    open(HOME_TEST + "/cells.md", "w").write("a\tb\nмир\n")
    s = open_screen("cells.md")
    results["курсор: таб показан до 4-колоночной стопки"] = s.editor(0) == "1 a   b"
    s.send(b"\x1bOC" * 3, 0.6)                 # вправо за «b»
    results["курсор: за «b» после таба — экранная колонка 8"] = (s.vt.x, s.vt.y) == (7, 0)
    s.send(b"\x1bOB", 0.4)                     # вниз: в «мир» та же колонка 3
    results["курсор: кириллица — клетка на символ"] = (s.vt.x, s.vt.y) == (5, 1)
    s.send("🙂".encode(), 0.4)
    results["курсор: эмодзи сдвинул курсор на 2 клетки"] = (s.vt.x, s.vt.y) == (7, 1)
    s.send("мир".encode(), 0.4)
    s.send("世界".encode(), 0.4)
    results["курсор: CJK — по 2 клетки на иероглиф"] = (s.vt.x, s.vt.y) == (14, 1)
    results["курсор: широкие символы показаны в панели"] = s.editor(1) == "2 мир🙂мир世界"
    s.kill()


def crlf_run(results):
    """Десятый прогон: файл с CRLF. «\r» не должен ни показываться в панели
    обозначением управляющего символа, ни добавлять строку — и концовки
    строк сохраняются при записи."""
    fresh_dir()
    path = HOME_TEST + "/crlf.md"
    open(path, "wb").write("# CRLF\r\n\r\nстрока два\r\n".encode())
    s = open_screen("crlf.md")
    results["CRLF: строки на своих местах, без «^M»"] = (
        s.editor(0) == "1 # CRLF" and s.editor(1) == "2"
        and s.editor(2) == "3 строка два" and "^M" not in s.vt.text()
    )
    s.send(b"\x1bOB" * 2, 0.5)                 # на «строка два»
    s.send(b"\x1bOF", 0.4)                     # в конец
    s.send(b"x", 0.4)
    s.send(b"\x13", 0.8)                       # Ctrl+S
    s.kill()
    results["CRLF: записан с теми же концовками строк"] = (
        open(path, "rb").read() == "# CRLF\r\n\r\nстрока дваx\r\n".encode()
    )


def math_run(results):
    """Одиннадцатый прогон: формулы в живом превью. Инлайн-формула нарисована
    в строке абзаца (степени и индексы — знаками Unicode) и переносится по
    своим пробелам, как любой текст. Блок $$ — картинка: у дроби числитель
    над чертой, знаменатель под ней, целиком по центру панели. Непарный `$`
    считает линтер, и закрывающий доллар, допечатанный вживую, находку
    снимает — формула закрывается и тут же рисуется. Счётчик виден в строке
    режима — она приходит на место стартовой подсказки после первой правки."""
    fresh_dir()
    open(HOME_TEST + "/math.md", "w").write(
        "Дискриминант и корни уравнения $ax^2 + bx + c = 0$ далее\n"
        "$$\n\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n$$\n"
        "оборванная формула $x\n")
    s = open_screen("math.md")
    split = (s.cols - 1) // 2 + 1          # правая панель — за разделителем

    def preview(y):
        return s.vt.cells(y, split, s.cols)

    # превью сверху вниз: абзац в две строки, пустая, картинка дроби в четырёх
    # строках, пустая, абзац
    rows = [preview(y) for y in range(s.rows)]
    status = s.rows - 1
    results["формулы: инлайн-формула нарисована в строке абзаца"] = (
        rows[0].startswith("Дискриминант и корни уравнения ax² + bx")
        and rows[1] == "+ c = 0 далее"
        and "$" not in rows[0] + rows[1]
    )
    picture = [r.strip() for r in rows[3:7]]
    # колонка, где в строке картинки начинается текст; нет — −1, проверка падает
    col = lambda y, needle: rows[y].find(needle)  # noqa: E731
    lead = col(5, "─")
    results["формулы: блок $$ — дробь с чертой, по центру панели"] = (
        picture == ["────────", "−b ± ╲╱b² − 4ac", "─" * 17, "2a"]
        and lead > 0
        # числитель над чертой, черта корня — над подкоренным выражением,
        # знаменатель под чертой: все на местах
        and col(4, "−b") == lead + 1
        and col(3, "─") == lead + 8
        and col(4, "╲╱") + 2 == lead + 8
        and col(6, "2a") == lead + 7
        and "$$" not in "\n".join(rows)
    )
    # в конец последней строки с текстом; формула остаётся оборванной. Down идёт
    # по ЭКРАННЫМ строкам (строки документа переносятся в панели правки),
    # поэтому идём до упора — в хвостовую пустую строку — и на экранную вверх
    s.send(b"\x1bOB" * 12, 0.8)
    s.send(b"\x1bOA", 0.4)
    s.send(b"\x1bOF", 0.4)
    s.send(b"y", 0.5)
    results["формулы: непарный `$` — в счётчике линтера"] = (
        "issues: 1" in s.row(status) and preview(8) == "оборванная формула $xy"
    )
    s.send(b"$", 0.5)
    results["формулы: закрытая вживую формула снята линтером и нарисована"] = (
        "issues" not in s.row(status) and preview(8) == "оборванная формула xy"
    )
    if not all(res for name, res in results.items() if name.startswith("формулы:")):
        print("--- формулы: превью и статус (в конце прогона) ---")
        for y in range(10):
            print(repr(preview(y)))
        print(repr(s.row(status)))
    s.kill()


def bracket_run(results):
    """Тринадцатый прогон: запись LaTeX и флаги формул в живом превью.
    `\\(...\\)` нарисована в строке абзаца, блок `\\[ … \\]` — картинкой;
    пробелы внутри выключной пары — в абзаце строкой, на своей строке
    картинкой, одинаково для скобок и долларов.
    С `--ascii-indices` степени и индексы записью `^` и `_`, с
    `--math=source` превью показывает исходник: раньше TUI оба флага молча
    игнорировал."""
    fresh_dir()
    open(HOME_TEST + "/latex.md", "w").write(
        "Площадь \\(S = \\pi r^2\\) и корни \\(x_1 + x_2\\)\n"
        "\n"
        "\\[\n\\frac{a + b}{c}\n\\]\n")
    open(HOME_TEST + "/spaced.md", "w").write(
        "Энергия \\[ E = mc^2 \\], скорость $$ v = gt $$.\n"
        "\n"
        "\\[ \\frac{a + b}{c} \\]\n")
    # пара $$ пересекает строки абзаца: одинокая $$ закрывает её, а не
    # открывает новый блок — раньше здесь были warn и error линтера
    open(HOME_TEST + "/multiline.md", "w").write(
        "До.\n$$\\frac{a + b}{c}\n$$\nПосле.\n")
    split = (80 - 1) // 2 + 1          # правая панель — за разделителем

    def rows_of(name="latex.md", flags=()):
        s = open_screen(name, flags=flags)
        rows = [s.vt.cells(y, split, s.cols) for y in range(s.rows)]
        s.kill()
        return rows

    rows = rows_of()
    results["запись LaTeX: \\(…\\) нарисована в строке абзаца"] = (
        rows[0].strip() == "Площадь S = πr² и корни x₁ + x₂"
    )
    # колонка, где в строке картинки начинается текст; нет — −1, проверка падает
    col = lambda y, needle: rows[y].find(needle)  # noqa: E731
    rule = col(3, "─")
    results["запись LaTeX: блок \\[ … \\] — дробь с чертой, по центру панели"] = (
        rows[2].strip() == "a + b" and rows[3].strip() == "───────"
        and rows[4].strip() == "c" and rule > 0
        and col(2, "a + b") == rule + 1 and col(4, "c") == rule + 3
        and "\\[" not in "\n".join(rows)
    )
    rows = rows_of(flags=["--ascii-indices"])
    results["--ascii-indices в превью: степени и индексы записью"] = (
        rows[0].strip() == "Площадь S = πr^2 и корни x_1 + x_2"
    )
    rows = rows_of(flags=["--math=source"])
    results["--math=source в превью: исходник LaTeX как есть"] = (
        rows[0].startswith("Площадь \\(S = \\pi r^2\\)")
    )

    # пробелы внутри выключных пар: в абзаце с текстом — строкой, на своей
    # строке — картинкой; одинаково для скобок и для долларов
    rows = rows_of("spaced.md")
    results["выключная пара с пробелами в абзаце: строкой — и \\[…\\], и $$…$$"] = (
        rows[0].strip() == "Энергия E = mc², скорость v = gt."
    )
    results["выключная пара с пробелами на своей строке: картинка"] = (
        rows[2].strip() == "a + b" and rows[3].strip() == "───────"
        and rows[4].strip() == "c" and "\\[" not in "\n".join(rows)
    )
    rows = rows_of("spaced.md", ["--math=source"])
    results["--math=source в превью: пара с пробелами — исходник как есть"] = (
        rows[0].startswith("Энергия \\[ E = mc^2 \\]")
    )

    # пара $$ на нескольких строках абзаца: блок, текст до и после — свои
    # абзацы; в строке статуса нет счётчика проблем
    rows = rows_of("multiline.md")
    results["пара $$ на нескольких строках абзаца: блок, абзац разорван"] = (
        rows[0].strip() == "До." and rows[2].strip() == "a + b"
        and rows[3].strip() == "───────" and rows[4].strip() == "c"
        and rows[6].strip() == "После." and "$$" not in "\n".join(rows)
    )


def wrap_run(results):
    """Двенадцатый прогон: перенос строк в панели правки. Строка длиннее панели
    режется по словам по её ширине — без горизонтальной прокрутки; номер стоит
    только на первой экранной строке, стрелки, Home/End и страницы ходят по
    экранным строкам."""
    fresh_dir()
    url = "https://example.com/a-very-long-address-without-spaces-1234567890"
    open(HOME_TEST + "/wrap.md", "w").write(
        "# Длинная строка\n\n" + " ".join(["слово"] * 14) + "\n\n" + url + "\n\nконец\n")
    s = open_screen("wrap.md")                # 80 колонок: панель 39, текст 37
    # строки кадра: 1, 2, абзац в трёх экранных строках (2–4), 4 (5), адрес в
    # двух (6–7), 6 (8), 7 (9)
    six = "слово " * 6
    results["перенос: длинная строка режется по словам по ширине панели"] = (
        s.editor(2) == "3 " + six.rstrip()
        and s.editor(3) == "  " + six.rstrip()
        and s.editor(4) == "  слово слово"
        and s.editor(8) == "6"
        and s.editor(9) == "7 конец"
    )
    results["перенос: слово без пробелов режется по клеткам, без потерь"] = (
        s.editor(6) == "5 " + url[:37] and s.editor(7) == "  " + url[37:]
    )
    s.send(b"\x1bOB" * 2, 0.5)                # вниз: первая экранная строка абзаца
    s.send(b"\x1bOB", 0.4)                    # вторая экранная строка той же строки
    results["перенос: стрелка вниз ходит по экранным строкам"] = (s.vt.x, s.vt.y) == (2, 3)
    s.send(b"\x1bOA", 0.4)
    s.send(b"\x1bOC" * 35, 0.8)               # до последней клетки первой экранной строки
    right_edge = (s.vt.x, s.vt.y) == (37, 2)
    s.send(b"\x1bOC", 0.4)
    results["перенос: вправо за край — в начало следующей экранной строки"] = (
        right_edge and (s.vt.x, s.vt.y) == (2, 3)
    )
    s.send(b"\x1bOF", 0.4)
    at_end = (s.vt.x, s.vt.y) == (37, 3)
    s.send(b"\x1bOH", 0.4)
    results["перенос: End — край экранной строки, Home — её начало"] = (
        at_end and (s.vt.x, s.vt.y) == (2, 3)
    )
    s.send(b"\x1bOF", 0.4)
    s.send("Я".encode(), 0.4)                 # дописать в последнюю клетку ряда
    results["перенос: печать на стыке не теряет курсор"] = (
        s.editor(3).endswith("словоЯ") and (s.vt.x, s.vt.y) == (38, 3)
    )
    # цель — 36-я клетка (курсор был на краю ряда). PageDown доходит до
    # хвостовой пустой строки (файл кончается переводом строки; экранная 10),
    # PageUp — до заголовка: на коротких строках цель правее конца, курсор
    # встаёт в их конец
    s.send(b"\x1b[6~", 0.5)                    # PageDown
    results["перенос: PageDown — по экранным строкам до конца"] = (s.vt.x, s.vt.y) == (2, 10)
    s.send(b"\x1b[5~", 0.5)                    # PageUp: в начало документа
    results["перенос: PageUp — в начало, курсор в панели"] = (s.vt.x, s.vt.y) == (18, 0)
    s.resize(24, 60)                           # панель 29, текст 27
    s.pump(1.0, 0.3)
    results["перенос: после resize строки переложены по новой ширине"] = (
        s.editor(2) == "3 " + ("слово " * 4).rstrip()
        and s.editor(3).startswith("  слово")
        and (s.vt.x, s.vt.y) == (18, 0)
    )
    if not all(res for name, res in results.items() if name.startswith("перенос:")):
        print("--- перенос: панель правки (в конце прогона, 60 колонок) ---")
        for y in range(12):
            print(repr(s.editor(y)))
        print("курсор:", (s.vt.x, s.vt.y))
    s.kill()


def sgr(button, x, y, final=b"M"):
    """Отчёт мыши терминала в формате SGR: кнопка, клетка с 1."""
    return b"\x1b[<%d;%d;%d%s" % (button, x, y, final)


def x10(button, x, y):
    """Отчёт мыши в старом формате: ESC [ M и три знака, каждый на 32 больше."""
    return b"\x1b[M" + bytes((32 + button, 32 + x, 32 + y))


# чем редактор прощается с терминалом: мышь выключена, основной экран, курсор виден
LEAVE = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1049l\x1b[?25h"


def cursor_pos(s):
    """Позиция курсора из строки статуса: (строка, колонка) с 1; None — строки
    позиции нет (там сообщение: подсказка, «правка»)."""
    m = re.search(r" (\d+):(\d+)", s.row(s.rows - 1))
    return (int(m.group(1)), int(m.group(2))) if m else None


def mouse_run(results):
    """Четырнадцатый прогон: мышь. Клик ставит курсор в нажатую клетку панели
    правки, колесо прокручивает панель под указателем: окно панели правки едет
    без курсора, превью перестаёт следовать за ним. Отчёты — настоящие
    последовательности терминала, в обоих форматах. Раскладка (80 колонок):
    панель правки — колонки 1–39, разделитель — 40; при 63 строках (последняя
    пустая — конечный перевод строки) гуттер «NN », текст с 4-й клетки."""
    def doc():
        return "# Мышь\n\n" + "\n".join("- %02d abcdefghij" % i for i in range(1, 61)) + "\n"

    fresh_dir()
    open(HOME_TEST + "/mouse.md", "w").write(doc())
    s = open_screen("mouse.md")
    left = s.editor(0)
    results["мышь: старт включает отчёт мыши (режимы 1000 и 1006)"] = (
        b"\x1b[?1000h" in s.raw and b"\x1b[?1006h" in s.raw)

    # строка 5 «- 03 abcdefghij», клетка 10 — шестой символ текста (перед «b»)
    s.send(sgr(0, 10, 5))
    results["мышь: клик ставит курсор в нажатую клетку"] = (s.vt.x, s.vt.y) == (9, 4)
    s.send("XY".encode())
    results["мышь: печать после клика идёт туда"] = (
        s.editor(4) == " 5 - 03 aXYbcdefghij" and cursor_pos(s) == (5, 9))
    # строка 4 из 15 символов занимает клетки 4–18: правее — её конец
    s.send(sgr(0, 30, 4))
    results["мышь: клик правее конца строки — в её конец"] = (
        (s.vt.x, s.vt.y) == (18, 3) and cursor_pos(s) == (4, 16))
    # гуттер — в начало строки; превью и разделитель курсор не трогают
    s.send(sgr(0, 1, 6))
    at_gutter = (s.vt.x, s.vt.y) == (3, 5)
    s.send(sgr(0, 60, 10) + sgr(0, 40, 10))
    results["мышь: гуттер — в начало строки; превью и разделитель — ничего"] = (
        at_gutter and (s.vt.x, s.vt.y) == (3, 5) and cursor_pos(s) == (6, 1))
    # старый формат (X10): клик работает, а отпускание и прочие кнопки в обоих
    # форматах ничего не вставляют
    s.send(x10(0, 10, 7))
    after_x10 = (s.vt.x, s.vt.y) == (9, 6)
    s.send(x10(3, 10, 7) + sgr(0, 10, 7, b"m") + sgr(2, 10, 7))
    results["мышь: отчёт X10 работает; отпускание и прочие кнопки — ничего"] = (
        after_x10 and (s.vt.x, s.vt.y) == (9, 6)
        and s.editor(5) == " 6 - 04 abcdefghij" and s.editor(6) == " 7 - 05 abcdefghij"
        and cursor_pos(s) == (7, 7))

    # превью: колесо над ним прокручивает его и отрывает от курсора, пока тот
    # на той же строке; сменил строку — снова следует за ним
    s.send(sgr(0, 1, 1))                          # курсор на строку 1
    follow = s.vt.cells(0, 40, 40)
    s.send(sgr(65, 60, 5) * 3)                    # колесо вниз, над превью
    scrolled = s.vt.cells(0, 40, 40)
    stayed = s.editor(0) == left and cursor_pos(s) == (1, 1)
    s.send(b"\x1bOC")                             # вправо: строка та же
    same_row = s.vt.cells(0, 40, 40) == scrolled
    s.send(b"\x1bOB")                             # вниз: строка другая
    follows = s.vt.cells(0, 40, 40) != scrolled
    s.send(b"\x1bOA")                             # вверх: позиция слежения прежняя
    results["мышь: колесо над превью прокручивает превью, панель правки стоит"] = (
        scrolled != follow and stayed)
    results["мышь: превью снова следует за курсором, когда тот сменил строку"] = (
        scrolled != follow and same_row and follows and s.vt.cells(0, 40, 40) == follow)

    # панель правки: колесо едет окном, курсор остаётся в тексте на месте
    s.send(sgr(65, 20, 5))                        # шаг — три экранные строки
    one = s.editor(0) == " 4 - 02 abcdefghij"
    s.send(sgr(65, 20, 5) * 30)                   # до упора: последняя строка — в нижнем ряду
    bottom = s.editor(22) == "63" and s.editor(0) == "41 - 39 abcdefghij"
    s.send(sgr(64, 20, 5) * 40)                   # до упора вверх
    top = s.editor(0) == left
    stayed = cursor_pos(s) == (1, 2)
    s.send(sgr(65, 20, 5) * 2)
    s.send(b"\x1bOC")                             # курсор сдвинулся — окно вернулось к нему
    results["мышь: колесо над панелью правки едет окном, курсор стоит"] = (
        one and bottom and top and stayed)
    results["мышь: окно возвращается к курсору, когда тот сдвинулся"] = s.editor(0) == left

    # правка в прокрученном окне видна: окно вернулось к курсору, буква — при нём
    s.send(sgr(65, 20, 5) * 2)
    s.send(b"Z")
    results["мышь: правка в прокрученном окне возвращает его к курсору"] = (
        s.editor(0) == " 1 # ZМышь" and cursor_pos(s) == (1, 4))

    # диалог Ctrl+O: клик и колесо не действуют
    s.send(b"\x0f")
    opened = "open file" in s.vt.text()
    pos = cursor_pos(s)
    s.send(sgr(0, 20, 12) + sgr(65, 20, 12) + x10(0, 20, 12))
    results["мышь: в диалоге Ctrl+O мышь не действует"] = (
        opened and pos == (1, 4) and "open file" in s.vt.text() and cursor_pos(s) == pos)
    s.send(b"\x0f")

    # просмотр: колесо прокручивает рендер, клик ничего не делает
    s.send(b"\x1b[15~")
    view = s.vt.cells(0, 0, 80)
    s.send(sgr(65, 40, 5) * 2 + sgr(0, 10, 5))
    scrolled_view = s.vt.cells(0, 0, 80) != view
    s.send(b"\x1b[15~")
    results["мышь: в просмотре колесо прокручивает рендер, клик — ничего"] = (
        scrolled_view and "EDIT" in s.row(23) and s.editor(0) == " 1 # ZМышь")

    # выход: отчёт мыши выключается (буфер грязный — Ctrl+Q дважды)
    s.send(b"\x11")
    s.send(b"\x11", 0.8)
    s.pump(0.5)
    results["мышь: на выходе отчёт мыши выключен"] = (
        not s.alive() and bytes(s.raw).endswith(LEAVE))
    s.kill()

    # короткий текст с перенесённой строкой (гуттер «N »): клики по экранным
    # строкам, правее конца ряда, ниже текста; короткий текст колесом не едет
    fresh_dir()
    open(HOME_TEST + "/wrap.md", "w").write(
        "# Заголовок\n\n- " + " ".join(["слово"] * 14) + "\n\nконец\n")
    s = open_screen("wrap.md")
    s.send(sgr(0, 6, 5))                         # третья экранная строка, 4-й символ
    third = (s.vt.x, s.vt.y) == (5, 4)
    s.send(sgr(0, 39, 4))                        # вторая строка, правее конца ряда
    row_end = (s.vt.x, s.vt.y) == (37, 3)
    s.send(b"\x1bOF")                            # End — в ту же клетку
    results["мышь: клик по перенесённой строке — по её экранным строкам"] = (
        third and row_end and (s.vt.x, s.vt.y) == (37, 3))
    s.send(sgr(0, 10, 15))                       # ниже текста — в конец: строка 6, пустая
    results["мышь: клик ниже текста — курсор в конец текста"] = (s.vt.x, s.vt.y) == (2, 7)
    s.send(x10(0, 5, 1) + x10(65, 10, 9))        # X10: клик в начало и колесо вниз
    s.send(b"\x11")
    s.pump(0.5)
    ok = (s.editor(0) == "1 # Заголовок" and not s.alive() and bytes(s.raw).endswith(LEAVE))
    if not ok:
        print("--- X10 отладка: editor0 =", repr(s.editor(0)),
              "| alive =", s.alive(), "| хвост =", bytes(s.raw[-60:]))
    results["мышь: X10 — клик работает, короткий текст колесом не едет"] = ok
    s.kill()

    # --no-mouse: терминал не захватывается, отчёты (если и пришли) не действуют
    fresh_dir()
    open(HOME_TEST + "/mouse.md", "w").write(doc())
    s = open_screen("mouse.md", flags=("--no-mouse",))
    off = b"\x1b[?1000l" in s.raw and b"\x1b[?1000h" not in s.raw
    s.send(sgr(0, 10, 5) + x10(0, 10, 5) + sgr(65, 20, 5))
    s.send(b"\x11")
    s.pump(0.5)
    results["мышь: --no-mouse — отчёт выключен, клики и колесо не действуют"] = (
        off and s.editor(0) == " 1 # Мышь" and s.editor(4) == " 5 - 03 abcdefghij"
        and not s.alive() and bytes(s.raw).endswith(LEAVE))
    s.kill()


def mermaid_run(results):
    """Пятнадцатый прогон: диаграммы mermaid в живом превью. Цветной профиль
    терминала (C256 — harness даёт TERM=xterm-256color) рисует схему точками
    Брайля: рамки узлов, линии и стрелки — точками, подписи узлов и рёбер —
    текстом рядом с точками. Пока в схеме печатается недописанная строка,
    превью показывает исходник — блоком кода, как любой забор; строка
    стёрта — картинка на месте. --mermaid=source и в превью оставляет
    исходник. Тип, который не рисуется, — тоже исходник."""
    fresh_dir()
    open(HOME_TEST + "/mermaid.md", "w").write(
        "# Схема\n\n"
        "```mermaid\n"
        "flowchart TD\n"
        "  A[Alpha] -->|yes| B[Beta]\n"
        "  B -.->|again| A\n"
        "```\n"
    )
    s = open_screen("mermaid.md")
    split = (s.cols - 1) // 2 + 1          # правая панель — за разделителем

    def preview():
        return [s.vt.cells(y, split, s.cols).strip() for y in range(s.rows - 1)]

    # снимок превью на каждый шаг: печатать его в дампе провала можно только
    # ДО s.kill() — после kill() preview() читает мёртвый экран
    snapshots = {}

    def dots(t):
        return sum(1 for ch in t if "\u2800" <= ch <= "\u28ff")

    rows = preview()
    text = "\n".join(rows)
    snapshots["картинка"] = rows
    results["mermaid: блок-схема нарисована в превью"] = (
        dots(text) > 40 and "Alpha" in text and "Beta" in text
    )
    results["mermaid: подписи рёбер — обе в строке картинки"] = (
        any("yes" in r and "again" in r for r in rows)
    )
    results["mermaid: в превью картинка, а не исходник"] = (
        "flowchart" not in text and "-->" not in text and "```" not in text
    )
    # в конец последней строки с текстом схемы (строки 3–5 забора; файл с
    # завершающим переводом строки даёт хвостовую пустую строку 7)
    s.send(b"\x1bOB" * 12, 0.8)            # вниз до упора
    s.send(b"\x1bOA" * 2, 0.4)             # на строку с ребром цикла
    s.send(b"\x1bOF", 0.4)                 # в её конец
    s.send(b"\r", 0.4)                     # новая строка внутри забора
    s.send(b"  A -->", 0.6)                # связь без узла: схема не разобралась
    rows = preview()
    text = "\n".join(rows)
    snapshots["недописанная строка"] = rows
    results["mermaid: недописанная строка схемы — превью показывает исходник"] = (
        "flowchart TD" in text and "┌───────┐" not in text
        and any(r == "A -->" for r in rows)
    )
    s.send(b"\x7f" * 6, 0.6)               # стереть «  A -->»
    s.send(b"\x7f", 0.6)                   # убрать пустую строку
    rows = preview()
    text = "\n".join(rows)
    snapshots["стёртая строка"] = rows
    results["mermaid: стёртая строка — картинка вернулась"] = (
        dots(text) > 40
        and "Alpha" in text
        and "flowchart" not in text
    )
    s.kill()

    # --mermaid=source: и в превью исходник
    s = open_screen("mermaid.md", flags=("--mermaid=source",))
    rows = preview()
    text = "\n".join(rows)
    snapshots["--mermaid=source"] = rows
    results["mermaid: --mermaid=source — в превью исходник"] = (
        "flowchart TD" in text and "A[Alpha] -->|yes| B[Beta]" in text
        and dots(text) == 0
    )
    s.kill()

    # тип, который не рисуется, — исходник; редактор жив. sequenceDiagram
    # давно рисуется, поэтому «не рисуется» проверяем на незнакомом типе —
    # как в non-tty-прогоне
    open(HOME_TEST + "/other.md", "w").write(
        "```mermaid\nunknownDiagram\n  A --> B\n```\n"
    )
    s = open_screen("other.md")
    rows = preview()
    text = "\n".join(rows)
    snapshots["неизвестный тип"] = rows
    results["mermaid: тип, который не рисуется, — исходник в превью"] = (
        "unknownDiagram" in text and "A --> B" in text and s.alive()
    )
    s.kill()

    if not all(res for name, res in results.items() if name.startswith("mermaid:")):
        print("--- mermaid: превью упавших проверок ---")
        for name, res in results.items():
            if name.startswith("mermaid:") and not res:
                print("ПРОВАЛ:", name)
        for label, snap in snapshots.items():
            print(f"--- {label} ---")
            for r in snap:
                print(repr(r))


def search_run(results):
    """Шестнадцатый прогон: поиск по F3. F3 открывает поле в строке статуса,
    счётчик совпадений при наборе; Enter и F3 — к следующему совпадению с
    заворотом к началу; Esc закрывает поле и СБРАСЫВАЕТ запрос с подсветкой,
    курсор остаётся на совпадении. В поле Ctrl+Q закрывает поле, а не
    редактор."""
    fresh_dir()
    open(HOME_TEST + "/find.md", "w").write(
        "первая строка\n"
        "вторая упоминает мир\n"
        "третья строка без него\n"
        "четвёртая: мир снова\n"
    )
    s = open_screen("find.md")
    status = s.rows - 1

    def st():
        return s.row(status).rstrip()

    s.send(b"\x1b[13~", 0.5)          # F3
    results["поиск: F3 открывает поле"] = "find: " in st()
    for c in "мир":
        s.send(c.encode(), 0.3)
    results["поиск: счётчик совпадений при наборе"] = "matches: 2" in st()
    s.send(b"\r", 0.5)
    results["поиск: Enter — к первому совпадению"] = "match 1 of 2" in st()
    s.send(b"\r", 0.5)
    results["поиск: Enter ещё раз — ко второму"] = "match 2 of 2" in st()
    s.send(b"\r", 0.5)
    results["поиск: заворот к первому"] = "match 1 of 2" in st()
    # заворот привёл к первому совпадению: «вторая упоминает мир» — «м» в 18-й
    s.send(b"\x1b", 0.5)              # Esc
    bar = st()
    results["поиск: Esc закрывает поле, курсор на совпадении"] = (
        "поиск: " not in bar and "2:18" in bar
    )
    s.send(b"x", 0.4)                 # правка после закрытия — обычная
    results["поиск: после Esc правка обычная"] = "2:19" in st() and "●" in st()
    s.send(b"\x7f", 0.4)              # убрать x
    # Esc сбрасывает запрос: открывшееся поле пустое
    s.send(b"\x1b[13~", 0.4)
    results["поиск: Esc сбрасывает запрос"] = (
        "find: ▌" in st() and "мир▌" not in st()
    )
    for c in "мир":
        s.send(c.encode(), 0.3)
    s.send(b"\r", 0.5)                # Enter — от курсора к следующему: 4:12
    results["поиск: Enter после нового поиска — ко второму"] = (
        "match 2 of 2" in st()
    )
    s.send(b"\x7f" * 3, 0.4)          # стереть запрос
    s.send("нет".encode(), 0.4)
    s.send(b"\r", 0.4)
    results["поиск: без совпадений поле живо"] = "no matches" in st()
    s.send(b"\x1b", 0.4)
    s.send(b"\x1b[13~", 0.4)          # поле снова
    s.send(b"\x11", 0.4)              # Ctrl+Q в поле
    results["поиск: Ctrl+Q в поле закрывает поле, не редактор"] = (
        "поиск: " not in st() and s.alive()
    )
    if not all(res for name, res in results.items() if name.startswith("поиск:")):
        print("--- поиск: строка статуса (в конце прогона) ---")
        for name, res in results.items():
            if name.startswith("поиск:") and not res:
                print("ПРОВАЛ:", name)
        print(repr(st()))
    s.kill()


def main():
    if not os.path.exists(BIN):
        print("нет бинарника:", BIN)
        return 1
    # каталог теста — во временном корне с уникальным именем: чужой
    # /tmp/md2ansi-tui-test не трогаем, прогоны параллельны
    root = tempfile.mkdtemp(prefix="md2ansi-tui-")
    global HOME_TEST
    HOME_TEST = os.path.join(root, "home")
    os.makedirs(HOME_TEST)
    path = HOME_TEST + "/doc.md"
    open(path, "w").write("# Черновик\n\n#нет\n\nстарый текст\n")

    pid, fd = spawn(path)
    buf = bytearray()
    pump = make_pump(fd, buf)
    pump(1.5)

    results = {}
    frame0 = bytes(buf).decode("utf-8", errors="replace")
    results["старт: обе панели + статус"] = (
        "Черновик" in frame0 and "│" in frame0 and "Ctrl+S" in frame0
    )

    # курсор (1,0); спуск к «старый текст» (строка 5) и в её конец
    for _ in range(4):
        key(fd, buf, b"\x1bOB", 0.25)
    key(fd, buf, b"\x1bOC" * 12, 0.5)
    key(fd, buf, " и".encode())         # дописали « и»
    pump(0.5)
    key(fd, buf, b"\r")                 # новая строка
    key(fd, buf, "- новый пункт".encode(), 0.4)
    pump(0.8)
    frame1 = bytes(buf).decode("utf-8", errors="replace")
    results["превью: новый пункт отрендерился"] = "новый пункт" in frame1
    results["статус: индикатор изменений ●"] = "●" in frame1[-1500:]
    results["статус: счётчик линта (|нет после #)"] = "issues" in frame1[-2000:]

    # стрелка вверх и home — навигация
    key(fd, buf, b"\x1bOA", 0.4)
    key(fd, buf, b"\x1b[1~", 0.4)

    # Ctrl+S — сохранить
    key(fd, buf, b"\x13", 0.8)
    frame2 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+S: статус «сохранено»"] = "saved" in frame2[-800:]
    on_disk = open(path).read()
    results["диск: правки записаны"] = (
        "- новый пункт" in on_disk and "старый текст и" in on_disk
    )

    # Ctrl+Q с чистым диском → мгновенный выход
    key(fd, buf, b"\x11", 0.8)
    time.sleep(0.3)
    # exited-процесс — зомби, пока не дожат: проверяем через waitpid(WNOHANG)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    results["Ctrl+Q после сохранения: вышел"] = not alive

    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass

    # второй запуск: Ctrl+Q с грязным буфером → предупреждение → повтор → выход
    open(path, "w").write("# Второй\n\nтекст\n")
    pid, fd = spawn(path)
    buf = bytearray()
    pump = make_pump(fd, buf)
    pump(1.5)
    key(fd, buf, b"x", 0.4)             # сделали грязным
    key(fd, buf, b"\x11", 0.6)          # Ctrl+Q → предупреждение
    frame3 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+Q грязный: предупреждение"] = "unsaved changes" in frame3[-900:]
    key(fd, buf, b"\x11", 0.6)          # повтор — выход
    time.sleep(0.3)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    results["Ctrl+Q повтор: вышел"] = not alive
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    try:
        os.close(fd)
    except OSError:
        pass

    if not results.get("диск: правки записаны", True):
        print("на диске:", repr(open(HOME_TEST + "/doc.md").read()))
    # третий прогон: Ctrl+O — файловый диалог с фильтром .md
    shutil.rmtree(HOME_TEST, ignore_errors=True)
    os.makedirs(HOME_TEST + "/заметки")
    open(HOME_TEST + "/doc.md", "w").write("# Черновик\n")
    open(HOME_TEST + "/заметки/другая.md", "w").write("# Другая\n\nсодержимое из дерева\n")
    open(HOME_TEST + "/картинка.txt", "w").write("не md\n")
    pid, fd = spawn(HOME_TEST + "/doc.md")
    buf = bytearray()
    pump = make_pump(fd, buf)
    pump(1.5)
    key(fd, buf, b"\x0f", 0.8)                    # Ctrl+O
    frame4 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+O: диалог открыт"] = "open file" in frame4[-3000:]
    results["Ctrl+O: фильтр .md подставлен"] = "filter:" in frame4[-3000:] and ".md" in frame4[-3000:]
    results["Ctrl+O: не-md скрыт"] = "картинка.txt" not in frame4[-3000:]
    results["Ctrl+O: авто-раскрытие заметок"] = "другая.md" in frame4[-3000:]
    key(fd, buf, b"\x1bOB" * 2, 0.4)              # к «другая.md»
    key(fd, buf, b"\r", 0.8)                      # открыть
    frame5 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+O: файл открыт"] = "opened: другая.md" in frame5[-1200:] and "содержимое из дерева" in frame5[-2500:]
    if not results["Ctrl+O: файл открыт"]:
        print("--- frame5, что после Enter ---")
        print(repr(frame5[-700:]))
    results["Ctrl+O: диалог закрылся"] = "open file" not in frame5[-800:]
    time.sleep(0.3)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    try:
        os.close(fd)
    except OSError:
        pass

    # четвёртый прогон: ОТНОСИТЕЛЬНЫЙ путь — дерево не должно пустеть
    # (регрессия: parent() у «x.md» даёт пустой путь, read_dir("") фейлился)
    rel_dir = HOME_TEST + "/relative"
    shutil.rmtree(rel_dir, ignore_errors=True)
    os.makedirs(rel_dir)
    open(rel_dir + "/заметка.md", "w").write("# Относительный\n")
    prev_cwd = os.getcwd()
    os.chdir(rel_dir)
    pid, fd = spawn("заметка.md")
    os.chdir(prev_cwd)
    buf = bytearray()
    pump = make_pump(fd, buf)
    pump(1.5)
    key(fd, buf, b"\x0f", 0.8)
    frame6 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+O: относительный путь — файл виден"] = "заметка.md" in frame6[-3000:]
    results["Ctrl+O: корень показан"] = "root:" in frame6[-3000:]
    time.sleep(0.3)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    try:
        os.close(fd)
    except OSError:
        pass

    # пятый прогон: БЕЗ файла — пустой буфер, Ctrl+S спрашивает имя
    shutil.rmtree(HOME_TEST, ignore_errors=True)
    os.makedirs(HOME_TEST)
    prev_cwd = os.getcwd()
    os.chdir(HOME_TEST)
    pid, fd = spawn(None)
    buf = bytearray()
    pump = make_pump(fd, buf)
    pump(1.5)
    results["без файла: пустой буфер, без ошибки"] = "требует имя файла" not in bytes(buf).decode("utf-8", errors="replace")
    key(fd, buf, "# Заметка".encode(), 0.5)
    key(fd, buf, b"\r", 0.3)
    key(fd, buf, "текст".encode(), 0.5)
    key(fd, buf, b"\x13", 0.6)                     # Ctrl+S → запрос имени
    frame7 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: запрос имени"] = "save as:" in frame7[-1100:]
    key(fd, buf, b"\r", 0.6)                       # пустой Enter → отмена
    frame8 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: отмена пустым Enter"] = "cancelled" in frame8[-1100:]
    key(fd, buf, b"\x13", 0.6)                     # Ctrl+S снова
    key(fd, buf, "новый.md".encode(), 0.5)
    key(fd, buf, b"\r", 0.8)                       # сохранить
    frame9 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: сохранено под именем"] = "saved: новый.md" in frame9[-1100:]
    results["без файла: диск записан"] = "Заметка" in open(HOME_TEST + "/новый.md").read()
    key(fd, buf, b"\x0f", 0.8)                     # Ctrl+O — диалог видит файл
    frame10 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: диалог видит новый файл"] = "новый.md" in frame10[-2600:]
    key(fd, buf, b"\x0f", 0.4)                     # закрыть диалог
    key(fd, buf, b"\x11", 0.8)                     # Ctrl+Q — буфер чист
    time.sleep(0.3)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    results["без файла: выход"] = not alive
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    try:
        os.close(fd)
    except OSError:
        pass
    os.chdir(prev_cwd)

    # шестой прогон: F5/Ctrl+R — переключение правка/просмотр.
    # Проверки по ФАЗАМ (байты, пришедшие после действия), не по «хвостам»:
    # полный кадр ~3 КБ, хвост-окно отрезает верхние строки с гуттером.
    shutil.rmtree(HOME_TEST, ignore_errors=True)
    os.makedirs(HOME_TEST)
    open(HOME_TEST + "/doc.md", "w").write("# Режимы\n\n" + "\n".join(f"абзац {i}" for i in range(1, 15)) + "\n")
    pid, fd = spawn(HOME_TEST + "/doc.md")
    buf = bytearray()
    pump = make_pump(fd, buf)
    phase0 = len(buf)
    pump(1.5)
    def phase_from(mark):
        # mark — в БАЙТАХ: режем байты, потом декодируем (символы ≠ байты)
        return bytes(buf)[mark:].decode("utf-8", errors="replace")
    phase = phase_from(phase0)
    results["режимы: старт в правке"] = "EDIT │" in phase and "1 # Режимы" in phase
    mark = len(buf)
    key(fd, buf, b"\x1b[15~", 0.8)                 # F5 → просмотр
    phase = phase_from(mark)
    results["режимы: F5 → просмотр"] = "VIEW │" in phase
    results["режимы: сырой текст скрыт"] = "1 # Режимы" not in phase
    mark = len(buf)
    key(fd, buf, b"\x1b[B" * 3, 0.5)               # прокрутка вниз
    key(fd, buf, b"\x1b[6~", 0.5)                  # PgDn
    phase = phase_from(mark)
    results["режимы: прокрутка просмотра показывает низ"] = "абзац 14" in phase or "14" in phase
    mark = len(buf)
    key(fd, buf, b"\x12", 0.8)                     # Ctrl+R → правка
    phase = phase_from(mark)
    results["режимы: Ctrl+R → правка"] = "EDIT │" in phase and "1 # Режимы" in phase
    mark = len(buf)
    key(fd, buf, "проба".encode(), 0.5)            # правка работает
    phase = phase_from(mark)
    results["режимы: правка после возврата"] = "проба" in phase
    for _ in range(3):
        try:
            key(fd, buf, b"\x11", 0.6)             # Ctrl+Q — грязный → предупреждение → выход
        except OSError:
            break  # процесс уже вышел
    time.sleep(0.3)
    try:
        done, _ = os.waitpid(pid, os.WNOHANG)
        alive = done == 0
    except ChildProcessError:
        alive = False
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    try:
        os.close(fd)
    except OSError:
        pass

    # прогоны по экрану (dev/vt.py)
    esc_run(results)
    resize_run(results)
    cursor_run(results)
    crlf_run(results)
    math_run(results)
    wrap_run(results)
    bracket_run(results)
    mouse_run(results)
    mermaid_run(results)
    search_run(results)

    ok = True
    for name, res in results.items():
        print(("PASS " if res else "FAIL ") + name)
        ok = ok and res
    print("%d/%d" % (sum(results.values()), len(results)))
    if not ok:
        try:
            print("--- frame5 хвост ---")
            print(repr(frame5[-400:]))
        except Exception:
            pass
        print("--- frame2 (после Ctrl+S), хвост ---")
        try:
            print(repr(frame2[-500:]))
        except Exception:
            pass
        print("--- frame3 хвост ---")
        print(repr(frame3[-500:]))
    shutil.rmtree(HOME_TEST, ignore_errors=True)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
