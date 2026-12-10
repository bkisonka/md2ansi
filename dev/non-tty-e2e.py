#!/usr/bin/env python3
"""E2E: поведение --tui и CLI при не-tty stdin/stdout (сценарий «из скрипта»).

Закрывает сценарий «md2ansi --tui < /dev/null сыпется»: понятные
сообщения и коды выхода, и что обычные режимы при этом не сломаны.

Запуск: python3 -I dev/non-tty-e2e.py
"""
import os
import pty
import shutil
import subprocess
import sys
import tempfile
import time

BIN = os.path.expanduser("~/.local/bin/md2ansi")

results = {}


def check(name, ok):
    results[name] = ok
    print(("PASS " if ok else "FAIL ") + name)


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
        kwargs["stdin"] = open(os.devnull, "rb")
    elif stdin_mode == "empty":
        kwargs["input"] = b""  # stdin=PIPE + сразу EOF
    p = subprocess.run(**kwargs)
    if "stdin" in kwargs and kwargs["stdin"]:
        kwargs["stdin"].close()
    return p.returncode, p.stdout.decode("utf-8", "replace"), p.stderr.decode("utf-8", "replace")


def run_pty_stdout(args, stdin_devnull=True, cwd=None):
    """stdout — pty (терминал), stdin — /dev/null. Возвращает (код, текст)."""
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
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 65536)
            except OSError:
                break
            if not d:
                break
            buf.extend(d)
    alive = True
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        alive = False
    if alive:
        try:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        except (ProcessLookupError, ChildProcessError):
            pass
    os.close(fd)
    return 1 if alive else 0, bytes(buf).decode("utf-8", "replace")


import select
import signal
import time


def main():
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

    # 2) stdout перенаправлен (пайп/mc %view) — stdout-сообщение
    code, out, err = run(["--tui", doc])
    msg = (out + err).replace("\r", "")
    check("--tui | пайп: exit 1", code == 1)
    check("--tui | пайп: сообщение про stdout", "stdout" in msg and "терминал" in msg)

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

    shutil.rmtree(tmp, ignore_errors=True)
    ok = all(results.values())
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
