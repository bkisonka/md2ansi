//! TUI (md2ansi --tui): слева — буфер правки, справа — живой ANSI-рендер.
//!
//! Принципы: один write() на кадр (без мерцания), ререндер превью на каждую
//! правку (парсер тотален и быстр), превью следует за курсором пропорционально,
//! Ctrl+S — сохранить, Ctrl+Q — выйти (второй раз — без сохранения).

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use crate::ansi::{sgr_open, ColorMode, Profile, Style, RESET};
use crate::editor::Editor;
use crate::filetree::{Activate, FileTree};
use crate::input::{decode, read_more, Key};
use crate::lint::lint;
use crate::parser::MdParser;
use crate::render_terminal::{render, RenderOpts};
use crate::tty::{install_panic_hook, RestoreOnDrop, Tty};
use crate::width::str_width;

fn trace() -> bool {
    std::env::var("MD2ANSI_TUI_TRACE").is_ok()
}

/// Режим TUI: правка (сплит) или просмотр (рендер на всю ширину).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Edit,
    View,
}

/// Строка превью: готовый ANSI + видимая ширина.
struct PvLine {
    ansi: String,
    #[allow(dead_code)] // ширина — задел под горизонтальный скролл превью
    width: usize,
}

struct Tui {
    editor: Editor,
    path: Option<PathBuf>,
    dirty: bool,
    quit_pending: bool,
    parser: MdParser,
    lint_count: usize,
    preview: Vec<PvLine>,
    /// верхняя видимая строка редактора и превью
    ed_top: usize,
    pv_top: usize,
    /// горизонтальный сдвиг редактора (в символах)
    x_off: usize,
    rows: usize,
    cols: usize,
    status: String,
    profile: Profile,
    /// открытый файловый диалог (Ctrl+O)
    dialog: Option<FileTree>,
    /// Enter в диалоге при грязном буфере: второй Enter открывает без сохранения
    open_pending: bool,
    /// запрос имени при первом Ctrl+S без файла: Some(набранное имя)
    save_as: Option<String>,
    mode: Mode,
}

const DIVIDER: &str = "│";

pub fn run(path: &Option<PathBuf>) -> Result<(), String> {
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

    let tty = Tty::enable()?;
    install_panic_hook();
    let guard = RestoreOnDrop(tty);

    // alternate screen, курсор приложений не трогаем, вставка-скобки выключена
    print!("\x1b[?1049h\x1b[?2004l\x1b[?1000l");
    io::stdout().flush().map_err(|e| e.to_string())?;

    let (rows, cols) = Tty::size()?;
    let profile = ColorMode::Auto.detect(io::stdout().is_terminal());
    let mut t = Tui {
        editor: Editor::new(&text),
        path,
        dirty: false,
        quit_pending: false,
        parser: MdParser::new(),
        lint_count: 0,
        preview: Vec::new(),
        ed_top: 0,
        pv_top: 0,
        x_off: 0,
        rows,
        cols,
        status: String::new(),
        profile,
        dialog: None,
        open_pending: false,
        save_as: None,
        mode: Mode::Edit,
    };
    t.refresh_preview();
    t.set_status(
        "Ctrl+S — сохранить · Ctrl+O — открыть · Ctrl+Q — выход",
        false,
    );
    event_loop(&mut t, &guard.0)
}

// deferred — счётчик отложенных перерисовок: на пути Ctrl+Q (выход) его
// последнее присваивание естественно не читается — это состояние автомата
#[allow(unused_assignments)]
fn event_loop(t: &mut Tui, tty: &Tty) -> Result<(), String> {
    let mut inbuf: Vec<u8> = Vec::new();
    draw(t)?;
    loop {
        if tty.took_resize() {
            let (rows, cols) = Tty::size()?;
            t.rows = rows;
            t.cols = cols;
            t.set_status("размер терминала обновлён", false);
            t.refresh_preview();
            draw(t)?;
        }
        read_more(&mut inbuf);
        if inbuf.is_empty() {
            continue;
        }
        let mut edited = false;
        let mut deferred = 0usize;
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
                    if t.editor.backspace() {
                        edited = true;
                    }
                }
                Key::Delete => {
                    if t.editor.delete() {
                        edited = true;
                    }
                }
                Key::F5 | Key::Ctrl('r') => {
                    t.mode = if t.mode == Mode::Edit {
                        Mode::View
                    } else {
                        Mode::Edit
                    };
                    t.refresh_preview();
                    t.set_status(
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
                        t.editor.up();
                    }
                }
                Key::Down => {
                    if t.mode == Mode::View {
                        t.pv_top = (t.pv_top + 1).min(t.preview.len().saturating_sub(1));
                    } else {
                        t.editor.down();
                    }
                }
                Key::Left => {
                    if t.mode == Mode::Edit {
                        t.editor.left();
                    }
                }
                Key::Right => {
                    if t.mode == Mode::Edit {
                        t.editor.right();
                    }
                }
                Key::Home => {
                    if t.mode == Mode::View {
                        t.pv_top = 0;
                    } else {
                        t.editor.home();
                    }
                }
                Key::End => {
                    if t.mode == Mode::View {
                        t.pv_top = t.preview.len().saturating_sub(pane_h(t));
                    } else {
                        t.editor.end();
                    }
                }
                Key::PageUp => {
                    if t.mode == Mode::View {
                        t.pv_top = t.pv_top.saturating_sub(pane_h(t));
                    } else {
                        t.editor.page_up(pane_h(t));
                    }
                }
                Key::PageDown => {
                    if t.mode == Mode::View {
                        t.pv_top = (t.pv_top + pane_h(t)).min(t.preview.len().saturating_sub(1));
                    } else {
                        t.editor.page_down(pane_h(t));
                    }
                }
                Key::Ctrl('s') => {
                    if t.path.is_none() {
                        // файла ещё нет: спрашиваем имя в строке статуса
                        t.save_as = Some(String::new());
                    } else {
                        match save(t) {
                            Ok(()) => t.set_status("сохранено", false),
                            Err(e) => t.set_status(&e, true),
                        }
                        // статус по факту сохранения; контент не менялся
                        draw(t)?;
                    }
                }
                Key::Ctrl('q') => {
                    if t.dirty && !was_pending {
                        t.quit_pending = true;
                        t.set_status(
                            "есть несохранённые изменения — Ctrl+S сохранить или Ctrl+Q ещё раз для выхода",
                            true,
                        );
                        draw(t)?;
                    } else {
                        return Ok(());
                    }
                }
                Key::Ctrl('l') => {
                    let (rows, cols) = Tty::size()?;
                    t.rows = rows;
                    t.cols = cols;
                    t.refresh_preview();
                }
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
                    match FileTree::build(&dir) {
                        Ok(mut tree) => {
                            // фильтр сразу по расширению markdown
                            tree.set_filter(".md");
                            t.dialog = Some(tree);
                            t.open_pending = false;
                        }
                        Err(e) => t.set_status(&format!("диалог: {e}"), true),
                    }
                }
                _ => {}
            }
        }
        if edited {
            t.dirty = true;
            t.refresh_preview();
            t.open_pending = false;
        }
        // кадр — после каждого ключа: перерисовка дешёвая, а чистая
        // навигация (стрелки/скролл) иначе не обновляет экран
        if edited {
            t.dirty = true;
            t.open_pending = false;
            // коалесинг на больших документах: parse+render стоят ~90 мс/МБ,
            // пока ввод продолжается — откладываем перерасчёт превью и кадр;
            // раз в три отложенные правки рисуем всё равно (анти-голодание).
            // Очередь опустела — считаем паузу: пересчитываем и рисуем.
            let postpone = !inbuf.is_empty() && deferred < 3;
            deferred = if postpone { deferred + 1 } else { 0 };
            if postpone {
                clamp_scrolls(t);
                continue;
            }
            t.refresh_preview();
        }
        clamp_scrolls(t);
        draw(t)?;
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
            t.set_status("сохранение отменено — Ctrl+S спросит имя снова", false);
        }
        Key::Enter => {
            let name = prompt.trim().to_string();
            t.save_as = None;
            if name.is_empty() {
                t.set_status("сохранение отменено — имя пустое", true);
                return;
            }
            t.path = Some(PathBuf::from(&name));
            match save(t) {
                Ok(()) => t.set_status(&format!("сохранено: {name}"), false),
                Err(e) => t.set_status(&e, true),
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
            t.set_status(
                "Ctrl+S — сохранить · Ctrl+O — открыть · Ctrl+Q — выход",
                false,
            );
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
                    t.set_status(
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
                        t.set_status(&format!("открыто: {name}"), false);
                    }
                    Err(e) => t.set_status(&e, true),
                }
            }
            other => {
                let _ = other;
            }
        },
        _ => {}
    }
}

/// Загрузить файл в буфер (из диалога).
fn load_file(t: &mut Tui, path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    t.editor = Editor::new(&text);
    t.path = Some(path.to_path_buf());
    t.dirty = false;
    t.open_pending = false;
    t.ed_top = 0;
    t.pv_top = 0;
    t.x_off = 0;
    t.refresh_preview();
    Ok(())
}

fn save(t: &mut Tui) -> Result<(), String> {
    let Some(path) = &t.path else {
        return Err("файл не задан".into());
    };
    fs::write(path, t.editor.text()).map_err(|e| format!("{}: {e}", path.display()))?;
    t.dirty = false;
    Ok(())
}

impl Tui {
    fn set_status(&mut self, msg: &str, warn: bool) {
        let t = self;
        set_status_impl(t, msg, warn);
    }
}

fn set_status_impl(t: &mut Tui, msg: &str, warn: bool) {
    t.status = if warn {
        format!("\x1b[7m {msg} \x1b[0m")
    } else {
        format!("\x1b[2m {msg} \x1b[0m")
    };
}

fn pane_h(t: &Tui) -> usize {
    t.rows.saturating_sub(1).max(1)
}

impl Tui {
    /// Пересборка превью и счётчика линта из текущего текста.
    fn refresh_preview(&mut self) {
        refresh_preview_impl(self);
    }
}

fn refresh_preview_impl(t: &mut Tui) {
    let text = t.editor.text();
    let (html, mask) = t.parser.parse_with_mask(&text);
    t.lint_count = lint(&text, &mask, t.parser.tabs()).len();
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
    };
    let out = render(&html, &opts);
    t.preview = out
        .lines()
        .map(|l| PvLine {
            ansi: l.to_string(),
            width: visible_width(l),
        })
        .collect();
}

fn editor_w(t: &Tui) -> usize {
    (t.cols.saturating_sub(1)) / 2
}

fn preview_w(t: &Tui) -> usize {
    t.cols.saturating_sub(1).saturating_sub(editor_w(t) + 1)
}

fn clamp_scrolls(t: &mut Tui) {
    let h = pane_h(t);
    // редактор: курсор в окне
    if t.editor.row < t.ed_top {
        t.ed_top = t.editor.row;
    }
    if t.editor.row >= t.ed_top + h {
        t.ed_top = t.editor.row + 1 - h;
    }
    // горизонталь: курсор (включая клетку правее конца строки) в окне
    let content_w = editor_w(t).saturating_sub(gutter_w(t)).max(1);
    if t.editor.col < t.x_off {
        t.x_off = t.editor.col;
    }
    if t.editor.col + 1 > t.x_off + content_w {
        t.x_off = t.editor.col + 1 - content_w;
    }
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

fn gutter_w(t: &Tui) -> usize {
    digits(t.editor.line_count()) + 1
}

fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// Видимая ширина ANSI-строки (SGR-последовательности вырезаются).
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
    let filter_label = " фильтр: ";
    let filter_max = w.saturating_sub(2 + filter_label.len() + 1);
    let filter_text: String = dialog
        .filter
        .chars()
        .rev()
        .take(filter_max)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    frame.push_str(&format!("\x1b[{};{}H", top + 2, left + 2));
    frame.push_str(&sgr_open(&Style::default().with_bold(), t.profile));
    frame.push_str(filter_label);
    frame.push_str(&filter_text);
    frame.push_str(RESET);

    // путь корня — чтобы было понятно, откуда дерево
    frame.push_str(&format!("\x1b[{};{}H", top + 3, left + 2));
    frame.push_str(&dim);
    let root_line = format!(" корень: {}", dialog.root().display());
    frame.push_str(
        &root_line
            .chars()
            .take(w.saturating_sub(3))
            .collect::<String>(),
    );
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
        let full = format!("{indent}{marker}{}", r.name);
        let n = full.chars().count();
        let name = if n > name_max {
            let cut: String = full.chars().take(name_max - 1).collect();
            format!("{cut}…")
        } else {
            full
        };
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
    frame.push_str(&hint.chars().take(w.saturating_sub(2)).collect::<String>());
    frame.push_str(RESET);
}

fn visible_width(ansi: &str) -> usize {
    let mut plain = String::with_capacity(ansi.len());
    let mut chars = ansi.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    str_width(&plain)
}

fn draw(t: &mut Tui) -> Result<(), String> {
    let h = pane_h(t);
    let ew = editor_w(t);
    let gutter = gutter_w(t);
    let mut frame = String::with_capacity(t.rows * t.cols * 2);
    frame.push_str("\x1b[?25l"); // курсор спрятан на время кадра
    frame.push_str("\x1b[H");

    for r in 0..h {
        frame.push_str(&format!("\x1b[{};1H", r + 1));
        if t.mode == Mode::View {
            // просмотр: рендер на всю ширину терминала
            if let Some(pv) = t.preview.get(t.pv_top + r) {
                frame.push_str(&pv.ansi);
            }
            frame.push_str(RESET);
            frame.push_str("\x1b[K");
            continue;
        }
        let line_idx = t.ed_top + r;
        // гуттер + содержимое строки редактора
        if line_idx < t.editor.line_count() {
            let num = format!("{:>w$} ", line_idx + 1, w = digits(t.editor.line_count()));
            let line = &t.editor.lines[line_idx];
            let chars: Vec<char> = line.chars().collect();
            let start = t.x_off.min(chars.len());
            let end = (t.x_off + ew.saturating_sub(gutter)).min(chars.len());
            let slice: String = chars[start..end].iter().collect();
            let visible = str_width(&slice);
            let pad = ew.saturating_sub(gutter).saturating_sub(visible);
            frame.push_str(&num);
            frame.push_str(&slice);
            frame.push_str(&" ".repeat(pad));
        } else {
            frame.push_str(&" ".repeat(ew));
        }
        frame.push_str(RESET);
        // разделитель
        frame.push_str(DIVIDER);
        // превью
        frame.push_str(&format!("\x1b[{};{}H", r + 1, ew + 2));
        if let Some(pv) = t.preview.get(t.pv_top + r) {
            frame.push_str(&pv.ansi);
        }
        frame.push_str(RESET);
        frame.push_str("\x1b[K");
    }

    // статусная строка
    frame.push_str(&format!("\x1b[{};1H", t.rows));
    let pos = format!(
        "{}:{}{} ",
        t.editor.row + 1,
        t.editor.col + 1,
        if t.dirty { " ●" } else { "" }
    );
    let lint_msg = if t.lint_count > 0 {
        format!(" проблем: {}", t.lint_count)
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
    let bar = if let Some(name) = &t.save_as {
        // запрос имени: вся строка статуса — подсказка ввода
        format!(
            " сохранить как: {name}▌  (Enter — сохранить в каталог запуска, пустое имя — отмена)"
        )
    } else if t.mode == Mode::View {
        format!(
            " {file}{lint_msg} │ ПРОСМОТР │ F5 правка · ↑↓ прокрутка · Ctrl+S сохранить · Ctrl+Q выход"
        )
    } else {
        format!(
            " {file}{pos}{lint_msg} │ ПРАВКА │ Ctrl+S · Ctrl+O открыть · F5 просмотр · Ctrl+Q выход"
        )
    };
    let visible = str_width(&bar).min(t.cols);
    frame.push_str("\x1b[7m");
    frame.push_str(&bar.chars().take(t.cols).collect::<String>());
    frame.push_str(&" ".repeat(t.cols.saturating_sub(visible)));
    frame.push_str(RESET);
    if !t.status.is_empty() {
        frame.push_str(&t.status);
    }

    // диалог Ctrl+O — оверлей поверх
    if t.dialog.is_some() {
        draw_dialog(t, &mut frame);
    }

    // курсор: в диалоге — конец строки фильтра, иначе позиция редактора
    if t.dialog.is_some() {
        let (top, left) = dialog_origin(t);
        // метка кириллическая — считаем СИМВОЛАМИ, не байтами
        let filter_label_chars = " фильтр: ".chars().count();
        let filter_col = left
            + 2
            + filter_label_chars
            + t.dialog
                .as_ref()
                .map(|d| d.filter.chars().count())
                .unwrap_or(0)
            + 1;
        frame.push_str(&format!(
            "\x1b[{};{}H",
            (top + 2).min(t.rows),
            filter_col.min(t.cols)
        ));
    } else if t.mode == Mode::Edit {
        // в просмотре курсор спрятан: кадр уже начался с ?25l
        let cur_screen_row = t.editor.row.saturating_sub(t.ed_top) + 1;
        let cur_screen_col = gutter + (t.editor.col - t.x_off) + 1;
        frame.push_str(&format!(
            "\x1b[{};{}H",
            cur_screen_row.min(t.rows),
            cur_screen_col.min(t.cols)
        ));
        frame.push_str("\x1b[?25h");
    }

    io::stdout()
        .write_all(frame.as_bytes())
        .map_err(|e| format!("вывод: {e}"))?;
    io::stdout().flush().map_err(|e| e.to_string())
}
