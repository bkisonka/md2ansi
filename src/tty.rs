//! Терминал как устройство (md2ansi --tui): raw-режим, размер, SIGWINCH,
//! ожидание ввода.
//!
//! Ethos «без крейтов»: tcgetattr/tcsetattr не используются (раскладки
//! termios у macOS и Linux разные) — raw-режим через дочерний `stty`
//! с сохранением состояния `stty -g`; размер — `stty size` (редко);
//! signal()/poll() — уже слинкованная libc через extern "C"-объявления
//! (обработчик SIGWINCH только взводит AtomicBool — async-signal-safe).

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

static RESIZED: AtomicBool = AtomicBool::new(false);

const SIGWINCH: i32 = 28; // одинаков на macOS и Linux

/// Минимальный терминал, в котором TUI запускается. Меньше — правка
/// невозможна; но уже запущенный редактор при сжатии окна не бросает буфер.
pub const MIN_ROWS: usize = 6;
pub const MIN_COLS: usize = 20;

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
}

/// struct pollfd: одинаковое ABI на macOS и Linux (int, short, short).
#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x001;

extern "C" fn on_winch(_sig: i32) {
    RESIZED.store(true, Ordering::SeqCst);
}

pub struct Tty {
    /// вывод `stty -g` на момент входа
    saved: Option<String>,
}

/// Ошибка подготовки терминала.
pub type TtyResult<T> = Result<T, String>;

impl Tty {
    /// Перевести tty в raw-режим (alternate screen включается отдельно).
    pub fn enable() -> TtyResult<Self> {
        // проверяем ДО stty: иначе наружу уедет «stty raw -echo не выполнился»,
        // не объясняющее пользователю ничего
        if !io::stdout().is_terminal() {
            return Err(
                "--tui нужен интерактивный терминал: stdout перенаправлен (труба/файл?) — \
                 для просмотра без терминала есть обычные режимы"
                    .into(),
            );
        }
        if !io::stdin().is_terminal() {
            return Err(
                "--tui нужен интерактивный терминал: stdin перенаправлен (</dev/null, пайп?) — \
                 редактор читает клавиатуру"
                    .into(),
            );
        }
        let saved = Command::new("stty")
            .arg("-g")
            .stdin(Stdio::inherit()) // stty читает настройки со своего stdin
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("stty: {e}"))?;
        let saved = String::from_utf8(saved.stdout)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        stty_raw()?;
        unsafe {
            // тип обработчика: usize-ABI функции signal() (без libc-крейта)
            let handler = on_winch as extern "C" fn(i32) as usize;
            signal(SIGWINCH, handler);
        }
        Ok(Self { saved })
    }

    /// Был ли SIGWINCH с последней проверки (и сбросить флаг).
    pub fn took_resize(&self) -> bool {
        RESIZED.swap(false, Ordering::SeqCst)
    }

    /// Размер терминала (строки, колонки) из `stty size` — какой есть.
    pub fn size() -> TtyResult<(usize, usize)> {
        let out = Command::new("stty")
            .arg("size")
            .stdin(Stdio::inherit())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("stty size: {e}"))?;
        parse_size(&out.stdout)
    }

    /// Вернуть терминал в исходное состояние.
    pub fn restore(&self) {
        match &self.saved {
            Some(s) => {
                let _ = Command::new("stty").arg(s).stderr(Stdio::null()).status();
            }
            None => {
                let _ = Command::new("stty")
                    .arg("sane")
                    .stderr(Stdio::null())
                    .status();
            }
        }
        let _ = io::stdout().write_all(b"\x1b[?1049l\x1b[?25h");
        let _ = io::stdout().flush();
    }
}

/// (строки, колонки) из вывода `stty size`.
fn parse_size(out: &[u8]) -> TtyResult<(usize, usize)> {
    let s = String::from_utf8_lossy(out);
    let mut parts = s.split_whitespace().map(str::parse::<usize>);
    let rows = parts
        .next()
        .ok_or("stty size: пусто")?
        .map_err(|_| "stty size: не число")?;
    let cols = parts
        .next()
        .ok_or("stty size: одна величина")?
        .map_err(|_| "stty size: не число")?;
    Ok((rows, cols))
}

/// Ширина (в колонках) настоящего терминала процесса — через /dev/tty, даже
/// когда stdin/stdout — трубы: так mc запускает команды `%view`, не передавая
/// ширину своего просмотрщика. None — управляющего терминала нет.
pub fn terminal_cols() -> Option<usize> {
    let tty = File::open("/dev/tty").ok()?;
    let out = Command::new("stty")
        .arg("size")
        .stdin(tty)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let (_, cols) = parse_size(&out.stdout).ok()?;
    (cols > 0).then_some(cols)
}

/// Ждать ввода на stdin до `timeout_ms` (отрицательное — бессрочно).
/// false — ввода нет: истёк таймаут или пришёл сигнал (SIGWINCH прерывает
/// poll, в отличие от read: перерисовка при сжатии окна не ждёт клавиши).
pub fn wait_input(timeout_ms: i32) -> bool {
    let mut fds = PollFd {
        fd: 0,
        events: POLLIN,
        revents: 0,
    };
    // poll читает ровно один элемент; указатель валиден всё время вызова
    let rc = unsafe { poll(&mut fds, 1, timeout_ms) };
    rc > 0 && fds.revents & POLLIN != 0
}

fn stty_raw() -> TtyResult<()> {
    let st = Command::new("stty")
        .arg("raw")
        .arg("-echo")
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("stty raw: {e}"))?;
    if !st.success() {
        return Err("stty raw -echo не выполнился".into());
    }
    Ok(())
}

/// Guard: restore() гарантированно зовётся и при панике.
pub struct RestoreOnDrop(pub Tty);

impl Drop for RestoreOnDrop {
    fn drop(&mut self) {
        self.0.restore();
    }
}

/// Установить panic-hook, возвращающий терминал в норму перед печатью паники.
pub fn install_panic_hook() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = Command::new("stty")
            .arg("sane")
            .stderr(Stdio::null())
            .status();
        let _ = io::stdout().write_all(b"\x1b[?1049l\x1b[?25h");
        let _ = io::stdout().flush();
        hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_parsing() {
        assert_eq!(parse_size(b"30 120\n"), Ok((30, 120)));
        assert_eq!(parse_size(b"24 80"), Ok((24, 80)));
        assert!(parse_size(b"").is_err());
        assert!(parse_size(b"30\n").is_err());
        assert!(parse_size(b"x y\n").is_err());
    }
}
