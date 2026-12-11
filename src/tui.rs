//! TUI (md2ansi --tui): слева — буфер правки, справа — живой ANSI-рендер.
//!
//! Принципы: один write() на кадр (без мерцания), ререндер превью на каждую
//! правку (парсер тотален и быстр), превью следует за курсором пропорционально,
//! Ctrl+S — сохранить, Ctrl+Q — выйти (второй раз — без сохранения).
//! Строки длиннее панели правки переносятся по словам по её ширине: буфер
//! хранит логические строки и курсор в символах, а экранные строки и цель
//! вертикального движения (в клетках) считает этот модуль.
//!
//! Цикл событий ждёт ввода через poll: SIGWINCH прерывает ожидание, поэтому
//! размер обновляется сразу, а не после следующей клавиши. Все накопившиеся за
//! время пересчёта клавиши обрабатываются одним пакетом — один пересчёт превью
//! и один кадр на пакет (на больших документах пакет поглощает автоповтор).
//! Неполная последовательность в хвосте пакета (одиночный Esc, разорванный
//! UTF-8) ждёт продолжения не дольше ESC_TIMEOUT_MS и отбрасывается: иначе
//! «Esc, стрелка» вставляет в текст «OA».

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::ansi::{sgr_open, ColorMode, Profile, Style, RESET};
use crate::editor::Editor;
use crate::filetree::{Activate, FileTree};
use crate::input::{decode, read_more, Key};
use crate::lint::lint;
use crate::math::{MathMode, Scripts};
use crate::parser::MdParser;
use crate::render_terminal::{render, RenderOpts};
use crate::tty::{
    install_panic_hook, wait_input, RestoreOnDrop, Tty, TtyResult, MIN_COLS, MIN_ROWS,
};
use crate::width::{char_width, fit_to_width, str_width, tail_to_width};

fn trace() -> bool {
    std::env::var("MD2ANSI_TUI_TRACE").is_ok()
}

/// Сколько ждать продолжения недописанной последовательности (мс): за это время
/// терминал дописывает UTF-8-символ или CSI/SS3-серию, а одиночный Esc остаётся
/// одиночным.
const ESC_TIMEOUT_MS: u128 = 40;

const HINT: &str = "Ctrl+S — сохранить · Ctrl+O — открыть · Ctrl+Q — выход";

/// Режим TUI: правка (сплит) или просмотр (рендер на всю ширину).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Edit,
    View,
}

struct Tui {
    editor: Editor,
    path: Option<PathBuf>,
    /// концы строк открытого файла — воспроизводятся при сохранении
    eol: &'static str,
    dirty: bool,
    quit_pending: bool,
    parser: MdParser,
    lint_count: usize,
    /// строки превью — готовый ANSI на ширину панели
    preview: Vec<String>,
    /// верхняя видимая строка: для панели правки — экранная (логическая строка,
    /// номер её сегмента в переносе), для превью — строка рендера
    top: (usize, usize),
    pv_top: usize,
    /// клетка цели вертикального движения — от начала экранной строки курсора;
    /// None — цель берётся из текущего положения курсора
    goal: Option<usize>,
    rows: usize,
    cols: usize,
    /// сообщение в строке статуса (пустое — нет)
    status: String,
    status_warn: bool,
    profile: Profile,
    /// как рисовать формулы — те же `--math` и `--ascii-indices`, что у фильтра
    math: MathMode,
    scripts: Scripts,
    /// открытый файловый диалог (Ctrl+O)
    dialog: Option<FileTree>,
    /// Enter в диалоге при грязном буфере: второй Enter открывает без сохранения
    open_pending: bool,
    /// запрос имени при первом Ctrl+S без файла: Some(набранное имя)
    save_as: Option<String>,
    mode: Mode,
}

const DIVIDER: &str = "│";

/// Концы строк файла: определяются при загрузке и воспроизводятся при
/// сохранении. Буфер всегда хранит текст с \\n — иначе \\r из CRLF-файла
/// попадает в кадр и в позицию курсора.
fn detect_eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') {
        "\r"
    } else {
        "\n"
    }
}

pub fn run(path: &Option<PathBuf>, math: MathMode, scripts: Scripts) -> Result<(), String> {
    // без имени файла — пустой буфер: файл выбирается через Ctrl+O,
    // имя для сохранения спрашивается при первом Ctrl+S
    let (text, path) = match path {
        Some(p) => {
            let text = if p.exists() {
                fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?
            } else {
                String::new()
            };
            (text, Some(p.clone()))
        }
        None => (String::new(), None),
    };
    let eol = detect_eol(&text);
    let editor = Editor::new(&text.replace("\r\n", "\n").replace('\r', "\n"));

    let tty = Tty::enable()?;
    install_panic_hook();
    let guard = RestoreOnDrop(tty);

    // alternate screen, курсор приложений не трогаем, вставка-скобки выключена
    print!("\x1b[?1049h\x1b[?2004l\x1b[?1000l");
    io::stdout().flush().map_err(|e| e.to_string())?;

    let (rows, cols) = Tty::size()?;
    if rows < MIN_ROWS || cols < MIN_COLS {
        return Err(format!(
            "терминал слишком мал: {rows}x{cols} (нужно ≥ {MIN_ROWS}x{MIN_COLS})"
        ));
    }
    let profile = ColorMode::Auto.detect(io::stdout().is_terminal());
    let mut t = Tui {
        editor,
        path,
        eol,
        dirty: false,
        quit_pending: false,
        parser: MdParser::new(),
        lint_count: 0,
        preview: Vec::new(),
        top: (0, 0),
        pv_top: 0,
        goal: None,
        rows,
        cols,
        status: String::new(),
        status_warn: false,
        profile,
        math,
        scripts,
        dialog: None,
        open_pending: false,
        save_as: None,
        mode: Mode::Edit,
    };
    refresh_preview(&mut t);
    set_status(&mut t, HINT, false);
    event_loop(&mut t, &guard.0)
}

fn event_loop(t: &mut Tui, tty: &Tty) -> Result<(), String> {
    let mut inbuf: Vec<u8> = Vec::new();
    let mut partial_since: Option<Instant> = None;
    draw(t)?;
    loop {
        if tty.took_resize() {
            resize(t, Tty::size());
            // ширина панели изменилась — экранные строки пересобрались, окно
            // могло начаться с несуществующего сегмента
            clamp_scrolls(t);
            draw(t)?;
        }
        if inbuf.is_empty() {
            // poll прерывается сигналом (SIGWINCH): вернёмся наверх и обработаем
            if !wait_input(-1) {
                continue;
            }
        } else {
            // в буфере застряла недописанная последовательность
            let Some(since) = partial_since else {
                inbuf.clear();
                continue;
            };
            let elapsed = since.elapsed().as_millis();
            if elapsed >= ESC_TIMEOUT_MS || !wait_input((ESC_TIMEOUT_MS - elapsed) as i32) {
                inbuf.clear();
                partial_since = None;
                continue;
            }
        }
        if !read_more(&mut inbuf) {
            return Err("терминал закрыт — ввод больше недоступен".into());
        }
        let mut edited = false;
        while let Some((key, eaten)) = decode(&inbuf) {
            inbuf.drain(..eaten);
            if trace() {
                eprintln!("[ключ {key:?}] буфер={}", inbuf.len());
            }
            let was_pending = t.quit_pending;
            t.quit_pending = false;
            if t.save_as.is_some() {
                // запрос имени: любой другой ключ сбрасывает «ещё раз»-состояния
                save_as_key(t, key);
                continue;
            }
            if t.dialog.is_some() {
                dialog_key(t, key);
                continue;
            }
            match key {
                Key::Char(_) | Key::Tab | Key::Enter | Key::Backspace | Key::Delete
                    if t.mode == Mode::View => {}
                Key::Char(c) => {
                    t.editor.insert_char(c);
                    edited = true;
                }
                Key::Tab => {
                    t.editor.insert_str("    ");
                    edited = true;
                }
                Key::Enter => {
                    t.editor.enter();
                    edited = true;
                }
                Key::Backspace => {
                    edited = t.editor.backspace();
                }
                Key::Delete => {
                    edited = t.editor.delete();
                }
                Key::F5 | Key::Ctrl('r') => {
                    t.mode = if t.mode == Mode::Edit {
                        Mode::View
                    } else {
                        Mode::Edit
                    };
                    refresh_preview(t);
                    set_status(
                        t,
                        if t.mode == Mode::View {
                            "просмотр — F5 вернуться к правке"
                        } else {
                            "правка"
                        },
                        false,
                    );
                }
                Key::Up => {
                    if t.mode == Mode::View {
                        t.pv_top = t.pv_top.saturating_sub(1);
                    } else {
                        move_vertical(t, false, 1);
                    }
                }
                Key::Down => {
                    if t.mode == Mode::View {
                        t.pv_top = (t.pv_top + 1).min(t.preview.len().saturating_sub(1));
                    } else {
                        move_vertical(t, true, 1);
                    }
                }
                Key::Left => {
                    if t.mode == Mode::Edit {
                        t.editor.left();
                        t.goal = None;
                    }
                }
                Key::Right => {
                    if t.mode == Mode::Edit {
                        t.editor.right();
                        t.goal = None;
                    }
                }
                Key::Home => {
                    if t.mode == Mode::View {
                        t.pv_top = 0;
                    } else {
                        move_home(t);
                    }
                }
                Key::End => {
                    if t.mode == Mode::View {
                        t.pv_top = t.preview.len().saturating_sub(pane_h(t));
                    } else {
                        move_end(t);
                    }
                }
                Key::PageUp => {
                    if t.mode == Mode::View {
                        t.pv_top = t.pv_top.saturating_sub(pane_h(t));
                    } else {
                        move_vertical(t, false, pane_h(t));
                    }
                }
                Key::PageDown => {
                    if t.mode == Mode::View {
                        t.pv_top = (t.pv_top + pane_h(t)).min(t.preview.len().saturating_sub(1));
                    } else {
                        move_vertical(t, true, pane_h(t));
                    }
                }
                Key::Ctrl('s') => {
                    if t.path.is_none() {
                        // файла ещё нет: спрашиваем имя в строке статуса
                        t.save_as = Some(String::new());
                        set_status(t, "", false);
                    } else {
                        match save(t) {
                            Ok(()) => set_status(t, "сохранено", false),
                            Err(e) => set_status(t, &e, true),
                        }
                    }
                }
                Key::Ctrl('q') => {
                    if t.dirty && !was_pending {
                        t.quit_pending = true;
                        set_status(
                            t,
                            "есть несохранённые изменения — Ctrl+S сохранить или Ctrl+Q ещё раз для выхода",
                            true,
                        );
                    } else {
                        return Ok(());
                    }
                }
                Key::Ctrl('l') => resize(t, Tty::size()),
                Key::Ctrl('o') => {
                    // корень дерева — каталог открытого файла. Осторожно:
                    // при относительном имени «x.md» parent() даёт ПУСТОЙ путь,
                    // read_dir("") молча фейлится и дерево остаётся пустым —
                    // поэтому пустой parent заменяется на «.» и канонизируется
                    let raw_dir = t
                        .path
                        .as_ref()
                        .and_then(|p| p.parent())
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    let dir = fs::canonicalize(raw_dir).unwrap_or_else(|_| raw_dir.to_path_buf());
                    let mut tree = FileTree::build(&dir);
                    // фильтр сразу по расширению markdown
                    tree.set_filter(".md");
                    t.dialog = Some(tree);
                    t.open_pending = false;
                }
                _ => {}
            }
        }
        if edited {
            // сообщение статуса относилось к прошлому состоянию текста
            t.dirty = true;
            t.open_pending = false;
            t.goal = None;
            set_status(t, "", false);
            refresh_preview(t);
        }
        // кадр — после каждого пакета: перерисовка дешёвая, а чистая
        // навигация (стрелки/скролл) иначе не обновляет экран
        clamp_scrolls(t);
        draw(t)?;
        partial_since = if inbuf.is_empty() {
            None
        } else {
            Some(Instant::now())
        };
    }
}

/// Подстроиться под размер терминала. Слишком малый терминал редактор не
/// завершает — несохранённый буфер дороже: переживаем в минимальном окне.
fn resize(t: &mut Tui, size: TtyResult<(usize, usize)>) {
    match size {
        Ok((rows, cols)) => {
            if rows < MIN_ROWS || cols < MIN_COLS {
                set_status(
                    t,
                    &format!("терминал слишком мал ({rows}x{cols}) — увеличьте окно"),
                    true,
                );
            } else {
                set_status(t, "размер терминала обновлён", false);
            }
            t.rows = rows.max(MIN_ROWS);
            t.cols = cols.max(MIN_COLS);
            refresh_preview(t);
        }
        // размер недоступен — живём с прежним
        Err(_) => set_status(t, "не удалось узнать размер терминала", true),
    }
}

/// Клавиши запроса имени (Ctrl+S без файла): имя вводится в строке статуса,
/// Enter сохраняет в каталог запуска, пустой Enter — отмена.
fn save_as_key(t: &mut Tui, key: Key) {
    let Some(prompt) = t.save_as.as_mut() else {
        return;
    };
    match key {
        Key::Char(c) => prompt.push(c),
        Key::Backspace => {
            prompt.pop();
        }
        Key::Ctrl('q') => {
            // отмена: Ctrl+Q в запросе не выходит из редактора
            t.save_as = None;
            set_status(t, "сохранение отменено — Ctrl+S спросит имя снова", false);
        }
        Key::Enter => {
            let name = prompt.trim().to_string();
            t.save_as = None;
            if name.is_empty() {
                set_status(t, "сохранение отменено — имя пустое", true);
                return;
            }
            t.path = Some(PathBuf::from(&name));
            match save(t) {
                Ok(()) => set_status(t, &format!("сохранено: {name}"), false),
                Err(e) => set_status(t, &e, true),
            }
        }
        _ => {}
    }
}

/// Клавиши файлового диалога.
fn dialog_key(t: &mut Tui, key: Key) {
    let was_pending = t.open_pending;
    t.open_pending = false;
    let Some(dialog) = t.dialog.as_mut() else {
        return;
    };
    match key {
        Key::Ctrl('o') | Key::Ctrl('q') => {
            t.dialog = None;
            set_status(t, HINT, false);
        }
        Key::Up => dialog.move_up(),
        Key::Down => dialog.move_down(),
        Key::Home => dialog.move_home(),
        Key::End => dialog.move_end(),
        Key::Right => dialog.expand(),
        Key::Left => dialog.collapse(),
        Key::Char(c) => dialog.filter_push(c),
        Key::Backspace => dialog.filter_pop(),
        Key::Enter => match dialog.activate() {
            Activate::File(path) => {
                if t.dirty && !was_pending {
                    t.open_pending = true;
                    set_status(
                        t,
                        "есть несохранённые изменения — Enter ещё раз откроет без сохранения",
                        true,
                    );
                    return;
                }
                match load_file(t, &path) {
                    Ok(()) => {
                        t.dialog = None;
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        set_status(t, &format!("открыто: {name}"), false);
                    }
                    Err(e) => set_status(t, &e, true),
                }
            }
            // на «..» и на пустом дереве Enter ничего не открывает
            Activate::Rerooted | Activate::Nothing => {}
        },
        _ => {}
    }
}

/// Загрузить файл в буфер (из диалога).
fn load_file(t: &mut Tui, path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    t.eol = detect_eol(&text);
    t.editor = Editor::new(&text.replace("\r\n", "\n").replace('\r', "\n"));
    t.path = Some(path.to_path_buf());
    t.dirty = false;
    t.open_pending = false;
    t.top = (0, 0);
    t.pv_top = 0;
    t.goal = None;
    refresh_preview(t);
    Ok(())
}

/// Сохранить буфер с теми же концами строк, что были у файла.
fn save(t: &mut Tui) -> Result<(), String> {
    let Some(path) = &t.path else {
        return Err("файл не задан".into());
    };
    let text = t.editor.lines.join(t.eol);
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    t.dirty = false;
    Ok(())
}

fn set_status(t: &mut Tui, msg: &str, warn: bool) {
    t.status = msg.to_string();
    t.status_warn = warn;
}

fn pane_h(t: &Tui) -> usize {
    t.rows.saturating_sub(1).max(1)
}

/// Пересборка превью и счётчика линта из текущего текста.
fn refresh_preview(t: &mut Tui) {
    let text = t.editor.text();
    let (html, mask) = t.parser.parse_with_mask(&text);
    t.lint_count = lint(&text, &mask).len();
    // просмотр рендерится на всю ширину терминала
    let pane_w = if t.mode == Mode::View {
        t.cols
    } else {
        preview_w(t)
    };
    let opts = RenderOpts {
        profile: t.profile,
        width: pane_w,
        wrap: true,
        osc8: false,
        math: t.math,
        scripts: t.scripts,
    };
    t.preview = render(&html, &opts).lines().map(str::to_string).collect();
}

fn editor_w(t: &Tui) -> usize {
    (t.cols.saturating_sub(1)) / 2
}

fn preview_w(t: &Tui) -> usize {
    t.cols.saturating_sub(1).saturating_sub(editor_w(t) + 1)
}

fn gutter_w(t: &Tui) -> usize {
    digits(t.editor.line_count()) + 1
}

/// Ширина текстовой части панели редактора (без гуттера), в клетках.
fn content_w(t: &Tui) -> usize {
    editor_w(t).saturating_sub(gutter_w(t)).max(1)
}

fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

fn clamp_scrolls(t: &mut Tui) {
    let h = pane_h(t);
    // правка: окно начинается с существующей экранной строки, курсор — в окне
    t.top = anchor_top(
        &t.editor.lines,
        t.top,
        t.editor.row,
        t.editor.col,
        h,
        content_w(t),
    );
    // превью: в правке — пропорционально курсору; в просмотре — ручной скролл
    let total = t.preview.len().max(1);
    let max_top = total.saturating_sub(h);
    if t.mode == Mode::Edit {
        let frac = if t.editor.line_count() <= 1 {
            0.0
        } else {
            t.editor.row as f64 / (t.editor.line_count() - 1) as f64
        };
        t.pv_top = ((frac * max_top as f64).round() as usize).min(max_top);
    } else {
        t.pv_top = t.pv_top.min(max_top);
    }
}

/* ===== Перенос строк панели правки: логическая строка → экранные ===== */

/// Одна экранная строка логической строки буфера: символы [start, end) и те же
/// границы в байтах. `cell` и `end_cell` — клетки развёртки логической строки
/// (табы — по 4-колоночным стопкам от её начала). Пробел в месте разрыва
/// остаётся в сегменте и может свеситься за правый край — на экран не попадает.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seg {
    start: usize,
    end: usize,
    bytes: (usize, usize),
    cell: usize,
    end_cell: usize,
}

/// Разрезка логической строки на экранные строки не шире `width` клеток: по
/// словам (разрыв после пробела), слово длиннее ширины режется по клеткам,
/// широкий символ краем не разрезается. Пустая строка — один пустой сегмент.
fn segments(line: &str, width: usize) -> Vec<Seg> {
    let mut segs = Vec::new();
    // начало текущего сегмента: символ, байт, клетка
    let (mut start, mut start_b, mut start_cell) = (0, 0, 0);
    // текущая позиция: число символов до неё и клетка
    let (mut ch, mut cell) = (0, 0);
    // конец последнего пробела: (символ, байт, клетка) — место разрыва по слову
    let mut gap = (0, 0, 0);
    for (b, c) in line.char_indices() {
        let next = cell + unit_width(c, cell);
        if c == ' ' || c == '\t' {
            gap = (ch + 1, b + c.len_utf8(), next);
        } else if next - start_cell > width && ch > start {
            // символ не помещается: разрыв после последнего пробела ТЕКУЩЕГО
            // сегмента; нет такого (длинное слово) — прямо перед символом.
            // Символ открывает новый сегмент, а более поздние соседи по длинному
            // слову режутся уже перед собой
            let cut = if gap.1 > start_b { gap } else { (ch, b, cell) };
            segs.push(Seg {
                start,
                end: cut.0,
                bytes: (start_b, cut.1),
                cell: start_cell,
                end_cell: cut.2,
            });
            (start, start_b, start_cell) = cut;
        }
        ch += 1;
        cell = next;
    }
    segs.push(Seg {
        start,
        end: ch,
        bytes: (start_b, line.len()),
        cell: start_cell,
        end_cell: cell,
    });
    segs
}

/// Номер экранной строки, в которой показан курсор (логическая колонка `col`).
/// Позиция на стыке сегментов — начало следующей экранной строки: у каждой
/// позиции ровно один экран, и ни Home, ни Down с нулевой целью не перебросят
/// курсор на ряд выше.
fn seg_of(segs: &[Seg], col: usize) -> usize {
    segs.iter().rposition(|s| s.start <= col).unwrap_or(0)
}

/// Логическая колонка для клетки `goal` экранной строки k: последний символ,
/// чья клетка не правее цели. За последним символом курсор встаёт только в
/// конце логической строки: позиция разрыва принадлежит следующей строке.
fn col_at(line: &str, segs: &[Seg], k: usize, goal: usize) -> usize {
    let seg = &segs[k];
    let mut col = seg.start;
    let mut cell = seg.cell;
    for (n, c) in line[seg.bytes.0..seg.bytes.1].chars().enumerate() {
        if cell - seg.cell > goal {
            return col;
        }
        col = seg.start + n;
        cell += unit_width(c, cell);
    }
    if k + 1 == segs.len() && cell - seg.cell <= goal {
        col = seg.end;
    }
    col
}

/// Конец экранной строки (End): за последним символом логической строки, на
/// остальных — на последнем символе сегмента (позиция разрыва — уже следующая).
fn row_end(segs: &[Seg], k: usize) -> usize {
    if k + 1 == segs.len() {
        segs[k].end
    } else {
        segs[k].end - 1
    }
}

/// Вертикальный шаг по экранным строкам: `steps` раз на строку вниз или вверх.
/// `goal` — клетка курсора от начала его экранной строки, она же цель на каждой
/// новой: через короткие строки курсор возвращается к прежнему столбцу экрана.
/// Возвращает (логическая строка, колонка).
fn vertical_step(
    lines: &[String],
    row: usize,
    col: usize,
    goal: usize,
    down: bool,
    steps: usize,
    width: usize,
) -> (usize, usize) {
    let (mut row, mut col) = (row, col);
    for _ in 0..steps {
        let segs = segments(&lines[row], width);
        let k = seg_of(&segs, col);
        // следующая экранная строка; usize::MAX — последняя экранная строка
        // логической строки
        let (r, next) = if down {
            if k + 1 < segs.len() {
                (row, k + 1)
            } else if row + 1 < lines.len() {
                (row + 1, 0)
            } else {
                break;
            }
        } else if k > 0 {
            (row, k - 1)
        } else if row > 0 {
            (row - 1, usize::MAX)
        } else {
            break;
        };
        let segs = if r == row {
            segs
        } else {
            segments(&lines[r], width)
        };
        let k = if next == usize::MAX {
            segs.len() - 1
        } else {
            next
        };
        row = r;
        col = col_at(&lines[row], &segs, k, goal);
    }
    (row, col)
}

/// Верх окна панели правки высоты `h`, в котором курсор виден: курсор уже в
/// окне — прежний верх (существующая экранная строка); выше окна — экранная
/// строка курсора; ниже — строка на (h-1) экранных строк выше курсора.
fn anchor_top(
    lines: &[String],
    top: (usize, usize),
    row: usize,
    col: usize,
    h: usize,
    width: usize,
) -> (usize, usize) {
    let top_line = top.0.min(lines.len() - 1);
    let segs = segments(&lines[top_line], width);
    let top = (top_line, top.1.min(segs.len() - 1));
    // курсор выше окна
    if row < top.0 {
        return (row, 0);
    }
    if row == top.0 {
        let k = seg_of(&segs, col);
        if k < top.1 {
            return (row, k);
        }
    }
    // экранные строки от верха окна до курсора; h набралось раньше — курсор ниже
    let mut n = 0usize;
    for (li, line) in lines.iter().enumerate().skip(top.0).take(row + 1 - top.0) {
        let owned;
        let segs = if li == top.0 {
            &segs
        } else {
            owned = segments(line, width);
            &owned
        };
        let skip = if li == top.0 { top.1 } else { 0 };
        n += if li == row {
            seg_of(segs, col) - skip
        } else {
            segs.len() - skip
        };
        if n >= h {
            break;
        }
    }
    if n < h {
        return top;
    }
    // курсор ниже окна: окно кончается его экранной строкой
    let mut li = row;
    let mut k = seg_of(&segments(&lines[row], width), col);
    let mut need = h - 1;
    while need > 0 {
        if k > 0 {
            let take = k.min(need);
            k -= take;
            need -= take;
        } else if li > 0 {
            li -= 1;
            k = segments(&lines[li], width).len() - 1;
            need -= 1;
        } else {
            break;
        }
    }
    (li, k)
}

/// Вертикальное движение курсора по экранным строкам панели правки. Клетка
/// цели одна на всю серию шагов (PageUp/PageDown) и держится, пока курсор не
/// сдвинулся по горизонтали или текст не изменился.
fn move_vertical(t: &mut Tui, down: bool, steps: usize) {
    let cw = content_w(t);
    let (row, col) = (t.editor.row, t.editor.col);
    let goal = match t.goal {
        Some(g) => g,
        None => {
            let segs = segments(&t.editor.lines[row], cw);
            let g = cursor_cell(&t.editor.lines[row], col) - segs[seg_of(&segs, col)].cell;
            t.goal = Some(g);
            g
        }
    };
    let (row, col) = vertical_step(&t.editor.lines, row, col, goal, down, steps, cw);
    t.editor.row = row;
    t.editor.col = col;
}

/// Начало экранной строки (Home).
fn move_home(t: &mut Tui) {
    let cw = content_w(t);
    let segs = segments(&t.editor.lines[t.editor.row], cw);
    t.editor.col = segs[seg_of(&segs, t.editor.col)].start;
    t.goal = None;
}

/// Конец экранной строки (End).
fn move_end(t: &mut Tui) {
    let cw = content_w(t);
    let segs = segments(&t.editor.lines[t.editor.row], cw);
    t.editor.col = row_end(&segs, seg_of(&segs, t.editor.col));
    t.goal = None;
}

/* ===== Панель редактора: от текста к клеткам терминала ===== */

/// Ширина экранной единицы для одного символа строки, начинающейся в клетке `cell`:
/// таб — до 4-колоночной стопки (как его вставляет Tab), управляющий символ —
/// обозначение «^X», прочее — по таблице ширины.
fn unit_width(c: char, cell: usize) -> usize {
    match c {
        '\t' => 4 - cell % 4,
        c if c.is_control() => 2,
        // объединяющие и прочие нулевой ширины занимают 0 клеток — как в терминале
        _ => char_width(c),
    }
}

/// Клетка, в которой стоит символ с индексом `col` (курсор).
fn cursor_cell(line: &str, col: usize) -> usize {
    let mut cell = 0;
    for c in line.chars().take(col) {
        cell += unit_width(c, cell);
    }
    cell
}

/// Видимая часть строки: окно шириной `width` клеток, начиная с `x_off` клеток
/// от начала `line`; `cell0` — клетка развёртки, с которой начинается `line`
/// (табы — по стопкам от начала логической строки, даже когда это её
/// продолжение после переноса). Управляющие символы показываются
/// обозначениями и никогда не уходят в терминал как есть (иначе файл с
/// escape-последовательностями управлял бы экраном); широкие символы не
/// разрезаются краем окна. Возвращает (текст, ширина в клетках).
fn pane_slice(line: &str, cell0: usize, x_off: usize, width: usize) -> (String, usize) {
    let mut out = String::new();
    // левый край окна в клетках развёртки: от начала сегмента со сдвигом x_off
    let win = cell0 + x_off;
    let mut cell = cell0;
    for c in line.chars() {
        let w = unit_width(c, cell);
        let end = cell + w;
        if end > win {
            if end > win + width {
                break; // целиком не помещается
            }
            if cell < win {
                // разрезан левым краем: добираем пробелами до его правого края
                out.push_str(&" ".repeat(end - win));
            } else if c == '\t' {
                out.push_str(&" ".repeat(w));
            } else if c.is_control() {
                out.push_str(&format!("^{}", ctrl_name(c)));
            } else {
                out.push(c);
            }
        }
        cell = end;
    }
    let width = str_width(&out);
    (out, width)
}

/// Буква обозначения управляющего символа: ^A..^Z, ^[, ^?, для C1 — «?».
fn ctrl_name(c: char) -> char {
    match c {
        '\x00'..='\x1f' => (b'@' + c as u8) as char,
        '\x7f' => '?',
        _ => '?',
    }
}

/* ===== Диалог Ctrl+O ===== */

/// Левый верхний угол диалога.
fn dialog_origin(t: &Tui) -> (usize, usize) {
    let w = dialog_w(t);
    let h = dialog_h(t);
    (
        t.rows.saturating_sub(h) / 2 + 1,
        t.cols.saturating_sub(w) / 2 + 1,
    )
}

fn dialog_w(t: &Tui) -> usize {
    (t.cols * 3 / 4).max(30).min(t.cols.saturating_sub(2))
}

fn dialog_h(t: &Tui) -> usize {
    (t.rows * 3 / 4).max(8).min(t.rows.saturating_sub(2))
}

const FILTER_LABEL: &str = " фильтр: ";

/// Видимая часть строки фильтра (хвост, если не влезает целиком).
fn filter_text(filter: &str, w: usize) -> String {
    let max = w.saturating_sub(2 + str_width(FILTER_LABEL) + 1);
    tail_to_width(filter, max)
}

/// Оверлей файлового дерева поверх основного кадра.
fn draw_dialog(t: &mut Tui, frame: &mut String) {
    let w = dialog_w(t);
    let h = dialog_h(t);
    let (top, left) = dialog_origin(t);
    let dim = sgr_open(&Style::default().with_dim(), t.profile);
    let sel = "\x1b[7m";
    let Some(dialog) = t.dialog.as_ref() else {
        return;
    };

    // верхняя рамка с заголовком
    frame.push_str(&format!("\x1b[{};{}H{}", top, left, dim));
    frame.push_str(&format!("┌{}┐", "─".repeat(w.saturating_sub(2))));
    frame.push_str(RESET);
    frame.push_str(&format!("\x1b[{};{}H", top, left + 3));
    frame.push_str("\x1b[7m открыть файл — Ctrl+O закрыть \x1b[0m");

    // фон: боковые рамки и очистка внутренней области
    for r in 1..h.saturating_sub(1) {
        frame.push_str(&format!("\x1b[{};{}H{}", top + r, left, dim));
        frame.push('│');
        frame.push_str(&" ".repeat(w.saturating_sub(2)));
        frame.push('│');
        frame.push_str(RESET);
    }
    // нижняя рамка
    frame.push_str(&format!("\x1b[{};{}H{}", top + h - 1, left, dim));
    frame.push_str(&format!("└{}┘", "─".repeat(w.saturating_sub(2))));
    frame.push_str(RESET);

    // строка фильтра
    let filter = filter_text(&dialog.filter, w);
    frame.push_str(&format!("\x1b[{};{}H", top + 2, left + 2));
    frame.push_str(&sgr_open(&Style::default().with_bold(), t.profile));
    frame.push_str(FILTER_LABEL);
    frame.push_str(&filter);
    frame.push_str(RESET);

    // путь корня — чтобы было понятно, откуда дерево
    frame.push_str(&format!("\x1b[{};{}H", top + 3, left + 2));
    frame.push_str(&dim);
    let root_line = fit_to_width(
        &format!(" корень: {}", dialog.root().display()),
        w.saturating_sub(3),
    );
    frame.push_str(&root_line);
    frame.push_str(RESET);

    // строки дерева (на строку ниже из-за пути корня)
    let rows = dialog.rows();
    let tree_top = top + 4;
    let tree_h = h.saturating_sub(5); // фильтр + корень + подсказка + рамки
    let sel_row = dialog.selected.min(rows.len().saturating_sub(1));
    let vis_top = sel_row
        .saturating_sub(tree_h.saturating_sub(1))
        .min(sel_row);
    let name_max = w.saturating_sub(6);
    for (i, r) in rows.iter().skip(vis_top).take(tree_h).enumerate() {
        let is_sel = vis_top + i == sel_row;
        frame.push_str(&format!("\x1b[{};{}H", tree_top + i, left + 2));
        if is_sel {
            frame.push_str(sel);
        }
        let indent = "  ".repeat(r.depth + usize::from(!r.up));
        let marker = if r.up {
            String::new()
        } else if r.is_dir {
            "▸ ".to_string()
        } else {
            "  ".to_string()
        };
        let name = fit_to_width(&format!("{indent}{marker}{}", r.name), name_max);
        if r.is_dir {
            frame.push_str(&sgr_open(&Style::marker(), t.profile));
        }
        frame.push_str(&name);
        frame.push_str(RESET);
    }

    // подсказка
    let hint =
        " печатайте для фильтра · Enter открыть/раскрыть · ←→ свернуть/раскрыть · .. — вверх ";
    frame.push_str(&format!("\x1b[{};{}H{}", top + h - 2, left + 1, dim));
    frame.push_str(&fit_to_width(hint, w.saturating_sub(2)));
    frame.push_str(RESET);
}

/* ===== Кадр ===== */

/// Открыватель стиля сообщения статуса: обычное — жирным на фоне строки,
/// предупреждение — инверсией ярче самой строки (в цветных профилях — чёрным
/// по жёлтому).
fn status_sgr(warn: bool, profile: Profile) -> &'static str {
    match (warn, profile) {
        (false, _) => "\x1b[1m",
        (true, Profile::C16 | Profile::C256 | Profile::TrueColor) => "\x1b[1;30;103m",
        (true, _) => "\x1b[1;7m",
    }
}

/// Строка статуса — ровно cols клеток. Без сообщения это строка режима: имя
/// файла, позиция курсора, режим и подсказки клавиш. С сообщением левее — оно,
/// правее — что влезло из строки режима (`status_tail`). Всё, что вышло бы за
/// последнюю колонку, терминал перенёс бы на новую строку и прокрутил экран —
/// верхняя строка документа пропадала бы.
fn draw_status(t: &Tui, frame: &mut String) {
    frame.push_str(&format!("\x1b[{};1H", t.rows));
    if let Some(name) = &t.save_as {
        // запрос имени: вся строка статуса — поле ввода. Сообщение (например,
        // о resize) его не вытесняет: вводимое имя должно оставаться видно
        frame.push_str("\x1b[7m");
        let head = fit_to_width(
            &format!(
                " сохранить как: {name}▌  (Enter — сохранить в каталог запуска, пустое имя — отмена)"
            ),
            t.cols,
        );
        frame.push_str(&head);
        frame.push_str(&" ".repeat(t.cols.saturating_sub(str_width(&head))));
        frame.push_str(RESET);
        return;
    }

    let pos = format!(
        "{}:{}{}",
        t.editor.row + 1,
        t.editor.col + 1,
        if t.dirty { " ●" } else { "" }
    );
    let lint_msg = if t.lint_count > 0 {
        format!(" · проблем: {}", t.lint_count)
    } else {
        String::new()
    };
    let file = t
        .path
        .as_ref()
        .map(|p| {
            p.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default()
        })
        .unwrap_or_default();
    // безымянный буфер: « 5:1», а не «  5:1»
    let place = if file.is_empty() {
        format!(" {pos}")
    } else {
        format!(" {file} {pos}")
    };
    let (head, mode, hints): (String, &str, [&str; 4]) = if t.mode == Mode::View {
        (
            format!(" {file}{lint_msg}"),
            "ПРОСМОТР",
            [
                "F5 правка",
                "↑↓ прокрутка",
                "Ctrl+S сохранить",
                "Ctrl+Q выход",
            ],
        )
    } else {
        (
            format!("{place}{lint_msg}"),
            "ПРАВКА",
            ["Ctrl+S", "Ctrl+O открыть", "F5 просмотр", "Ctrl+Q выход"],
        )
    };
    let bar = format!("{head} │ {mode} │ {}", hints.join(" · "));

    if t.status.is_empty() && str_width(&bar) <= t.cols {
        // строка режима целиком
        frame.push_str("\x1b[7m");
        frame.push_str(&bar);
        frame.push_str(&" ".repeat(t.cols - str_width(&bar)));
    } else {
        // сообщению (или началу строки режима в узком терминале) тесно:
        // правее — только то, что влезло целиком
        let left = if t.status.is_empty() {
            frame.push_str("\x1b[7m");
            let head = fit_to_width(&head, t.cols);
            frame.push_str(&head);
            head
        } else {
            let msg = fit_to_width(&format!(" {} ", t.status), t.cols);
            frame.push_str(status_sgr(t.status_warn, t.profile));
            frame.push_str(&msg);
            frame.push_str(RESET);
            frame.push_str("\x1b[7m");
            msg
        };
        frame.push_str(&status_tail(
            mode,
            &hints,
            t.cols.saturating_sub(str_width(&left)),
        ));
    }
    frame.push_str(RESET);
}

/// Правый конец строки режима шириной ровно `rest` клеток: подсказки клавиш
/// берутся целиком и с конца («Ctrl+Q выход» важнее прочих), затем — режим.
/// Резать по клеткам нельзя: выйдет обрубок («rl+O открыть»).
fn status_tail(mode: &str, hints: &[&str], rest: usize) -> String {
    let mut tail = String::new();
    let mut w = 0;
    for h in hints.iter().rev() {
        let add = str_width(h) + if tail.is_empty() { 0 } else { 3 };
        if w + add > rest {
            break;
        }
        w += add;
        tail = if tail.is_empty() {
            (*h).to_string()
        } else {
            format!("{h} · {tail}")
        };
    }
    // «│ режим │» и пробел перед подсказками, если те есть
    let mode_w = str_width(mode) + 4 + usize::from(!tail.is_empty());
    if w + mode_w <= rest {
        w += mode_w;
        tail = if tail.is_empty() {
            format!("│ {mode} │")
        } else {
            format!("│ {mode} │ {tail}")
        };
    }
    " ".repeat(rest - w) + &tail
}

fn draw(t: &mut Tui) -> Result<(), String> {
    let h = pane_h(t);
    let ew = editor_w(t);
    let gutter = gutter_w(t);
    let cw = content_w(t);
    let mut frame = String::with_capacity(t.rows * t.cols * 2);
    frame.push_str("\x1b[?25l"); // курсор спрятан на время кадра
    frame.push_str("\x1b[H");

    // панель правки — экранные строки от верхней видимой, по числу строк кадра;
    // в режиме просмотра её нет (рендер на всю ширину терминала)
    let mut left: Vec<String> = Vec::new();
    // (строка кадра, клетка) курсора — заполняется, когда он попал в окно
    let mut cursor_at: Option<(usize, usize)> = None;
    if t.mode == Mode::Edit {
        let mut li = t.top.0;
        while left.len() < h {
            let Some(line) = t.editor.lines.get(li) else {
                break;
            };
            let segs = segments(line, cw);
            // (экранная строка, клетка, ширина символа) курсора — в том же
            // проходе, что и разрезка: строка в миллион символов не
            // сканируется дважды
            let cur = if li == t.editor.row {
                let cell = cursor_cell(line, t.editor.col);
                // символ под курсором — целиком, а в конце строки — клетка
                // правее последнего
                let under = line
                    .chars()
                    .nth(t.editor.col)
                    .map_or(1, |c| unit_width(c, cell))
                    .max(1);
                Some((seg_of(&segs, t.editor.col), cell, under))
            } else {
                None
            };
            let from = if li == t.top.0 { t.top.1 } else { 0 };
            for (si, seg) in segs.iter().enumerate().skip(from) {
                if left.len() == h {
                    break;
                }
                // номер логической строки — только на её первой экранной строке
                let mut row = if si == 0 {
                    format!("{:>w$} ", li + 1, w = digits(t.editor.line_count()))
                } else {
                    " ".repeat(gutter)
                };
                // курсор у правого края (строка заполнила ряд или пробел свисает):
                // этот ряд сдвигается на клетку, как раньше вся панель
                let mut x_off = 0;
                if let Some((k, cell, under)) = cur {
                    if si == k {
                        let rel = cell - seg.cell;
                        if rel + under > cw {
                            x_off = rel + under - cw;
                        }
                        cursor_at = Some((left.len(), gutter + rel - x_off));
                    }
                }
                let (slice, visible) =
                    pane_slice(&line[seg.bytes.0..seg.bytes.1], seg.cell, x_off, cw);
                row.push_str(&slice);
                row.push_str(&" ".repeat(cw.saturating_sub(visible)));
                left.push(row);
            }
            li += 1;
        }
    }

    for r in 0..h {
        frame.push_str(&format!("\x1b[{};1H", r + 1));
        if t.mode == Mode::View {
            if let Some(pv) = t.preview.get(t.pv_top + r) {
                frame.push_str(pv);
            }
            frame.push_str(RESET);
            frame.push_str("\x1b[K");
            continue;
        }
        match left.get(r) {
            Some(l) => frame.push_str(l),
            None => frame.push_str(&" ".repeat(ew)),
        }
        frame.push_str(RESET);
        // разделитель
        frame.push_str(DIVIDER);
        // превью
        frame.push_str(&format!("\x1b[{};{}H", r + 1, ew + 2));
        if let Some(pv) = t.preview.get(t.pv_top + r) {
            frame.push_str(pv);
        }
        frame.push_str(RESET);
        frame.push_str("\x1b[K");
    }

    draw_status(t, &mut frame);

    // диалог Ctrl+O — оверлей поверх
    if t.dialog.is_some() {
        draw_dialog(t, &mut frame);
    }

    // курсор: в диалоге — конец строки фильтра, иначе позиция редактора
    if let Some(dialog) = &t.dialog {
        let (top, left) = dialog_origin(t);
        // метка и фильтр бывают кириллическими — считаем клетками, не байтами
        let filter_col = left
            + 2
            + str_width(FILTER_LABEL)
            + str_width(&filter_text(&dialog.filter, dialog_w(t)))
            + 1;
        frame.push_str(&format!(
            "\x1b[{};{}H",
            (top + 2).min(t.rows),
            filter_col.min(t.cols)
        ));
    } else if t.mode == Mode::Edit {
        // в просмотре курсор спрятан: кадр уже начался с ?25l
        if let Some((r, c)) = cursor_at {
            frame.push_str(&format!(
                "\x1b[{};{}H",
                (r + 1).min(t.rows),
                (c + 1).min(t.cols)
            ));
            frame.push_str("\x1b[?25h");
        }
    }

    io::stdout()
        .write_all(frame.as_bytes())
        .map_err(|e| format!("вывод: {e}"))?;
    io::stdout().flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eol_detection() {
        assert_eq!(detect_eol("a\r\nb\r\n"), "\r\n");
        assert_eq!(detect_eol("a\rb\r"), "\r");
        assert_eq!(detect_eol("a\nb\n"), "\n");
        assert_eq!(detect_eol(""), "\n");
    }

    #[test]
    fn cursor_cell_counts_display_cells() {
        assert_eq!(cursor_cell("абв", 3), 3);
        assert_eq!(cursor_cell("😀", 1), 2, "эмодзи — две клетки");
        assert_eq!(cursor_cell("世界人", 1), 2);
        // таб — до 4-колоночной стопки
        assert_eq!(cursor_cell("a\tb", 2), 4);
        assert_eq!(cursor_cell("\t\t", 2), 8);
    }

    #[test]
    fn pane_slice_by_cells() {
        assert_eq!(pane_slice("abcdef", 0, 0, 6), ("abcdef".into(), 6));
        assert_eq!(pane_slice("abcdef", 0, 2, 6), ("cdef".into(), 4));
        assert_eq!(pane_slice("abcdef", 0, 0, 3), ("abc".into(), 3));
        // широкий символ не разрезается правым краем
        assert_eq!(pane_slice("世界人", 0, 0, 3), ("世".into(), 2));
        assert_eq!(pane_slice("世界人", 0, 0, 4), ("世界".into(), 4));
        // ...и левым: добирается пробелами
        assert_eq!(pane_slice("世界人", 0, 1, 4), (" 界".into(), 3));
        assert_eq!(pane_slice("世界人", 0, 2, 4), ("界人".into(), 4));
        // таб раскрывается и режется краем
        assert_eq!(pane_slice("a\tb", 0, 0, 6), ("a   b".into(), 5));
        assert_eq!(pane_slice("a\tb", 0, 2, 6), ("  b".into(), 3));
        // стопки табов — от начала логической строки: продолжение после
        // переноса, начавшееся с 2-й клетки, держит ту же сетку
        assert_eq!(pane_slice("z\tq", 0, 0, 5), ("z   q".into(), 5));
        assert_eq!(pane_slice("z\tq", 2, 0, 5), ("z q".into(), 3));
        // окно сегмента-продолжения — от ЕГО начала, а не от начала логической
        // строки: иначе продолжение рисовалось одним символом
        assert_eq!(
            pane_slice("слово слово", 36, 0, 37),
            ("слово слово".into(), 11)
        );
        assert_eq!(pane_slice("слово слово", 36, 6, 37), ("слово".into(), 5));
        // управляющие символы — обозначениями, не сырыми байтами
        assert_eq!(pane_slice("a\rb", 0, 0, 6), ("a^Mb".into(), 4));
        assert_eq!(pane_slice("x\x1b[2J", 0, 0, 6), ("x^[[2J".into(), 6));
        assert_eq!(pane_slice("x\x1b[2J", 0, 0, 5), ("x^[[2".into(), 5));
        // объединяющий знак не занимает клетку
        assert_eq!(pane_slice("a\u{0301}b", 0, 0, 6), ("a\u{0301}b".into(), 2));
        assert_eq!(cursor_cell("a\u{0301}b", 3), 2);
    }

    /// Разрезка в виде (начало, конец, клетка начала, клетка конца).
    fn parts(line: &str, width: usize) -> Vec<(usize, usize, usize, usize)> {
        segments(line, width)
            .iter()
            .map(|s| (s.start, s.end, s.cell, s.end_cell))
            .collect()
    }

    /// Тексты сегментов: граница в байтах обязана совпадать с границей в символах.
    fn pieces(line: &str, width: usize) -> Vec<String> {
        segments(line, width)
            .iter()
            .map(|s| line[s.bytes.0..s.bytes.1].to_string())
            .collect()
    }

    #[test]
    fn segments_wrap_by_words() {
        // разрыв после пробела: пробел остаётся в первой экранной строке
        assert_eq!(parts("ab cd", 4), [(0, 3, 0, 3), (3, 5, 3, 5)]);
        assert_eq!(pieces("ab cd", 4), ["ab ", "cd"]);
        // ряд заполнен — пробел свисает за край
        assert_eq!(pieces("abcd ef", 4), ["abcd ", "ef"]);
        assert_eq!(parts("abcd ef", 4), [(0, 5, 0, 5), (5, 7, 5, 7)]);
        // слово длиннее ширины режется по клеткам
        assert_eq!(pieces("cdefgh", 4), ["cdef", "gh"]);
        // после разрыва по слову длинное слово режется перед символом
        assert_eq!(pieces("ab cdefghij", 4), ["ab ", "cdef", "ghij"]);
        // широкий символ краем не разрезается — по одному в три клетки
        assert_eq!(pieces("世界人", 3), ["世", "界", "人"]);
        assert_eq!(
            parts("世界人", 3),
            [(0, 1, 0, 2), (1, 2, 2, 4), (2, 3, 4, 6)]
        );
        // ровно по ширине и пустая строка — один сегмент
        assert_eq!(parts("abcd", 4), [(0, 4, 0, 4)]);
        assert_eq!(parts("", 4), [(0, 0, 0, 0)]);
        // хвостовые пробелы не создают лишней строки
        assert_eq!(pieces("abc  ", 4), ["abc  "]);
        // таб — до стопки: «a», таб до 4-й клетки, слово уже не влезло
        assert_eq!(pieces("a\tbcd", 4), ["a\t", "bcd"]);
        assert_eq!(parts("a\tbcd", 4), [(0, 2, 0, 4), (2, 5, 4, 7)]);
    }

    #[test]
    fn cursor_row_at_wrap_points() {
        // позиция разрыва — начало следующей экранной строки, даже когда в
        // предыдущей осталась свободная клетка: у позиции один экран, и Home
        // не перебрасывает курсор на ряд выше
        assert_eq!(seg_of(&segments("ab cd", 4), 3), 1);
        assert_eq!(seg_of(&segments("cdefgh", 4), 4), 1);
        // свисающий пробел — ещё в первой экранной строке
        assert_eq!(seg_of(&segments("abcd ef", 4), 4), 0);
        assert_eq!(seg_of(&segments("abcd ef", 4), 5), 1);
    }

    #[test]
    fn home_and_end_follow_screen_rows() {
        // «ab » | «cd»: Home/End — края ЭКРАННОЙ строки, а не логической:
        // End — на хвостовом пробеле, Home второй строки — на «c»
        let s = segments("ab cd", 4);
        assert_eq!(row_end(&s, 0), 2);
        assert_eq!(row_end(&s, 1), 5);
        assert_eq!(s[seg_of(&s, 3)].start, 3);
        // заполненный ряд: End — на последнем символе (клетки правее нет),
        // Home второй экранной строки — на «g»
        let s = segments("cdefgh", 4);
        assert_eq!(row_end(&s, 0), 3);
        assert_eq!(row_end(&s, 1), 6);
        assert_eq!(s[seg_of(&s, 4)].start, 4);
        // свисающий пробел: End — на нём, курсор виден правее последней буквы
        let s = segments("abcd ef", 4);
        assert_eq!(row_end(&s, 0), 4);
    }

    #[test]
    fn vertical_moves_follow_screen_rows() {
        // «aa bb cc» в 4 клетки — «aa » | «bb » | «cc»; затем короткая «x»
        let lines: Vec<String> = ["aa bb cc", "x"].iter().map(|s| s.to_string()).collect();
        let step = |p: (usize, usize), goal, down, steps| {
            vertical_step(&lines, p.0, p.1, goal, down, steps, 4)
        };
        // цель 3 (край ряда): каждая экранная строка по очереди; в середине
        // логической строки курсор останавливается на последнем символе ряда
        // (хвостовом пробеле) — позиция разрыва принадлежит следующей строке
        assert_eq!(step((0, 0), 3, true, 1), (0, 5));
        assert_eq!(step((0, 5), 3, true, 1), (0, 8));
        assert_eq!(step((0, 8), 3, true, 1), (1, 1));
        assert_eq!(
            step((1, 1), 3, true, 1),
            (1, 1),
            "за последней строкой — на месте"
        );
        assert_eq!(step((1, 1), 3, false, 1), (0, 8));
        assert_eq!(step((0, 8), 3, false, 1), (0, 5));
        assert_eq!(step((0, 5), 3, false, 1), (0, 2));
        assert_eq!(
            step((0, 2), 3, false, 1),
            (0, 2),
            "над первой строкой — на месте"
        );
        // цель 1: второй символ каждой экранной строки
        assert_eq!(step((0, 0), 1, true, 1), (0, 4));
        assert_eq!(step((0, 4), 1, true, 1), (0, 7));
        // серия шагов — одна цель на всю серию (PageDown)
        assert_eq!(step((0, 0), 1, true, 3), (1, 1));
    }

    #[test]
    fn goal_cell_survives_short_rows() {
        // цель-клетка переживает короткие строки: курсор возвращается
        // к прежнему столбцу ЭКРАНА
        let lines: Vec<String> = ["aaaa", "x", "bbbb"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let p = vertical_step(&lines, 0, 1, 1, true, 2, 10);
        assert_eq!(p, (2, 1));
        let p = vertical_step(&lines, 0, 3, 3, true, 2, 10);
        assert_eq!(p, (2, 3));
    }

    #[test]
    fn top_anchor_keeps_cursor_visible() {
        // «aa bb cc» в 4 клетки — три экранные строки
        let lines: Vec<String> = ["one", "aa bb cc", "two"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // курсор в окне высоты 3 — верх не движется
        assert_eq!(anchor_top(&lines, (0, 0), 1, 5, 3, 4), (0, 0));
        // ниже окна: окно кончается экранной строкой курсора
        assert_eq!(anchor_top(&lines, (0, 0), 1, 8, 3, 4), (1, 0));
        assert_eq!(anchor_top(&lines, (0, 0), 2, 0, 3, 4), (1, 1));
        // выше окна: окно начинается с экранной строки курсора
        assert_eq!(anchor_top(&lines, (1, 2), 0, 1, 3, 4), (0, 0));
        assert_eq!(anchor_top(&lines, (1, 2), 1, 0, 3, 4), (1, 0));
        // верх указывал на сегмент, которого больше нет (строка стала короче)
        assert_eq!(anchor_top(&lines, (0, 5), 0, 0, 3, 4), (0, 0));
    }

    #[test]
    fn filter_tail_fits_the_dialog() {
        let long = "ф".repeat(60);
        let max = 40 - 2 - str_width(FILTER_LABEL) - 1;
        assert_eq!(str_width(&filter_text(&long, 40)), max);
        assert_eq!(filter_text(".md", 40), ".md");
        assert_eq!(filter_text("x", 10), "", "диалог уже метки — фильтр скрыт");
    }

    #[test]
    fn status_tail_keeps_whole_segments() {
        let hints = ["Ctrl+S", "Ctrl+O открыть", "F5 просмотр", "Ctrl+Q выход"];
        // всё влезает: режим и все подсказки
        assert_eq!(
            status_tail("ПРАВКА", &hints, 63),
            "│ ПРАВКА │ Ctrl+S · Ctrl+O открыть · F5 просмотр · Ctrl+Q выход"
        );
        // тесно: остаются целые подсказки с конца, режим уже не влез
        assert_eq!(
            status_tail("ПРАВКА", &hints, 30),
            "    F5 просмотр · Ctrl+Q выход"
        );
        assert_eq!(status_tail("ПРАВКА", &hints, 13), " Ctrl+Q выход");
        assert_eq!(status_tail("ПРАВКА", &hints, 12), "Ctrl+Q выход");
        // подсказка не влезает — остаётся один режим
        assert_eq!(status_tail("ПРАВКА", &hints, 10), "│ ПРАВКА │");
        assert_eq!(status_tail("ПРАВКА", &hints, 9), "         ");
        assert_eq!(status_tail("ПРАВКА", &hints, 0), "");
    }
}
