#!/usr/bin/env python3
"""E2E: поведение --tui и CLI при не-tty stdin/stdout (сценарий «из скрипта»).

Закрывает сценарий «md2ansi --tui < /dev/null сыпется»: понятные
сообщения и коды выхода, и что обычные режимы при этом не сломаны.

Запуск: python3 -I dev/non-tty-e2e.py
        (тестирует установленный бинарник; MD2ANSI_BIN — свежая сборка)
"""
import os
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import time

# путь абсолютный: прогон с относительным путём запускает бинарник из другого cwd
BIN = os.path.abspath(os.environ.get("MD2ANSI_BIN") or os.path.expanduser("~/.local/bin/md2ansi"))

results = {}


def check(name, ok, detail=""):
    results[name] = ok
    print(("PASS " if ok else "FAIL ") + name + ("  " + detail if not ok and detail else ""))


def run(args, stdin_mode="inherit", cwd=None):
    """stdin_mode: inherit | devnull | empty"""
    kwargs = dict(
        args=[BIN] + args,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=cwd,
        timeout=10,
    )
    if stdin_mode == "devnull":
        kwargs["stdin"] = subprocess.DEVNULL
    elif stdin_mode == "empty":
        kwargs["input"] = b""  # stdin=PIPE + сразу EOF
    p = subprocess.run(**kwargs)
    return p.returncode, p.stdout.decode("utf-8", "replace"), p.stderr.decode("utf-8", "replace")


def run_pty_stdout(args, stdin_devnull=True, cwd=None):
    """stdout — pty (терминал), stdin — /dev/null. Возвращает (код, текст);
    код -1 — процесс не вышел сам за отведённое время и был убит."""
    pid, fd = pty.fork()
    if pid == 0:
        if cwd:
            os.chdir(cwd)
        if stdin_devnull:
            null = os.open(os.devnull, os.O_RDONLY)
            os.dup2(null, 0)
        os.environ["TERM"] = "xterm-256color"
        os.execvp(BIN, [BIN] + args)
    buf = bytearray()
    end = time.time() + 2.0
    closed = False  # процесс закрыл pty (EIO/EOF) — значит, выходит
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                closed = True
                break
            if not d:
                closed = True
                break
            buf.extend(d)
    # Код выхода — только от waitpid: os.kill(pid, 0) на зомби «успешен», и
    # вышедший процесс выглядел бы живым. И не сразу после EIO: процесс
    # закрывает pty раньше, чем становится зомби, и один waitpid(WNOHANG)
    # вслепую (гонка ~1 из 400 запусков) убивал его SIGKILL'ом — код -1.
    code = -1
    reaped = False
    deadline = time.time() + (5.0 if closed else 0.0)
    while time.time() < deadline:
        done, status = os.waitpid(pid, os.WNOHANG)
        if done:
            code = os.waitstatus_to_exitcode(status)
            reaped = True
            break
        time.sleep(0.005)
    if not reaped:
        try:
            os.kill(pid, signal.SIGKILL)  # так и не вышел (завис)
        except ProcessLookupError:
            pass
        try:
            os.waitpid(pid, 0)
        except ChildProcessError:
            pass
    os.close(fd)
    return code, bytes(buf).decode("utf-8", "replace")


def main():
    if not os.path.exists(BIN):
        print("нет бинарника:", BIN)
        return 1
    tmp = tempfile.mkdtemp(prefix="md2ansi-nontty-")
    doc = os.path.join(tmp, "doc.md")
    open(doc, "w").write("# Привет\n\nтекст\n")

    # 1) Главный сценарий: stdout — терминал, stdin — /dev/null.
    #    stdin-проверка должна дать понятное сообщение, БЕЗ «stty».
    code, text = run_pty_stdout(["--tui", doc])
    msg = text.replace("\r", "")
    check("--tui </dev/null: exit 1", code == 1)
    check("--tui </dev/null: сообщение про stdin", "stdin" in msg and "терминал" in msg)
    check("--tui </dev/null: нет крипто-«stty»", "stty" not in msg)
    check("--tui </dev/null: сообщение без сдвоенных пробелов", "  " not in msg.strip())

    # 2) stdout перенаправлен (пайп/mc %view) — stdout-сообщение
    code, out, err = run(["--tui", doc])
    msg = (out + err).replace("\r", "")
    check("--tui | пайп: exit 1", code == 1)
    check("--tui | пайп: сообщение про stdout", "stdout" in msg and "терминал" in msg)
    check("--tui | пайп: сообщение без сдвоенных пробелов", "  " not in msg.strip())

    # 3) обычные режимы без tty работают как раньше
    code, out, _ = run([doc])
    check("рендер из файла без tty: exit 0", code == 0 and "Привет" in out)
    code, out, _ = run(["--lint", doc])
    check("--lint без tty: exit 0", code == 0)
    code, out, _ = run(["--html", doc])
    check("--html без tty: exit 0", "<h1>" in out)
    code, out, _ = run([], stdin_mode="empty")
    check("рендер из пустого stdin: exit 0", code == 0 and out == "")

    # 4) --tui несуществующий файл при не-tty: всё равно понятный выход
    code, _, _ = run(["--tui", os.path.join(tmp, "нет.md")])
    check("--tui несуществующий + не-tty: exit 1", code == 1)

    # 4а) --no-mouse имеет смысл только с --tui
    code, _, err = run(["--no-mouse", doc])
    check("--no-mouse без --tui: exit 1", code == 1 and "--tui" in err)

    # 5) формулы: закрывающий `$` — первая же серия после открывающего.
    #    Формула, не закрывшаяся на своём долларе, не проглатывает цены,
    #    соседний текст и следующую формулу; линтер объясняет, почему формула
    #    «с пробелом» не распознана; --fix не заглядывает внутрь формулы.
    #    По умолчанию формула нарисована (обычный текст без цвета кода);
    #    --math=source — исходник LaTeX как есть, цветом инлайн-кода
    doc = os.path.join(tmp, "math.md")
    source = (
        "Цена $5 и $10, а формула $x + y$ здесь.\n"
        "\n"
        "Формула $z $ не закрылась по правилам.\n"
        "\n"
        "Кавычка $a`b$ в формуле.\n"
    )
    open(doc, "w").write(source)
    code, out, _ = run(["--color=always", "--no-wrap", doc])
    check("формула нарисована: без разделителей, без цвета кода, в одну строку",
          code == 0 and "\x1b" not in out and "формула x + y здесь.\n" in out, repr(out))
    code, out, _ = run(["--lint", doc])
    check("линтер: формула с пробелом перед закрывающим `$` — сказано почему",
          code == 0 and out == "строка 3: [warn] Формула не распознана: перед закрывающим `$` стоит пробел\n")
    code, out, _ = run(["--fix", doc])
    check("--fix: кавычка внутри формулы не добирается", code == 0 and out == source)
    # --math=source: исходник как есть, цветом инлайн-кода
    flags = ["--color=always", "--no-wrap"]
    code, out, _ = run(flags + ["--math=source", doc])
    # стилизованный отрезок — текст от открывающей SGR до следующей
    styled = re.findall(r"\x1b\[[0-9;]*m([^\x1b]*)", out)
    check("формула: цветом выделена только формула, не цены и текст вокруг",
          code == 0 and "$x + y$" in styled and all("и $10" not in part for part in styled))
    check("--math=source: исходник дословно (и через «=», и отдельным словом)",
          code == 0 and "$x + y$" in out and "$a`b$" in out
          and run(flags + ["--math", "source", doc])[1] == out)
    code, _, err = run(["--math=foo", doc])
    check("--math: неизвестный режим — ошибка использования",
          code == 1 and "--math" in err, repr(err))
    # выключная формула: картинка построчно по центру; исходник — блок с отступом
    doc = os.path.join(tmp, "display.md")
    open(doc, "w").write("до\n\n$$\n\\frac{a+b}{c}\n$$\n")
    code, out, _ = run(["--width", "20", doc])
    check("выключная формула: дробь с чертой, по центру строки",
          code == 0 and out == "до\n\n       a + b\n      ───────\n         c\n", repr(out))
    code, out, _ = run(["--width", "20", "--math=source", doc])
    check("выключная формула с --math=source: блок исходника с отступом",
          code == 0 and out == "до\n\n    \\frac{a+b}{c}\n", repr(out))

    # 6) индексы: у всего индекса есть знаки Unicode — он знаками (b₁, yᵢ),
    #    хоть одного нет — запись `^`/`_` целиком (w^q); --ascii-indices —
    #    всегда запись, для шрифтов без знаков ⁴ и ᵢ. Выключная формула
    #    при этом остаётся картинкой: степень над базой, индекс под ней
    doc = os.path.join(tmp, "indices.md")
    open(doc, "w").write("Длина $w^{q}$, ширина $b_1$, высота $y_i$.\n\n$$\nx_i^2\n$$\n")
    code, out, _ = run(["--width", "20", doc])
    check("индексы: глиф есть — знак, нет — запись",
          code == 0 and out == "Длина w^q, ширина\nb₁, высота yᵢ.\n\n        xᵢ²\n", repr(out))
    code, out, _ = run(["--width", "20", "--ascii-indices", doc])
    check("--ascii-indices: всегда x^2 и y_1, выключная формула — картинка",
          code == 0 and out == "Длина w^q, ширина\nb_1, высота y_i.\n\n          2\n        x\n          i\n",
          repr(out))

    # 7) запись LaTeX: \(…\) — инлайн, \[…\] — блок; скобка с пробелом и
    #    литеральные скобки вокруг ссылки — текст; незакрытый \[ — линтер
    #    и автофикс ставят \]
    doc = os.path.join(tmp, "latex.md")
    open(doc, "w").write(
        "Значение \\(x^2 + y_1\\) здесь.\n"
        "\n"
        "\\[\n\\frac{a+b}{c}\n\\]\n"
        "\n"
        "Не формула: \\( x\\) и \\[x\\](y).\n"
    )
    code, out, _ = run(["--width", "20", doc])
    check("запись LaTeX: инлайн-формула нарисована строкой",
          code == 0 and out.startswith("Значение x² + y₁\nздесь.\n"), repr(out))
    check("запись LaTeX: блок \\[ … \\] — картинка по центру",
          "       a + b\n      ───────\n         c\n" in out, repr(out))
    check("запись LaTeX: пробел после скобки и скобки ссылки — текст",
          out.endswith("Не формула: ( x) и\n[x](y).\n"), repr(out))
    doc = os.path.join(tmp, "unclosed-bracket.md")
    open(doc, "w").write("\\[\nx\n")
    code, out, _ = run(["--lint", doc])
    check("линтер: незакрытый блок \\[ — error",
          code == 1 and out == "строка 1: [error] Незакрытый блок формулы (\\[)\n", repr(out))
    code, out, _ = run(["--fix", doc])
    check("--fix: незакрытому \\[ дописывается \\]",
          code == 0 and out == "\\[\nx\n\\]\n", repr(out))

    # 8) пробелы внутри выключных пар — симметрично для \[…\] и $$…$$: на
    #    отдельной строке — картинка, в абзаце с текстом — строкой. Инлайн в
    #    скобках — только вплотную; якорь ссылки действует и при пробелах
    doc = os.path.join(tmp, "spaced.md")
    picture = "       a + b\n      ───────\n         c\n"
    open(doc, "w").write("Энергия \\[ E = mc^2 \\] и импульс $$ p = mv $$ в тексте.\n")
    code, out, _ = run(["--no-wrap", doc])
    check("выключная пара с пробелами в абзаце — строкой: и \\[…\\], и $$…$$",
          code == 0 and out == "Энергия E = mc² и импульс p = mv в тексте.\n", repr(out))
    open(doc, "w").write("до\n\n\\[ \\frac{a+b}{c} \\]\n\n$$ \\frac{a+b}{c} $$\n")
    code, out, _ = run(["--width", "20", doc])
    check("выключная пара с пробелами на отдельной строке — картинка, оба вида",
          code == 0 and out == "до\n\n" + picture + "\n" + picture, repr(out))
    open(doc, "w").write("\\[ \\frac{a+b}{c}\n\\]\n")
    code, out, _ = run(["--width", "20", doc])
    check("блок \\[…\\]: формула на строке открывателя, закрывающая — на следующей",
          code == 0 and out == picture, repr(out))
    open(doc, "w").write("Не формула: \\( x \\) и \\[ x \\](y).\n")
    code, out, _ = run(["--no-wrap", doc])
    check("с пробелом после \\( и скобки ссылки — текст, как и без пробелов внутри",
          code == 0 and out == "Не формула: ( x ) и [ x ](y).\n", repr(out))
    open(doc, "w").write("a $$ $$ b\n\nЦена $$ за штуку\n")
    code, out, _ = run(["--lint", doc])
    check("линтер: пустая пара $$ $$ молчит, одиночный $$ с пробелом без пары — warn",
          code == 0 and out == "строка 3: [warn] Незакрытый разделитель формулы ($)\n", repr(out))

    # 9) закрытая пара, пересёкшая строки абзаца, — блок, и абзац рвётся
    #    вокруг неё; доллары и скобки ведут себя одинаково. Незакрытая —
    #    как в 0.7.0
    open(doc, "w").write("до\n\n$$\\frac{a+b}{c}\n$$\n\nпосле\n")
    code, out, _ = run(["--width", "20", doc])
    check("пара $$ с формулой на строке открывателя — блок, как \\[…\\]",
          code == 0 and out == "до\n\n" + picture + "\nпосле\n", repr(out))
    open(doc, "w").write("До.\n$$ x\n y $$\nПосле.\n")
    code, out, _ = run(["--width", "20", doc])
    check("пара $$ на нескольких строках внутри абзаца — блок, абзац разорван",
          code == 0 and out == "До.\n\n         xy\n\nПосле.\n", repr(out))
    code, out, _ = run(["--width", "20", "--math=source", doc])
    check("--math=source: такая пара — блок исходника с отступом, без $$",
          code == 0 and out == "До.\n\n    x\n    y\n\nПосле.\n", repr(out))
    open(doc, "w").write("$$x$$ текст $$y$$\n")
    code, out, _ = run(["--no-wrap", doc])
    check("две пары $$…$$ в одной строке с текстом — две инлайн-формулы",
          code == 0 and out == "x текст y\n", repr(out))
    open(doc, "w").write("$$x = 1\n$$\n")
    code, out, _ = run(["--lint", doc])
    check("линтер: закрытая пара $$ на двух строках — без находок",
          code == 0 and out == "", repr(out))
    open(doc, "w").write("$$\nx = 1\n")
    code, out, _ = run(["--lint", doc])
    check("линтер: блок $$ без закрывающей — error, как в 0.7.0",
          code == 1 and out == "строка 1: [error] Незакрытый блок формулы ($$)\n", repr(out))

    # 10) диаграммы mermaid: блок-схема в заборе ```mermaid нарисована знаками
    #     псевдографики — фигуры узлов, стрелки, подписи рёбер; рамки и линии
    #     приглушены, подписи — курсивом. Не влезла слева направо — рисуется
    #     сверху вниз; не влезла и так, другой тип, сломанная схема — исходник,
    #     как любой блок кода. --mermaid=source — всегда исходник. HTML, линтер
    #     и автофикс забор не трогают: для парсера это блок кода
    doc = os.path.join(tmp, "mermaid.md")
    open(doc, "w").write(
        "```mermaid\n"
        "flowchart TD\n"
        "    S([Start]) --> C{OK?}\n"
        "    C -->|yes| P[Process]\n"
        "    C -->|no| E([Error])\n"
        "    P --> D[(Store)]\n"
        "```\n"
    )
    picture = (
        "                 ╭─────╮\n"
        "                ( Start )\n"
        "                 ╰──┬──╯\n"
        "                    │\n"
        "                    │\n"
        "                ╱───▼───╲\n"
        "               ╱         ╲\n"
        "               <   OK?   >\n"
        "               ╲         ╱\n"
        "                ╲┬─────┬╱\n"
        "                 │ yes │ no\n"
        "                 │     ╰───╮\n"
        "                 │         │\n"
        "        ┌────────▼┐     ╭──▼──╮\n"
        "        │ Process │    ( Error )\n"
        "        └────┬────┘     ╰─────╯\n"
        "             │\n"
        "             │\n"
        "          ╭──▼──╮\n"
        "         ╭┘     └╮\n"
        "         │ Store │\n"
        "         ╰┐     ┌╯\n"
        "          ╰─────╯\n"
    )
    code, out, _ = run(["--color=text", "--width", "40", doc])
    check("mermaid: блок-схема нарисована — фигуры узлов, по центру, без escape-байтов",
          code == 0 and out == picture, repr(out))
    code, out, _ = run(["--color=always", "--width", "40", doc])
    styled = re.findall(r"\x1b\[([0-9;]*)m([^\x1b]*)", out)
    # пикселями: линии и штрихи — цветом точки (38;2, подложки 48;2 нет —
    # фон клетки не заливается), подписи рёбер — курсивом, текст узлов —
    # без стиля. Курсив проверяется отдельно от точек
    braille = any("38;2;" in sgr and any("\u2800" <= c <= "\u28ff" for c in part)
                  for sgr, part in styled)
    italic = [part for sgr, part in styled
              if "3" in sgr.split(";") and part.strip() in ("yes", "no")]
    check("mermaid: линии точками цветом, подписи рёбер — курсивом",
          code == 0
          and braille
          and any(part.strip() == "yes" for part in italic)
          and any(part.strip() == "no" for part in italic)
          # текст узла — без жирного и курсива
          and all(("Process" not in part)
                  or not {"1", "3"} & set(sgr.split(";")) for sgr, part in styled), repr(styled[:12]))
    flags = ["--color=text", "--width", "40"]
    code, out, _ = run(flags + ["--mermaid=source", doc])
    check("mermaid: --mermaid=source — исходник блоком кода",
          code == 0 and out.startswith("    flowchart TD\n        S([Start]) --> C{OK?}\n")
          and "┌" not in out, repr(out))
    check("mermaid: --mermaid source — то же, что --mermaid=source",
          code == 0 and run(flags + ["--mermaid", "source", doc])[1] == out)
    code, _, err = run(["--mermaid=foo", doc])
    check("mermaid: неизвестный режим — ошибка использования",
          code == 1 and "--mermaid" in err, repr(err))
    # горизонтальная схема: 22 клетки; в 12 — повёрнута, в 7 — исходник
    doc = os.path.join(tmp, "mermaid-lr.md")
    open(doc, "w").write("```mermaid\ngraph LR\n  A[Alpha] --> B[Beta]\n```\n")
    code, out, _ = run(["--color=text", "--width", "40", doc])
    check("mermaid: слева направо — источник слева от цели",
          code == 0 and "│ Alpha ├────► Beta  │" in out, repr(out))
    code, out, _ = run(["--color=text", "--width", "12", doc])
    check("mermaid: не влезла слева направо — нарисована сверху вниз",
          code == 0 and "┌───▼───┐" in out and "│ Alpha │" in out and "├" not in out, repr(out))
    code, out, _ = run(["--color=text", "--width", "7", doc])
    check("mermaid: не влезла и сверху вниз — исходник",
          code == 0 and "    graph LR\n" in out, repr(out))
    # другой тип и сломанная схема — исходник; незакрытый забор — линтер
    # считает его, как любой блок кода
    doc = os.path.join(tmp, "mermaid-other.md")
    open(doc, "w").write("```mermaid\nsequenceDiagram\n  A->>B: Hi\n```\n")
    code, out, _ = run(["--color=text", "--width", "40", doc])
    # sequenceDiagram рисуется: рамки участников, сообщение, имена сверху
    # и снизу (позитивная проверка вместо прежней «исходник»)
    check("mermaid: диаграмма последовательности — участники и сообщение",
          code == 0
          and out.count("│ A  │") == 2
          and out.count("│ B  │") == 2
          and "Hi" in out
          and "───" in out, repr(out))
    doc = os.path.join(tmp, "mermaid-unknown.md")
    open(doc, "w").write("```mermaid\nunknownDiagram\n  A --> B\n```\n")
    code, out, _ = run(["--color=text", "--width", "40", doc])
    check("mermaid: тип, который не рисуется — исходник",
          code == 0 and "    unknownDiagram\n      A --> B\n" in out, repr(out))
    open(doc, "w").write("```mermaid\nflowchart TD\n  A[Start\n```\n")
    code, out, _ = run(["--color=text", "--width", "40", doc])
    check("mermaid: сломанная схема — исходник, не ошибка",
          code == 0 and "    flowchart TD\n      A[Start\n" in out, repr(out))
    code, out, _ = run(["--mc", "--width", "40", os.path.join(tmp, "mermaid.md")])
    check("mermaid: --mc — картинка без escape-байтов",
          code == 0 and "\x1b" not in out and "<   OK?   >" in out and "( Error )" in out, repr(out[:80]))
    code, out, _ = run(["--html", os.path.join(tmp, "mermaid-lr.md")])
    check("mermaid: HTML — обычный блок кода с языком mermaid",
          code == 0 and out == '<pre><code class="language-mermaid">graph LR\n  A[Alpha] --&gt; B[Beta]\n</code></pre>\n', repr(out))
    code, out, _ = run(["--lint", os.path.join(tmp, "mermaid.md")])
    check("mermaid: линтер молчит на корректной схеме", code == 0 and out == "", repr(out))
    code, out, _ = run(["--fix", os.path.join(tmp, "mermaid.md")])
    check("mermaid: автофикс не трогает схему", code == 0 and out == open(os.path.join(tmp, "mermaid.md")).read())

    shutil.rmtree(tmp, ignore_errors=True)
    ok = all(results.values())
    print("%d/%d" % (sum(results.values()), len(results)))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
