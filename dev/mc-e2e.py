#!/usr/bin/env python3
"""E2E-проверка интеграции md2ansi с Midnight Commander на живой машине.

Запускает mc в псевдо-терминале, открывает тестовый .md по F3 и проверяет,
что просмотрщик показывает ANSI-рендер md2ansi (а не сырой markdown).

Подводные камни эмуляции клавиш (нашли опытным путём):
  - свежий mc ставит курсор на строку /.. (UP--DIR): перед F3 нужен Down;
  - mc включает application keypad mode: стрелки/F3 идут как \\EO-серии;
  - активной может оказаться правая панель: перед Down нужен Tab.

Запуск:  python3 dev/mc-e2e.py            # использует ~/.local/bin/md2ansi
Код 0 — рендер показан; код 1 — нет.
"""
import os
import pty
import shutil
import signal
import struct
import sys
import termios
import time
import fcntl
import select

HOME = "/tmp/mc-home"          # чистый дом mc — детерминированное состояние панелей
TESTDIR = "/tmp/mc-md-test"
BIN = os.path.expanduser("~/.local/bin/md2ansi")
USR_EXT = os.path.expanduser("~/.config/mc/mc.ext.ini")

DEMO = """# Заголовок

Абзац с **жирным** и `кодом`.

| Имя | Значение |
|:----|---------:|
| альфа | 1 |

- пункт списка

```js
var x = 42;
```
"""


def setup():
    shutil.rmtree(HOME, ignore_errors=True)
    os.makedirs(HOME + "/.config/mc")
    shutil.copy(USR_EXT, HOME + "/.config/mc/mc.ext.ini")
    shutil.rmtree(TESTDIR, ignore_errors=True)
    os.makedirs(TESTDIR)
    open(TESTDIR + "/demo.md", "w").write(DEMO)


def main():
    setup()
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(TESTDIR)
        os.environ["TERM"] = "xterm-256color"
        os.environ["HOME"] = HOME
        os.execvp("mc", ["mc"])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))

    buf = bytearray()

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

    def key(seq, pause=0.8):
        os.write(fd, seq)
        pump(pause)

    pump(3.0)                    # старт mc
    key(b"\t")                   # активная панель — левая
    key(b"\x1bOB")               # курсор вниз: /.. → demo.md
    key(b"\x1bOR", 3.0)          # F3 — просмотр через mc.ext.ini
    try:
        key(b"\x1b[21~", 1.0)    # F10 — закрыть просмотрщик
        key(b"\x1b[21~", 1.0)    # F10 — выход из mc
        key(b"y", 1.0)           # «Yes» в диалоге выхода, если он появился
    except OSError:
        pass
    try:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    except (ProcessLookupError, ChildProcessError):
        pass
    try:
        os.close(fd)
    except OSError:
        pass

    text = bytes(buf).decode("utf-8", errors="replace")
    # смотрим только то, что после старта панелей
    after_start = text[3000:]

    checks = {
        "mc запустился, demo.md видна": "demo.md" in text,
        "рендер: «Заголовок»": "Заголовок" in after_start,
        "рендер: «пункт списка»": "пункт списка" in after_start,
        "рендер: код «var x = 42»": "var x = 42" in after_start,
        "рендер: таблица (│ и Имя)": "│" in after_start and "Имя" in after_start,
        "рендер: цвет (SGR после F3)": "\x1b[" in after_start,
        "сырой markdown (```) не показан": "```" not in after_start,
        "сырое «| Имя |» не показано": "| Имя" not in after_start,
    }
    ok = all(checks.values())
    for name, res in checks.items():
        print(("PASS " if res else "FAIL ") + name)
    i = after_start.find("Заголовок")
    if i >= 0:
        print("--- фрагмент экрана просмотрщика ---")
        print(repr(after_start[max(0, i - 40): i + 300]))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
