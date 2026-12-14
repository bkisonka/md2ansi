#!/usr/bin/env python3
"""E2E-проверка интеграции md2ansi с Midnight Commander на живой машине.

Часть 1 — без mc: распознавание встроенного просмотрщика по окружению
и вывод для него (чистый текст, в том числе нарисованные формулы).
Часть 2 — живой mc в псевдо-терминале: F3 на тестовом .md, и экран
просмотрщика сверяется построчно с ожидаемым выводом md2ansi. Отдельные
прогоны: цвета в mc возможны только внешним пейджером (Enter → Open= … |
less) и правка по F4 — Edit= с редактором md2ansi (--tui).

Почему по экрану, а не по потоку байтов: встроенный просмотрщик mc
(4.8.33 и текущий master) не разбирает ANSI — ESC он печатает точкой, а тело
последовательности буквальным текстом. Прежняя версия этого теста искала в
сыром потоке «\\x1b[» (это адресация курсора самого mc) и подстроки текста —
и проходила на экране вида «.[1;38;2;96;175;255mЗаголовок.[0m».

Экран восстанавливает мини-эмулятор терминала dev/vt.py: только то, что
выдаёт ncurses (позиционирование курсора, SGR, очистка, переводы строк,
отложенный перенос в правом нижнем углу — xenl).

Запуск:  python3 -I dev/mc-e2e.py            # использует ~/.local/bin/md2ansi
        (MD2ANSI_BIN — свежая сборка до установки)
Код 0 — все проверки прошли; 1 — есть провалы; без mc проверка пропускается.
"""
import os
import pty
import re
import select
import shutil
import tempfile
import signal
import struct
import subprocess
import sys
import termios
import fcntl
import time

# -I не добавляет каталог скрипта в sys.path — добавляем сами (это код репозитория)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from vt import VT, display_width  # noqa: E402

# чистый дом mc — детерминированное состояние панелей; корень создаётся
# на прогон: фиксированные /tmp-каталоги удаляли чужие данные и ломали
# параллельные прогоны
HOME = "/tmp/mc-home"
TESTDIR = "/tmp/mc-md-test"
# путь абсолютный: прогон с относительным путём запускает бинарник из другого cwd
BIN = os.path.abspath(os.environ.get("MD2ANSI_BIN") or os.path.expanduser("~/.local/bin/md2ansi"))
MC = shutil.which("mc")

DEMO = """# Заголовок

Абзац с **жирным**, `кодом` и [ссылкой](https://example.com/page).

## Второй

- пункт списка
- второй

| Имя | Значение |
|:----|---------:|
| альфа | 1 |
| бета | 22 |

```js
\tvar x = 42;
```

> Цитата
"""

# формулы: инлайн (нарисована в строке), цена (не формула) и блок $$ (картинка)
MATH = """Дискриминант и корни уравнения $ax^2 + bx + c = 0$ далее,
а цена — $5 and $10, не формула.

Длинное вступление перед ценой $5 решаем $a + b$ в конце строки.

$$
\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}
$$
"""

# правка по F4: абзац длиннее панели редактора
WRAP_DOC = "# Демо\n\n" + " ".join(["слово"] * 40) + "\n"

results = {}


def check(name, ok, detail=""):
    results[name] = ok
    print(("PASS " if ok else "FAIL ") + name + ((" — " + detail) if detail and not ok else ""))


# ---------------------------------------------------------------- часть 1: распознавание без mc
def expected_lines(cols):
    """Ожидаемые строки просмотрщика: текстовый профиль на ширину терминала."""
    p = subprocess.run([BIN, "--color=text", "--width", str(cols), "-"],
                       input=DEMO.encode(), stdout=subprocess.PIPE, timeout=10)
    return p.stdout.decode("utf-8").split("\n")


def detection_checks():
    """md2ansi в тех же условиях, в какие его ставит mc.ext: MC_EXT_FILENAME
    задана, все потоки — трубы. На вход — тот же DEMO через stdin."""
    mc_env = dict(os.environ, MC_EXT_FILENAME="/tmp/demo.md", MC_TMPDIR="/tmp/mc-e2e-tmpdir")
    plain_env = {k: v for k, v in os.environ.items() if not k.startswith("MC_")}
    pipes = dict(stdout=subprocess.PIPE, stderr=subprocess.PIPE, input=DEMO.encode())

    def run(args, env):
        return subprocess.run([BIN] + args + ["-"], env=env, timeout=10, **pipes)

    def clean(p):
        return p.returncode == 0 and len(p.stdout) > 0 and b"\x1b" not in p.stdout

    auto = run([], mc_env)
    check("mc: без флагов — чистый текст, ни одного escape", clean(auto))
    check("mc: старая строка «--color=always --width 120» — тоже чистый текст",
          clean(run(["--color=always", "--width", "120"], mc_env)))
    forced = run(["--color=256"], mc_env)
    check("mc: явно заданная палитра (--color=256) сильнее авто-распознавания",
          b"\x1b[38;5;" in forced.stdout)
    check("mc: содержимое то же, что в --color=text", auto.stdout == expected_text_bytes())
    normal = run(["--color=always"], plain_env)
    check("без mc: --color=always в пайп по-прежнему даёт ANSI",
          b"\x1b[38;2;" in normal.stdout)
    check("--mc вне mc — чистый текст", clean(run(["--mc"], plain_env)))
    both = run(["--mc", "--color=256"], plain_env)
    check("--mc с явной палитрой — ошибка (просмотрщик показал бы коды как текст)",
          both.returncode == 1 and b"--mc" in both.stderr)


def expected_text_bytes():
    p = subprocess.run([BIN, "--color=text", "-"], input=DEMO.encode(),
                       stdout=subprocess.PIPE, timeout=10)
    return p.stdout


def math_checks():
    """Документ с формулами в условиях просмотрщика (MC_EXT_FILENAME, трубы):
    формулы нарисованы чистым текстом, без escape. Инлайн-формула идёт в строке
    абзаца и переносится по своим пробелам; блок $$ — картинка дроби целиком
    по центру. Цены и текст без парного `$` — не формулы; --math=source даёт
    исходник LaTeX как есть. Запись LaTeX `\\(...\\)` и `\\[...\\]` — та же
    роль, --ascii-indices — степени и индексы записью."""
    mc_env = dict(os.environ, MC_EXT_FILENAME="/tmp/math.md", MC_TMPDIR="/tmp/mc-e2e-tmpdir")

    def show(args, doc=MATH):
        p = subprocess.run([BIN, "--width", "40"] + args + ["-"], input=doc.encode(), env=mc_env,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10)
        return p, p.stdout.decode("utf-8")

    p, out = show([])
    check("mc: документ с формулами — ни одного escape",
          p.returncode == 0 and len(p.stdout) > 0 and b"\x1b" not in p.stdout)
    # формула — часть фразы: степень знаком Unicode, перенос по пробелу у знака
    check("mc: формула $…$ нарисована в строке абзаца",
          "уравнения ax² + bx\n+ c = 0 далее, а цена — $5 and $10, не\nформула.\n" in out
          and "$ax^2" not in out, repr(out))
    # числитель над чертой, знаменатель под ней; все строки сдвинуты одинаково
    check("mc: блок $$ — картинка дроби по центру, без разделителей и исходника",
          "\n                   ────────\n            −b ± ╲╱b² − 4ac\n"
          "           ─────────────────\n                  2a\n" in out
          and "$$" not in out and "\\frac" not in out, repr(out))
    # цена — обычный текст: переносится по своему пробелу, формула — нет
    check("mc: цена $5 and $10 — обычный текст (переносится по словам)",
          "а цена — $5 and $10, не\nформула.\n" in out, repr(out))
    # цена перед формулой: закрывающий — первая же серия `$`, так что формула
    # здесь одна ($a + b$), а «ценой $5 решаем» переносится обычными словами
    check("mc: цена перед формулой не склеивается с ней в одну «формулу»",
          "$5 решаем\na + b в конце" in out, repr(out))
    # по требованию — исходник: дословно, с отступом
    p, src = show(["--math=source"])
    check("mc: --math=source — формулы исходником LaTeX, дословно",
          p.returncode == 0 and "\n$ax^2 + bx + c = 0$ " in src
          and "    \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}" in src, repr(src))

    # запись LaTeX и --ascii-indices — в просмотрщике то же, что у фильтра:
    # инлайн строкой абзаца, блок — картинка; степень записью r^2
    bracket = "Площадь \\(S = \\pi r^2\\), длина $w^{q}$.\n\n\\[\n\\frac{a + b}{c}\n\\]\n"
    frac = "                 a + b\n                ───────\n                   c\n"
    picture = "Площадь S = πr², длина w^q.\n\n" + frac
    p, out = show([], bracket)
    check("mc: запись LaTeX \\(…\\) нарисована, блок \\[ … \\] — картинка",
          p.returncode == 0 and out == picture and "\\(" not in out, repr(out))
    p, out = show(["--ascii-indices"], bracket)
    check("mc: --ascii-indices — степень записью r^2, а не знаком",
          p.returncode == 0 and out == picture.replace("πr²", "πr^2") and "²" not in out, repr(out))

    # пробелы внутри выключных пар: в абзаце с текстом — строкой, на своей
    # строке — картинкой; одинаково для скобок и для долларов
    spaced = "Энергия \\[ E = mc^2 \\], скорость $$ v = gt $$.\n\n\\[ \\frac{a + b}{c} \\]\n"
    p, out = show([], spaced)
    check("mc: выключная пара с пробелами — в абзаце строкой, на своей строке картинкой",
          p.returncode == 0 and out == "Энергия E = mc², скорость v = gt.\n\n" + frac
          and "$$" not in out and "\\[" not in out, repr(out))

    # пара $$ на нескольких строках абзаца: блок, текст до и после — свои
    # абзацы (одинокая $$ закрывает пару, а не открывает новый блок)
    multi = "До.\n$$\\frac{a + b}{c}\n$$\nПосле.\n"
    p, out = show([], multi)
    check("mc: пара $$ на нескольких строках абзаца — блок, абзац разорван",
          p.returncode == 0 and out == "До.\n\n" + frac + "\nПосле.\n"
          and "$$" not in out, repr(out))


# ---------------------------------------------------------------- часть 2: живой mc
def setup(view_cmd=None, open_cmd=None, edit_cmd=None, doc=DEMO):
    global HOME, TESTDIR
    root = tempfile.mkdtemp(prefix="md2ansi-mc-")
    HOME = os.path.join(root, "home")
    TESTDIR = os.path.join(root, "data")
    os.makedirs(HOME + "/.config/mc")
    os.makedirs(TESTDIR)
    # только наша секция: тест не должен зависеть от mc.ext.ini пользователя.
    # Бэкслеши в ini удваиваются (требование glib)
    with open(HOME + "/.config/mc/mc.ext.ini", "w") as f:
        f.write("[mc.ext.ini]\nVersion=unknown\n\n[md]\nRegex=\\\\.md$\n")
        if open_cmd:
            f.write("Open=" + open_cmd + "\n")
        if view_cmd:
            f.write("View=%view{ascii} " + view_cmd + "\n")
        if edit_cmd:
            f.write("Edit=" + edit_cmd + "\n")
    with open(TESTDIR + "/demo.md", "w") as f:
        f.write(doc)


def mc_is_shown(screen):
    """mc на экране: в верхней строке подписи панелей Left и Right."""
    return "Left" in screen[0] and "Right" in screen[0]


def enter_mc_env():
    """Окружение живого mc в дочернем процессе. Чистый HOME задаёт все его
    пользовательские пути — но только пока XDG_CONFIG_HOME и MC_PROFILE_ROOT не
    указывают в другое место: тогда mc ищет mc.ext.ini не в $HOME/.config и
    молча берёт системный файл. Обе сбрасываем."""
    os.environ["TERM"] = "xterm-256color"
    os.environ["HOME"] = HOME
    for var in ("XDG_CONFIG_HOME", "MC_PROFILE_ROOT"):
        os.environ.pop(var, None)


def viewer_screen(view_cmd, rows, cols, open_cmd=None):
    """mc в pty до demo.md и дальше. Без open_cmd — F3 (встроенный просмотрщик);
    с open_cmd — Enter (команда Open=: внешний пейджер), затем q — назад в mc.
    Возвращает (mc показал demo.md, строки экрана, был ли ANSI после нажатия,
    вернулся ли mc после q — None, если q не нажимался)."""
    setup(view_cmd, open_cmd)
    pid, fd = pty.fork()
    if pid == 0:
        enter_mc_env()
        os.chdir(TESTDIR)
        os.execv(MC, [MC])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    vt = VT(rows, cols)
    raw = bytearray()

    def pump(seconds, until_quiet=0.0):
        """Читать pty до `seconds` секунд; при until_quiet>0 — раньше, если
        наступила такая тишина. Во время пауз читать ОБЯЗАТЕЛЬНО: иначе буфер
        pty переполняется и mc блокируется в write()."""
        end = time.time() + seconds
        last = time.time()
        while time.time() < end:
            r, _, _ = select.select([fd], [], [], 0.05)
            if r:
                try:
                    d = os.read(fd, 65536)
                except OSError:
                    return
                if not d:
                    return
                raw.extend(d)
                vt.feed(d)
                last = time.time()
            elif until_quiet and time.time() - last >= until_quiet:
                return

    def key(seq, pause=0.8, until_quiet=0.0):
        try:
            os.write(fd, seq)
            pump(pause, until_quiet)
        except OSError:
            pass

    pump(3.0)                    # старт mc
    key(b"\t")                   # активная панель — левая
    key(b"\x1bOB")               # курсор вниз: /.. → demo.md (application keypad mode — \EO-серии)
    mark = len(raw)
    if open_cmd:
        key(b"\r", 6.0, 1.0)     # Enter — команда Open=; ждём, пока экран устоится
    else:
        key(b"\x1bOR", 8.0, 1.0) # F3 — просмотр через mc.ext.ini
    pump(2.0, 1.0)
    screen = vt.text().split("\n")
    shown = "demo.md" in bytes(raw).decode("utf-8", "replace")
    colored = b"\x1b[38;2;" in bytes(raw[mark:])  # truecolor-последовательности md2ansi
    back = None
    if open_cmd:
        key(b"q", 2.0, 1.0)      # выйти из пейджера
        back = mc_is_shown(vt.text().split("\n"))
    for seq in (b"\x1b[21~", b"\x1b[21~", b"y"):  # выход: F10, F10, «Yes» в диалоге
        try:
            os.write(fd, seq)
        except OSError:
            break
        pump(1.0)
    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except (ProcessLookupError, ChildProcessError):
        pass
    try:
        os.close(fd)
    except OSError:
        pass
    shutil.rmtree(HOME, ignore_errors=True)
    shutil.rmtree(TESTDIR, ignore_errors=True)
    return shown, screen, colored, back


def editor_screen(rows, cols):
    """mc в pty до demo.md, затем F4 — команда Edit= (md2ansi --tui): mc
    отдаёт редактору терминал, как командам Open=. Возвращает (показался ли
    редактор md2ansi, мини-экран после F4, вернулся ли mc после Ctrl+Q).
    Проверяется до рецепта с less: для F4 пейджер не нужен."""
    setup(edit_cmd=BIN + " --tui %f", doc=WRAP_DOC)
    pid, fd = pty.fork()
    if pid == 0:
        enter_mc_env()
        os.chdir(TESTDIR)
        os.execv(MC, [MC])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    vt = VT(rows, cols)
    raw = bytearray()

    def pump(seconds, until_quiet=0.0):
        end = time.time() + seconds
        last = time.time()
        while time.time() < end:
            r, _, _ = select.select([fd], [], [], 0.05)
            if r:
                try:
                    d = os.read(fd, 65536)
                except OSError:
                    return
                if not d:
                    return
                raw.extend(d)
                vt.feed(d)
                last = time.time()
            elif until_quiet and time.time() - last >= until_quiet:
                return

    def key(seq, pause=0.8, until_quiet=0.0):
        try:
            os.write(fd, seq)
            pump(pause, until_quiet)
        except OSError:
            pass

    pump(3.0)                    # старт mc
    key(b"\t")                   # активная панель — левая
    key(b"\x1bOB")               # курсор вниз: /.. → demo.md
    mark = len(raw)
    key(b"\x1bOS", 3.0, 1.0)     # F4 — редактор через mc.ext.ini
    frame = bytes(raw[mark:])
    # редактор стартует с альтернативного экрана и рисует кадр целиком
    shown = b"\x1b[?1049h" in frame and b"\x1b[?25l\x1b[H" in frame
    screen = vt.text().split("\n")
    cursor = (vt.x, vt.y)
    key(b"\x11", 2.0, 1.0)       # Ctrl+Q: буфер чист — редактор выходит
    back = mc_is_shown(vt.text().split("\n"))
    for seq in (b"\x1b[21~", b"\x1b[21~", b"y"):  # выход: F10, F10, «Yes» в диалоге
        try:
            os.write(fd, seq)
        except OSError:
            break
        pump(1.0)
    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except (ProcessLookupError, ChildProcessError):
        pass
    try:
        os.close(fd)
    except OSError:
        pass
    shutil.rmtree(HOME, ignore_errors=True)
    shutil.rmtree(TESTDIR, ignore_errors=True)
    return shown, screen, cursor, back


def first_diff(got, exp):
    for n, (g, e) in enumerate(zip(got, exp)):
        if g != e:
            return "строка экрана %d: %r ≠ %r" % (n + 2, g, e)
    return "разное число строк: %d ≠ %d" % (len(got), len(exp))


def live_mc_checks():
    runs = [
        ("рецепт README (md2ansi %f), 30x100", BIN + " %f", 30, 100),
        ("старая строка (--color=always --width 120), 24x80",
         BIN + " --color=always --width 120 %f", 24, 80),
        ("явный --mc, 26x110", BIN + " --mc %f", 26, 110),
    ]
    for name, view_cmd, rows, cols in runs:
        shown, screen, _, _ = viewer_screen(view_cmd, rows, cols)
        check(name + ": mc запустился, demo.md видна", shown)
        data = screen[1:rows - 1]  # строка 0 — статус просмотрщика, последняя — кнопки
        exp = expected_lines(cols)[:rows - 2]
        exp += [""] * (len(data) - len(exp))
        check(name + ": экран просмотрщика = вывод md2ansi", data == exp,
              first_diff(data, exp))
        joined = "\n".join(screen)
        garbage = re.search(r"\.\[[0-9;]*m", joined)
        check(name + ": ни одной не разобранной escape-последовательности",
              garbage is None, joined[:300])
        check(name + ": строки не шире терминала",
              all(display_width(line) <= cols for line in data))

    # Правка по F4: Edit= открывает редактор md2ansi — он переносит строки
    # по ширине панели (у встроенного mcedit переноса по ширине окна нет)
    shown, screen, cursor, back = editor_screen(24, 80)
    check("F4: mc открыл редактор md2ansi (Edit= … --tui %f)", shown)
    six = "слово " * 6
    left = [line[:(80 - 1) // 2].rstrip() for line in screen]
    check("F4: длинная строка в панели правки перенесена по ширине панели",
          len(left) > 3 and left[2] == "3 " + six.rstrip() and left[3] == "  " + six.rstrip(),
          repr(left[:5]))
    check("F4: курсор стоит в панели правки", cursor == (2, 0), repr(cursor))
    check("F4: Ctrl+Q возвращает в mc", back is True)

    # Цвета в mc — только внешним пейджером. У команд Open= stdin остаётся
    # терминалом, поэтому ширина берётся у stty; q возвращает в mc
    if shutil.which("less") is None:
        print("ПРОПУЩЕНО: less не найден — рецепт с цветами не проверялся")
        return
    pager = BIN + " --color=always --width $(stty size | cut -d' ' -f2) %f | less -R"
    shown, screen, colored, back = viewer_screen(BIN + " %f", 30, 100, open_cmd=pager)
    check("пейджер: mc запустился, demo.md видна", shown)
    # пейджер рисует на альтернативном экране (1049h), который мини-эмулятор
    # не поддерживает, — смещение по строкам не проверяем, только факт рендера
    check("пейджер: Enter показал рендер с цветами поверх mc",
          colored and not mc_is_shown(screen)
          and any(line.strip() == "Заголовок" for line in screen))
    check("пейджер: строки не шире терминала",
          all(display_width(line) <= 100 for line in screen))
    check("пейджер: q возвращает в mc", back is True)


def main():
    if not os.path.exists(BIN):
        print("нет бинарника:", BIN)
        return 1
    detection_checks()
    math_checks()
    if MC is None:
        print("ПРОПУЩЕНО: mc не найден — живой просмотрщик не проверялся")
    else:
        live_mc_checks()
    ok = all(results.values())
    print("%d/%d" % (sum(results.values()), len(results)))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
