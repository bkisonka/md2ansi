//! Терминал как устройство (md2ansi --tui): raw-режим, размер, SIGWINCH,
//! ожидание ввода, отчёт мыши.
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

/// Отчёт мыши терминала — редактору: клики (режим 1000) координатами SGR
/// (режим 1006). Прежде снимаются режимы движения (1002, 1003), которые мог
/// оставить включёнными родитель: mc перед внешней командой выключает свои
/// сам, но рассчитывать на это нельзя.
pub const MOUSE_ON: &str = "\x1b[?1002l\x1b[?1003l\x1b[?1000h\x1b[?1006h";

/// Мышь — назад терминалу. Без этого после выхода терминал остался бы
/// в режиме мыши и не выделял бы текст перетаскиванием.
pub const MOUSE_OFF: &str = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l";

// nfds_t у poll по ABI платформы: Darwin — unsigned int, Linux — unsigned long.
// u64 на Mac работал лишь потому, что вызовы передавали 1, — малendianness
#[cfg(target_os = "macos")]
type Nfds = std::os::raw::c_uint;
#[cfg(not(target_os = "macos"))]
type Nfds = std::os::raw::c_ulong;

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn poll(fds: *mut PollFd, nfds: Nfds, timeout: i32) -> i32;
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

    /// Вернуть терминал в исходное состояние: параметры устройства и экран.
    /// Владелец сеанса (запустивший --tui) — единственный, кто трогает экран:
    /// вложенный restore() раньше уводил альтернативный экран у всей сессии
    pub fn restore(&self) {
        self.restore_device();
        leave_screen();
    }

    /// Вернуть только параметры устройства (raw-режим). Для обёрток CLI,
    /// которые экран не включали и потому не выключают
    pub fn restore_device(&self) {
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
    }
}

/// Уйти с альтернативного экрана: мышь — терминалу, курсор — показать. Один
/// путь для нормального выхода и для паники, чтобы последовательности не
/// разошлись.
fn leave_screen() {
    let mut out = String::from(MOUSE_OFF);
    out.push_str("\x1b[?1049l\x1b[?25h");
    let _ = io::stdout().write_all(out.as_bytes());
    let _ = io::stdout().flush();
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

/// Терминал для запросов метрик (размер клетки, цвет фона). Ответы читаются
/// из stdin, если он терминал; иначе — из /dev/tty, и только когда вывод
/// идёт в тот же терминал: читать ответы из потока Markdown и писать
/// запросы в него нельзя
pub struct QueryTty {
    /// Some — /dev/tty (им владеем, stdin занят документом); None — stdin
    file: Option<File>,
}

impl QueryTty {
    pub fn open() -> Option<Self> {
        if io::stdin().is_terminal() {
            return Some(Self { file: None });
        }
        // stdin — труба (Markdown): терминал годится, только если вывод в нём же
        if !io::stdout().is_terminal() {
            return None;
        }
        Some(Self {
            file: Some(File::open("/dev/tty").ok()?),
        })
    }

    fn fd(&self) -> i32 {
        use std::os::unix::io::AsRawFd;
        self.file.as_ref().map_or(0, |f| f.as_raw_fd())
    }

    fn write(&mut self, s: &[u8]) -> bool {
        let r = match &mut self.file {
            Some(f) => f.write_all(s),
            None => io::stdout().write_all(s).and_then(|_| io::stdout().flush()),
        };
        r.is_ok()
    }

    fn read(&mut self, buf: &mut Vec<u8>) -> bool {
        use std::io::Read;
        let mut chunk = [0u8; 256];
        let r = match &mut self.file {
            Some(f) => f.read(&mut chunk),
            None => io::stdin().read(&mut chunk),
        };
        match r {
            Ok(0) => false,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                true
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => true,
            Err(_) => false,
        }
    }
}

/// Полный ответ на запрос размера клетки (`ESC [ 6 ; H ; W t`) в буфере:
/// (начало, конец — exclusive, (ширина, высота)). Дробление между чтениями
/// поддерживается: извлекается только дописавшийся отчёт
fn find_cell_reply(buf: &[u8]) -> Option<(usize, usize, (u16, u16))> {
    let start = buf.windows(4).position(|w| w == b"\x1b[6;")?;
    let mut i = start + 4;
    while i < buf.len() && (buf[i].is_ascii_digit() || buf[i] == b';') {
        i += 1;
    }
    if buf.get(i) != Some(&b't') {
        return None;
    }
    let body = &buf[start + 4..i];
    let mut it = body.split(|&b| b == b';');
    let h: u16 = std::str::from_utf8(it.next()?).ok()?.parse().ok()?;
    let w: u16 = std::str::from_utf8(it.next()?).ok()?.parse().ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    Some((start, i + 1, (w, h)))
}

/// Компонента цвета `rgb:` отчёта: от 1 до 4 hex-цифр, приведение к 0..=255
/// с округлением. Срез по байтам ответа — from_utf8_lossy вставляет U+FFFD
/// и сдвигает смещения внутрь многобайтового знака
fn rgb_component(h: &[u8]) -> Option<u8> {
    if !(1..=4).contains(&h.len()) || !h.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let s = std::str::from_utf8(h).ok()?;
    let value = u32::from_str_radix(s, 16).ok()?;
    let max = (1u32 << (4 * h.len())) - 1;
    Some(((value * 255 + max / 2) / max) as u8)
}

/// Полный ответ на запрос фона (`OSC 11 ; rgb:…` с BEL или ST) в буфере:
/// (начало, конец — exclusive, (r, g, b))
fn find_background_reply(buf: &[u8]) -> Option<(usize, usize, (u8, u8, u8))> {
    let start = buf.windows(5).position(|w| w == b"\x1b]11;")?;
    let mut i = start + 5;
    // end — где начинается терминатор: BEL (1 байт) или ST (ESC \ — 2 байта)
    let end = loop {
        if i >= buf.len() {
            return None; // ещё не дописался
        }
        if buf[i] == 0x07 {
            break i;
        }
        if buf[i] == 0x1b && buf.get(i + 1) == Some(&b'\\') {
            break i;
        }
        i += 1;
    };
    let term_len = if buf[end] == 0x07 { 1 } else { 2 };
    let body = &buf[start + 5..end];
    let rgb = body.strip_prefix(b"rgb:")?;
    let mut it = rgb.split(|&b| b == b'/');
    let r = rgb_component(it.next()?)?;
    let g = rgb_component(it.next()?)?;
    let b = rgb_component(it.next()?)?;
    Some((start, end + term_len, (r, g, b)))
}

/// Извлечь из общего входного буфера полный ответ о размере клетки — если
/// он там есть. Съедается ровно отчёт: клавиши до и после остаются в буфере.
/// None — ответа ещё нет (дробится между чтениями или не пришёл вовсе)
pub fn take_cell_reply(buf: &mut Vec<u8>) -> Option<(u16, u16)> {
    let (start, end, cell) = find_cell_reply(buf)?;
    buf.drain(start..end);
    Some(cell)
}

/// То же для ответа о цвете фона
pub fn take_background_reply(buf: &mut Vec<u8>) -> Option<(u8, u8, u8)> {
    let (start, end, rgb) = find_background_reply(buf)?;
    buf.drain(start..end);
    Some(rgb)
}

/// Запрос размера клетки: команда пишется в терминал, ответ дописывается в
/// общий буфер `buf` и извлекается из него. `deadline` — один абсолютный
/// срок на весь запрос: терминал без ответа не вешает программу, а
/// запоздавший ответ разбирается как служебное событие сессии
pub fn query_cell(
    buf: &mut Vec<u8>,
    q: &mut QueryTty,
    deadline: std::time::Instant,
) -> Option<(u16, u16)> {
    if !q.write(b"\x1b[16t") {
        return None;
    }
    loop {
        if let Some(cell) = take_cell_reply(buf) {
            return Some(cell);
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let left = deadline
            .duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if !wait_input_on(q.fd(), left) {
            return None;
        }
        if !q.read(buf) {
            return None;
        }
    }
}

/// То же для цвета фона
pub fn query_background(
    buf: &mut Vec<u8>,
    q: &mut QueryTty,
    deadline: std::time::Instant,
) -> Option<(u8, u8, u8)> {
    if !q.write(b"\x1b]11;?\x1b\\") {
        return None;
    }
    loop {
        if let Some(rgb) = take_background_reply(buf) {
            return Some(rgb);
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let left = deadline
            .duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if !wait_input_on(q.fd(), left) {
            return None;
        }
        if !q.read(buf) {
            return None;
        }
    }
}

/// Размер клетки в пикселях для CLI: сама включает raw-режим и возвращает
/// только его — экран CLI не включала и не выключает. Ответы — в отдельном
/// буфере: сессии здесь нет, задержавшиеся клавиши нечему читать
pub fn probe_cell_pixels() -> Option<(u16, u16)> {
    let tty = Tty::enable().ok()?;
    let r = QueryTty::open().and_then(|mut q| {
        let mut buf = Vec::new();
        query_cell(&mut buf, &mut q, std::time::Instant::now() + QUERY_TIMEOUT)
    });
    tty.restore_device();
    r
}

/// Цвет фона терминала для CLI: как `probe_cell_pixels`
pub fn probe_background_color() -> Option<(u8, u8, u8)> {
    let tty = Tty::enable().ok()?;
    let r = QueryTty::open().and_then(|mut q| {
        let mut buf = Vec::new();
        query_background(&mut buf, &mut q, std::time::Instant::now() + QUERY_TIMEOUT)
    });
    tty.restore_device();
    r
}

/// срок ожидания ответа терминала на запрос метрики
const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(150);

/// Ждать ввода на stdin до `timeout_ms` (отрицательное — бессрочно).
/// false — ввода нет: истёк таймаут или пришёл сигнал (SIGWINCH прерывает
/// poll, в отличие от read: перерисовка при сжатии окна не ждёт клавиши)
pub fn wait_input(timeout_ms: i32) -> bool {
    wait_input_on(0, timeout_ms)
}

/// То же на произвольном файловом дескрипторе (/dev/tty при Markdown в stdin)
pub fn wait_input_on(fd: i32, timeout_ms: i32) -> bool {
    let mut fds = PollFd {
        fd,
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
        leave_screen();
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

#[cfg(test)]
mod reply_tests {
    use super::*;

    /// T02: полный ответ извлекается из буфера с мусором вокруг; клавиши
    /// остаются на месте
    #[test]
    fn cell_reply_is_extracted_from_shared_buffer() {
        let mut buf = b"X".to_vec();
        buf.extend_from_slice(b"\x1b[6;18;9t");
        buf.extend_from_slice(b"Y");
        assert_eq!(take_cell_reply(&mut buf), Some((9, 18)));
        assert_eq!(buf, b"XY".to_vec(), "клавиши до и после ответа на месте");
        // недописанный — ждёт
        let mut buf = b"\x1b[6;18".to_vec();
        assert_eq!(take_cell_reply(&mut buf), None);
        // дробление между чтениями
        let mut buf = b"\x1b[6;1".to_vec();
        assert_eq!(take_cell_reply(&mut buf), None);
        buf.extend_from_slice(b"0;24t");
        assert_eq!(take_cell_reply(&mut buf), Some((24, 10)));
        // мусор до ответа — съедается только ответ
        let mut buf = b"a\x1b[Ab\x1b[6;5;7t".to_vec();
        assert_eq!(take_cell_reply(&mut buf), Some((7, 5)));
        assert_eq!(buf, b"a\x1b[Ab".to_vec());
        // нулевые величины не годятся
        let mut buf = b"\x1b[6;0;9t".to_vec();
        assert_eq!(take_cell_reply(&mut buf), None);
    }

    /// T11: компоненты rgb любой длины приводятся к 0..=255 с округлением
    #[test]
    fn background_reply_scales_short_components() {
        assert_eq!(rgb_component(b"f"), Some(255));
        assert_eq!(rgb_component(b"0"), Some(0));
        assert_eq!(
            rgb_component(b"80"),
            Some(128),
            "0x80 → 128 (с округлением)"
        );
        assert_eq!(rgb_component(b"800"), Some(128), "0x800/0xFFF → 128");
        assert_eq!(rgb_component(b"1111"), Some(17), "0x1111/0xFFFF → 17");
        assert_eq!(rgb_component(b"zz"), None);
        assert_eq!(rgb_component(b""), None);
        assert_eq!(rgb_component(b"11111"), None);
    }

    /// T02: ответ фона с BEL и со ST извлекается целиком, клавиши вокруг целы
    #[test]
    fn background_reply_is_extracted_from_shared_buffer() {
        let mut buf = b"K".to_vec();
        buf.extend_from_slice(b"\x1b]11;rgb:1111/1111/1111\x1b\\");
        buf.extend_from_slice(b"L");
        assert_eq!(take_background_reply(&mut buf), Some((17, 17, 17)));
        assert_eq!(buf, b"KL".to_vec());
        // BEL-терминатор
        let mut buf = b"\x1b]11;rgb:ffff/0/0\x07".to_vec();
        assert_eq!(take_background_reply(&mut buf), Some((255, 0, 0)));
        // недописанный — ждёт
        let mut buf = b"\x1b]11;rgb:1111/1111".to_vec();
        assert_eq!(take_background_reply(&mut buf), None);
        // U+FFFD в потоке не сбивает разбор по байтам
        let mut buf = vec![0xEF, 0xBF, 0xBD];
        buf.extend_from_slice(b"\x1b]11;rgb:11/22/33\x07");
        assert_eq!(take_background_reply(&mut buf), Some((17, 34, 51)));
    }
}
