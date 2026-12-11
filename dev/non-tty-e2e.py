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

    # 5) формулы: закрывающий `$` — первая же серия после открывающего.
    #    Формула, не закрывшаяся на своём долларе, не проглатывает цены,
    #    соседний текст и следующую формулу; линтер объясняет, почему формула
    #    «с пробелом» не распознана; --fix не заглядывает внутрь формулы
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
    # стилизованный отрезок — текст от открывающей SGR до следующей
    styled = re.findall(r"\x1b\[[0-9;]*m([^\x1b]*)", out)
    check("формула: цветом выделена только формула, не цены и текст вокруг",
          code == 0 and "$x + y$" in styled and all("и $10" not in part for part in styled))
    code, out, _ = run(["--lint", doc])
    check("линтер: формула с пробелом перед закрывающим `$` — сказано почему",
          code == 0 and out == "строка 3: [warn] Формула не распознана: перед закрывающим `$` стоит пробел\n")
    code, out, _ = run(["--fix", doc])
    check("--fix: кавычка внутри формулы не добирается", code == 0 and out == source)

    shutil.rmtree(tmp, ignore_errors=True)
    ok = all(results.values())
    print("%d/%d" % (sum(results.values()), len(results)))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
