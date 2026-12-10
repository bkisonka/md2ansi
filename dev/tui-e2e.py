#!/usr/bin/env python3
"""E2E-проверка --tui: mc-подобный прогон в pty.

Проверяет: старт (две панели + статус), набор текста с живым превью,
стрелки, Ctrl+S с записью на диск, двойной Ctrl+Q с предупреждением.

Запуск: python3 dev/tui-e2e.py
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

HOME_TEST = "/tmp/md2ansi-tui-test"
BIN = os.path.expanduser("~/.local/bin/md2ansi")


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
    os.write(fd, seq)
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


def main():
    shutil.rmtree(HOME_TEST, ignore_errors=True)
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
    results["статус: счётчик линта (|нет после #)"] = "проблем" in frame1[-2000:]

    # стрелка вверх и home — навигация
    key(fd, buf, b"\x1bOA", 0.4)
    key(fd, buf, b"\x1b[1~", 0.4)

    # Ctrl+S — сохранить
    key(fd, buf, b"\x13", 0.8)
    frame2 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+S: статус «сохранено»"] = "сохранено" in frame2[-800:]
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
    results["Ctrl+Q грязный: предупреждение"] = "несохранённые" in frame3[-900:]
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
    results["Ctrl+O: диалог открыт"] = "открыть файл" in frame4[-3000:]
    results["Ctrl+O: фильтр .md подставлен"] = "фильтр:" in frame4[-3000:] and ".md" in frame4[-3000:]
    results["Ctrl+O: не-md скрыт"] = "картинка.txt" not in frame4[-3000:]
    results["Ctrl+O: авто-раскрытие заметок"] = "другая.md" in frame4[-3000:]
    key(fd, buf, b"\x1bOB" * 2, 0.4)              # к «другая.md»
    key(fd, buf, b"\r", 0.8)                      # открыть
    frame5 = bytes(buf).decode("utf-8", errors="replace")
    results["Ctrl+O: файл открыт"] = "открыто: другая.md" in frame5[-1200:] and "содержимое из дерева" in frame5[-2500:]
    if not results["Ctrl+O: файл открыт"]:
        print("--- frame5, что после Enter ---")
        print(repr(frame5[-700:]))
    results["Ctrl+O: диалог закрылся"] = "открыть файл" not in frame5[-800:]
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
    results["Ctrl+O: корень показан"] = "корень:" in frame6[-3000:]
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
    results["без файла: запрос имени"] = "сохранить как:" in frame7[-1100:]
    key(fd, buf, b"\r", 0.6)                       # пустой Enter → отмена
    frame8 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: отмена пустым Enter"] = "отменено" in frame8[-1100:]
    key(fd, buf, b"\x13", 0.6)                     # Ctrl+S снова
    key(fd, buf, "новый.md".encode(), 0.5)
    key(fd, buf, b"\r", 0.8)                       # сохранить
    frame9 = bytes(buf).decode("utf-8", errors="replace")
    results["без файла: сохранено под именем"] = "сохранено: новый.md" in frame9[-1100:]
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
    results["режимы: старт в правке"] = "ПРАВКА │" in phase and "1 # Режимы" in phase
    mark = len(buf)
    key(fd, buf, b"\x1b[15~", 0.8)                 # F5 → просмотр
    phase = phase_from(mark)
    results["режимы: F5 → просмотр"] = "ПРОСМОТР │" in phase
    results["режимы: сырой текст скрыт"] = "1 # Режимы" not in phase
    mark = len(buf)
    key(fd, buf, b"\x1b[B" * 3, 0.5)               # прокрутка вниз
    key(fd, buf, b"\x1b[6~", 0.5)                  # PgDn
    phase = phase_from(mark)
    results["режимы: прокрутка просмотра показывает низ"] = "абзац 14" in phase or "14" in phase
    mark = len(buf)
    key(fd, buf, b"\x12", 0.8)                     # Ctrl+R → правка
    phase = phase_from(mark)
    results["режимы: Ctrl+R → правка"] = "ПРАВКА │" in phase and "1 # Режимы" in phase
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

    ok = True
    for name, res in results.items():
        print(("PASS " if res else "FAIL ") + name)
        ok = ok and res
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
