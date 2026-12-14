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
//! Неполная последовательность в хвосте пакета (разорванный UTF-8,
//! недописанный CSI) ждёт продолжения не дольше ESC_TIMEOUT_MS и
//! отбрасывается: иначе «Esc, стрелка» вставляет в текст «OA». Одиночный
//! Esc за таймаутом — клавиша `Key::Esc`: он закрывает поле поиска (F3),
//! в остальном ничего не делает.
//!
//! Мышь (отчёт терминала, см. input.rs и tty.rs): клик левой кнопкой ставит
//! курсор в нажатую клетку панели правки, колесо прокручивает панель под
//! указателем. Прокрученное колесом окно панели правки и превью перестают
//! следовать за курсором — пока он не сдвинется с места: иначе первый же кадр
//! вернул бы прокрутку назад (`clamp_scrolls`).

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ansi::{sgr_open, ColorMode, Profile, Style, RESET};
use crate::editor::Editor;
use crate::filetree::{Activate, FileTree};
use crate::input::{decode_event, read_more, Event, Key, Mouse};
use crate::lint::lint;
use crate::math::{MathMode, Scripts};
use crate::mermaid::MermaidMode;
use crate::parser::MdParser;
use crate::render_terminal::{
    image_terminal, placeholders_terminal, render, Graphics, GraphicsMode, RenderOpts,
};
use crate::tty::{
    install_panic_hook, query_background, query_cell, take_background_reply, take_cell_reply,
    wait_input, QueryTty, RestoreOnDrop, Tty, TtyResult, MIN_COLS, MIN_ROWS, MOUSE_OFF, MOUSE_ON,
};
use crate::width::{char_width, fit_to_width, str_width, tail_to_width};

fn trace() -> bool {
    std::env::var("MD2ANSI_TUI_TRACE").is_ok()
}

/// Сколько ждать продолжения недописанной последовательности (мс): за это время
/// терминал дописывает UTF-8-символ или CSI/SS3-серию, а одиночный Esc остаётся
/// одиночным.
const ESC_TIMEOUT_MS: u128 = 40;

const HINT: &str = "Ctrl+S — save · Ctrl+O — open · Ctrl+Q — quit";

/// На сколько экранных строк сдвигает панель один шаг колеса.
const WHEEL_ROWS: usize = 3;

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
    graphics: Graphics,
    /// передача картинок, ждущая записи кадра. Повторный пересчёт превью
    /// очередь не теряет; после успешной записи кадра очищается
    graphics_tx: Vec<String>,
    /// хеши передач из `graphics_tx`: помечаются отосланными только после
    /// успешной записи, а не при разборе — иначе кадр, не дошедший до
    /// терминала, лишал картинку передачи навсегда
    tx_pending: Vec<u64>,
    /// отосланные передачи: хеш строки и когда; пока схема в документе и
    /// передача свежа, кадр её не повторяет. Хеши, а не строки: передача —
    /// сотни килобайтов на схему, копить строки — память сессии
    tx_sent: Vec<(u64, Instant)>,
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
    /// как показывать диаграммы mermaid — тот же `--mermaid`
    mermaid: MermaidMode,
    /// открытый файловый диалог (Ctrl+O)
    dialog: Option<FileTree>,
    /// Enter в диалоге при грязном буфере: второй Enter открывает без сохранения
    open_pending: bool,
    /// запрос имени при первом Ctrl+S без файла: Some(набранное имя)
    save_as: Option<String>,
    /// поиск по F3: запрос. Переживает закрытие поля — следующий F3
    /// продолжает им
    search: String,
    /// поле ввода запроса открыто (строка статуса — поле)
    search_prompt: bool,
    /// номер текущего совпадения после прыжка (с 1); None — счётчик не
    /// имеет смысла (запрос менялся или совпадений нет)
    search_pos: Option<usize>,
    mode: Mode,
    /// отчёт мыши включён (--no-mouse выключает)
    mouse: bool,
    /// курсор (строка, колонка) в момент прокрутки окна панели правки колесом:
    /// пока он там же, окно не подгоняется под него
    scrolled_at: Option<(usize, usize)>,
    /// строка курсора в момент прокрутки превью колесом: пока курсор на ней,
    /// превью держит прокрученное положение, а не следует за курсором
    pv_scrolled_row: Option<usize>,
}

const DIVIDER: &str = "│";

/// Подсветка совпадений поиска: инверсия; совпадение под курсором (куда
/// пришёл прыжок) — инверсия с жирным, чтобы отличать его от прочих.
const HL_MATCH: &str = "\x1b[7m";
const HL_CURRENT: &str = "\x1b[7m\x1b[1m";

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

pub fn run(
    path: &Option<PathBuf>,
    math: MathMode,
    mermaid: MermaidMode,
    scripts: Scripts,
    mouse: bool,
    graphics_mode: GraphicsMode,
) -> Result<(), String> {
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

    // alternate screen, курсор приложений не трогаем, вставка-скобки выключена.
    // Мышь — редактору (клики и колесо); с --no-mouse терминалу возвращается
    // и та, что мог оставить включённой родитель
    print!(
        "\x1b[?1049h\x1b[?2004l{}",
        if mouse { MOUSE_ON } else { MOUSE_OFF }
    );
    io::stdout().flush().map_err(|e| e.to_string())?;

    let (rows, cols) = Tty::size()?;
    if rows < MIN_ROWS || cols < MIN_COLS {
        return Err(format!(
            "terminal too small: {rows}x{cols} (need ≥ {MIN_ROWS}x{MIN_COLS})"
        ));
    }
    let profile = ColorMode::Auto.detect(io::stdout().is_terminal());
    // картинки в превью: терминал должен понимать заполнители kitty и
    // уметь отвечать размером клетки; без ответа — точки. Явное none
    // выключает картинки до автоопределения; мышь это не задевает
    let mut inbuf: Vec<u8> = Vec::new();
    let graphics = if graphics_mode == GraphicsMode::None
        || mermaid == MermaidMode::Source
        || !placeholders_terminal()
        || !image_terminal()
    {
        Graphics::None
    } else {
        // запросы метрик — в общем входном буфере сессии: ответ извлекается
        // из него целиком, клавиши вокруг не теряются, а запоздавший ответ
        // подберёт цикл событий. Экран и мышь не трогаются: их владелец —
        // эта сессия, вложенных включений больше нет
        let mut q = QueryTty::open();
        let cell = q
            .as_mut()
            .and_then(|q| query_cell(&mut inbuf, q, Instant::now() + QUERY_TIMEOUT));
        let bg = q
            .as_mut()
            .and_then(|q| query_background(&mut inbuf, q, Instant::now() + QUERY_TIMEOUT));
        match cell {
            Some(cell) => Graphics::Placeholders {
                cell,
                bg: bg.unwrap_or((24, 24, 24)),
            },
            None => Graphics::None,
        }
    };
    let mut t = Tui {
        editor,
        path,
        eol,
        dirty: false,
        quit_pending: false,
        parser: MdParser::new(),
        lint_count: 0,
        preview: Vec::new(),
        graphics,
        graphics_tx: Vec::new(),
        tx_pending: Vec::new(),
        tx_sent: Vec::new(),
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
        mermaid,
        dialog: None,
        open_pending: false,
        save_as: None,
        search: String::new(),
        search_prompt: false,
        search_pos: None,
        mode: Mode::Edit,
        mouse,
        scrolled_at: None,
        pv_scrolled_row: None,
    };
    refresh_preview(&mut t);
    set_status(&mut t, HINT, false);
    event_loop(&mut t, &guard.0, inbuf)
}

/// срок ожидания ответа терминала на запрос метрики
const QUERY_TIMEOUT: Duration = Duration::from_millis(150);

/// Запоздавший ответ метрики: обновляет то, чего не хватало при старте.
/// true — графика изменилась, превью надо пересобрать
fn late_reply(t: &mut Tui, cell: Option<(u16, u16)>, bg: Option<(u8, u8, u8)>) -> bool {
    match t.graphics {
        Graphics::Placeholders {
            cell: ref mut c,
            bg: ref mut b,
        } => {
            let mut changed = false;
            if let Some(nc) = cell {
                if *c != nc {
                    *c = nc;
                    changed = true;
                }
            }
            if let Some(nb) = bg {
                if *b != nb {
                    *b = nb;
                    changed = true;
                }
            }
            changed
        }
        Graphics::None => {
            // на старте ответа не дождались: запоздавший включает картинки
            if let Some(nc) = cell {
                t.graphics = Graphics::Placeholders {
                    cell: nc,
                    bg: bg.unwrap_or((24, 24, 24)),
                };
                true
            } else {
                false
            }
        }
        Graphics::Image { .. } => false,
    }
}

fn event_loop(t: &mut Tui, tty: &Tty, mut inbuf: Vec<u8>) -> Result<(), String> {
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
                // одиночный ESC: последовательность не дописалась за таймаут.
                // Раньше он просто отбрасывался — теперь это клавиша: Esc
                // закрывает поле поиска
                let esc = inbuf == [0x1b];
                inbuf.clear();
                partial_since = None;
                if esc {
                    let was_pending = t.quit_pending;
                    t.quit_pending = false;
                    if t.search_prompt {
                        search_key(t, Key::Esc);
                    } else if apply_key(t, Key::Esc, was_pending) == Applied::Quit {
                        return Ok(());
                    }
                    clamp_scrolls(t);
                    draw(t)?;
                }
                continue;
            }
        }
        if !read_more(&mut inbuf) {
            return Err("terminal closed — no more input".into());
        }
        // запоздавшие ответы метрик — служебные события: извлекаются из
        // общего буфера целиком, клавиши вокруг не задеты
        let cell = take_cell_reply(&mut inbuf);
        let bg = take_background_reply(&mut inbuf);
        let graphics_changed = (cell.is_some() || bg.is_some()) && late_reply(t, cell, bg);
        let mut edited = false;
        while let Some((event, eaten)) = decode_event(&inbuf) {
            inbuf.drain(..eaten);
            if trace() {
                eprintln!("[событие {event:?}] буфер={}", inbuf.len());
            }
            let key = match event {
                Event::Ignored => continue,
                // мышь — мимо «ещё раз»-состояний: прокрутить текст между двумя
                // Ctrl+Q — не значит передумать выходить
                Event::Mouse(mouse) => {
                    mouse_event(t, mouse);
                    continue;
                }
                Event::Key(key) => key,
            };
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
            if t.search_prompt {
                search_key(t, key);
                continue;
            }
            match apply_key(t, key, was_pending) {
                Applied::Quit => return Ok(()),
                Applied::Edited => edited = true,
                Applied::Same => {}
            }
        }
        if edited || graphics_changed {
            // сообщение статуса относилось к прошлому состоянию текста;
            // dirty уже взведено на каждом изменившем событии
            t.open_pending = false;
            t.goal = None;
            // правка видна: окно панели правки возвращается к курсору, даже
            // если его позиция не изменилась (Delete в конце строки склеил строку)
            t.scrolled_at = None;
            // предупреждение, поставленное в том же пакете (Ctrl+Q после
            // буквы), не затирается: пользователь должен его увидеть
            if !t.status_warn {
                set_status(t, "", false);
            }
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

/// Итог применения клавиши вне полей ввода.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    /// буфер не менялся
    Same,
    /// текст изменился — взвести dirty и пересобрать превью
    Edited,
    /// Ctrl+Q подтвердил выход
    Quit,
}

/// Клавиша в режиме правки/просмотра: буфер, навигация, команды. `was_pending`
/// — стояло ли «ещё раз»-состояние Ctrl+Q перед этой клавишей.
fn apply_key(t: &mut Tui, key: Key, was_pending: bool) -> Applied {
    match key {
        Key::Char(_) | Key::Tab | Key::Enter | Key::Backspace | Key::Delete
            if t.mode == Mode::View => {}
        // грязность взводится сразу на изменившем событии, а не в
        // конце пакета: иначе «буква и Ctrl+Q одним пакетом» теряла
        // правку без предупреждения
        Key::Char(c) => {
            t.editor.insert_char(c);
            t.dirty = true;
            return Applied::Edited;
        }
        Key::Tab => {
            t.editor.insert_str("    ");
            t.dirty = true;
            return Applied::Edited;
        }
        Key::Enter => {
            t.editor.enter();
            t.dirty = true;
            return Applied::Edited;
        }
        Key::Backspace => {
            if t.editor.backspace() {
                t.dirty = true;
                return Applied::Edited;
            }
        }
        Key::Delete => {
            if t.editor.delete() {
                t.dirty = true;
                return Applied::Edited;
            }
        }
        Key::F5 | Key::Ctrl('r') => {
            t.mode = if t.mode == Mode::Edit {
                Mode::View
            } else {
                Mode::Edit
            };
            // в новом режиме — за курсором, как при старте
            t.scrolled_at = None;
            t.pv_scrolled_row = None;
            refresh_preview(t);
            set_status(
                t,
                if t.mode == Mode::View {
                    "view — F5 to edit"
                } else {
                    "edit"
                },
                false,
            );
        }
        Key::F3 => {
            // прыжки поиска двигают курсор панели правки: из просмотра
            // сначала вернуться в правку
            if t.mode == Mode::View {
                t.mode = Mode::Edit;
                t.scrolled_at = None;
                t.pv_scrolled_row = None;
                refresh_preview(t);
            }
            t.search_prompt = true;
            t.search_pos = None;
        }
        Key::Esc => {
            // с открытым полем поиска Esc разбирает search_key; здесь он
            // ничего не делает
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
                    Ok(()) => set_status(t, "saved", false),
                    Err(e) => set_status(t, &e, true),
                }
            }
        }
        Key::Ctrl('q') => {
            if t.dirty && !was_pending {
                t.quit_pending = true;
                set_status(
                    t,
                    "unsaved changes — Ctrl+S to save or Ctrl+Q again to quit",
                    true,
                );
            } else {
                return Applied::Quit;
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
    Applied::Same
}

/// Подстроиться под размер терминала. Слишком малый терминал редактор не
/// завершает — несохранённый буфер дороже: переживаем в минимальном окне.
fn resize(t: &mut Tui, size: TtyResult<(usize, usize)>) {
    match size {
        Ok((rows, cols)) => {
            if rows < MIN_ROWS || cols < MIN_COLS {
                set_status(
                    t,
                    &format!("terminal too small ({rows}x{cols}) — enlarge the window"),
                    true,
                );
            } else {
                set_status(t, "terminal size updated", false);
            }
            t.rows = rows.max(MIN_ROWS);
            t.cols = cols.max(MIN_COLS);
            refresh_preview(t);
        }
        // размер недоступен — живём с прежним
        Err(_) => set_status(t, "failed to get the terminal size", true),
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
            set_status(
                t,
                "save cancelled — Ctrl+S will ask for the name again",
                false,
            );
        }
        Key::Enter => {
            let name = prompt.trim().to_string();
            t.save_as = None;
            if name.is_empty() {
                set_status(t, "save cancelled — empty name", true);
                return;
            }
            t.path = Some(PathBuf::from(&name));
            match save(t) {
                Ok(()) => set_status(t, &format!("saved: {name}"), false),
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
                        "unsaved changes — press Enter again to open without saving",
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
                        set_status(t, &format!("opened: {name}"), false);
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
    t.scrolled_at = None;
    t.pv_scrolled_row = None;
    refresh_preview(t);
    Ok(())
}

/// Сохранить буфер с теми же концами строк, что были у файла.
fn save(t: &mut Tui) -> Result<(), String> {
    let Some(path) = &t.path else {
        return Err("no file".into());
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
        graphics: t.graphics,
        profile: t.profile,
        width: pane_w,
        wrap: true,
        osc8: false,
        math: t.math,
        mermaid: t.mermaid,
        scripts: t.scripts,
    };
    let (tx, rows) = split_graphics_tx(
        render(&html, &opts).lines().map(str::to_string).collect(),
        &mut t.tx_sent,
        &mut t.tx_pending,
        Instant::now(),
    );
    // накопление, а не замена: пересчёт без записи кадра (правка и Ctrl+R
    // одним пакетом) не выбрасывал очередь — заполнители оставались без картинки
    t.graphics_tx.extend(tx);
    t.preview = rows;
}

/// Разрезка вывода рендера: строки передачи картинок и строки превью.
/// Передача шлётся в кадре один раз — пока текст схемы не менялся, терминал
/// уже хранит картинку под тем же идентификатором. Передача обязана уйти
/// в кадре, даже если схема ушла за край экрана: заполнители на видимых
/// строках ссылаются на картинку по идентификатору. Дедуп не навсегда:
/// терминал может вытеснить картинку из хранилища, и заполнители останутся
/// сырыми знаками, поэтому передача повторяется, когда состарилась.
/// Схемы, ушедшие из документа, из кеша выбрасываются — он не растёт
fn split_graphics_tx(
    lines: Vec<String>,
    sent: &mut Vec<(u64, Instant)>,
    pending: &mut Vec<u64>,
    now: Instant,
) -> (Vec<String>, Vec<String>) {
    let mut tx = Vec::new();
    let mut rows = Vec::new();
    let mut keep: Vec<(u64, Instant)> = Vec::new();
    for line in lines {
        if line.starts_with("\x1b_G") {
            let hash = fnv1a64(line.as_bytes());
            let sent_at = |sent: &[(u64, Instant)], now: Instant| {
                sent.iter().find(|(h, _)| *h == hash).map_or(now, |t| t.1)
            };
            match keep.iter().position(|(h, _)| *h == hash) {
                // та же схема второй раз в документе — картинка уже в кадре
                Some(_) => {}
                // передача уже ждёт записи кадра: повторный пересчёт превью
                // её очередь не теряет и не дублирует
                None if pending.contains(&hash) => {
                    keep.push((hash, sent_at(sent, now)));
                }
                None => match sent.iter().position(|(h, _)| *h == hash) {
                    Some(i) if now.duration_since(sent[i].1) < TX_RESEND => {
                        let (_, at) = sent[i];
                        keep.push((hash, at));
                    }
                    _ => {
                        tx.push(line);
                        pending.push(hash);
                        keep.push((hash, now));
                    }
                },
            }
        } else {
            rows.push(line);
        }
    }
    *sent = keep;
    (tx, rows)
}

/// передача повторяется, когда столько прошло: вытесненная терминалом
/// картинка возвращается не позже этого срока после любой правки
const TX_RESEND: Duration = Duration::from_secs(10);

/// FNV-1a 64: хеш строки передачи для дедупа. Хеш, а не строка: передача
/// сравнивается на равенство кадр за кадром, хранить её саму — сотни
/// килобайтов на схему
fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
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
    let cw = content_w(t);
    // правка: окно начинается с существующей экранной строки, курсор — в окне.
    // Исключение — окно, прокрученное колесом: оно не подгоняется, пока курсор
    // не сдвинулся с места, где его застигло колесо
    t.scrolled_at = t
        .scrolled_at
        .filter(|at| *at == (t.editor.row, t.editor.col));
    t.top = if t.scrolled_at.is_some() {
        bound_top(&t.editor.lines, t.top, h, cw)
    } else {
        anchor_top(&t.editor.lines, t.top, t.editor.row, t.editor.col, h, cw)
    };
    // превью: в правке — пропорционально курсору, пока его не прокрутили
    // колесом (и курсор стоит на той же строке); в просмотре — ручной скролл
    let total = t.preview.len().max(1);
    let max_top = total.saturating_sub(h);
    if t.mode == Mode::View || t.pv_scrolled_row == Some(t.editor.row) {
        t.pv_top = t.pv_top.min(max_top);
    } else {
        t.pv_scrolled_row = None;
        let frac = if t.editor.line_count() <= 1 {
            0.0
        } else {
            t.editor.row as f64 / (t.editor.line_count() - 1) as f64
        };
        t.pv_top = ((frac * max_top as f64).round() as usize).min(max_top);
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

/// Верх окна панели правки, сдвинутый от `top` на `steps` экранных строк —
/// вниз (по сегментам строки, дальше по строкам) или вверх. У начала и у конца
/// текста остаётся где есть.
fn screen_step(
    lines: &[String],
    top: (usize, usize),
    down: bool,
    steps: usize,
    width: usize,
) -> (usize, usize) {
    let (mut li, mut k) = top;
    let mut segs = segments(&lines[li], width);
    for _ in 0..steps {
        let (next_li, next) = if down {
            if k + 1 < segs.len() {
                (li, k + 1)
            } else if li + 1 < lines.len() {
                (li + 1, 0)
            } else {
                break;
            }
        } else if k > 0 {
            (li, k - 1)
        } else if li > 0 {
            (li - 1, usize::MAX)
        } else {
            break;
        };
        if next_li != li {
            segs = segments(&lines[next_li], width);
        }
        li = next_li;
        // usize::MAX — последняя экранная строка логической строки
        k = if next == usize::MAX {
            segs.len() - 1
        } else {
            next
        };
    }
    (li, k)
}

/// Верх окна, прокрученного колесом: строка и её сегмент существуют, и за
/// окном ещё есть текст — иначе последняя экранная строка уехала бы выше
/// нижнего ряда, и прокручивать было бы нечего.
fn bound_top(lines: &[String], top: (usize, usize), h: usize, width: usize) -> (usize, usize) {
    let top_line = top.0.min(lines.len() - 1);
    let segs = segments(&lines[top_line], width);
    let top = (top_line, top.1.min(segs.len() - 1));
    // экранных строк от верха окна до конца текста
    let mut n = 0;
    for (li, line) in lines.iter().enumerate().skip(top.0) {
        let owned;
        let segs = if li == top.0 {
            &segs
        } else {
            owned = segments(line, width);
            &owned
        };
        n += segs.len() - if li == top.0 { top.1 } else { 0 };
        if n >= h {
            return top;
        }
    }
    // текст кончился раньше: окно поднимается на недостающие экранные строки
    screen_step(lines, top, false, h - n, width)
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

/// Сдвиг ряда с курсором, упёршимся в правый край панели: строка заполнила
/// ряд или пробел в месте разрыва свисает за край — курсор правее последней
/// клетки. Такой ряд уходит на клетку влево.
fn edge_shift(rel: usize, under: usize, width: usize) -> usize {
    (rel + under).saturating_sub(width)
}

/// Экранная строка курсора: её номер, клетка курсора от начала сегмента и
/// ширина символа под ним (в конце строки — клетка правее последнего). Кадр
/// и клик мышью считают её одной формулой.
fn cursor_row(line: &str, col: usize, segs: &[Seg]) -> (usize, usize, usize) {
    let cell = cursor_cell(line, col);
    // символ под курсором — целиком, а в конце строки — клетка правее последнего
    let under = line
        .chars()
        .nth(col)
        .map_or(1, |c| unit_width(c, cell))
        .max(1);
    let k = seg_of(segs, col);
    (k, cell - segs[k].cell, under)
}

/// Логическая строка и номер её сегмента в ряду кадра панели правки `row`
/// (0 — верхний), от верха окна `top`. None — текст там уже кончился.
fn row_at(
    lines: &[String],
    top: (usize, usize),
    row: usize,
    width: usize,
) -> Option<(usize, usize)> {
    let mut li = top.0;
    // экранных строк выше искомого ряда
    let mut above = 0;
    while let Some(line) = lines.get(li) {
        let segs = segments(line, width);
        let from = if li == top.0 { top.1 } else { 0 };
        if above + segs.len() - from > row {
            return Some((li, from + row - above));
        }
        above += segs.len() - from;
        li += 1;
    }
    None
}

/// Видимая часть строки: окно шириной `width` клеток, начиная с `x_off` клеток
/// от начала `line`; `cell0` — клетка развёртки, с которой начинается `line`
/// (табы — по стопкам от начала логической строки, даже когда это её
/// продолжение после переноса). `hl` — диапазоны символов `line` (от её
/// начала), которые оборачиваются инверсией — подсветка совпадений поиска.
/// `hot` — совпадение под курсором: жирной инверсией оно отличается от
/// прочих. Управляющие символы показываются обозначениями и никогда не
/// уходят в терминал как есть (иначе файл с escape-последовательностями
/// управлял бы экраном); широкие символы не разрезаются краем окна.
/// Возвращает (текст, ширина в клетках — по обходу, не по итоговой строке:
/// инверсия нулевой ширины в ней не должна считаться).
fn pane_slice(
    line: &str,
    cell0: usize,
    x_off: usize,
    width: usize,
    hl: &[(usize, usize)],
    hot: Option<(usize, usize)>,
) -> (String, usize) {
    let mut out = String::new();
    // левый край окна в клетках развёртки: от начала сегмента со сдвигом x_off
    let win = cell0 + x_off;
    let mut cell = cell0;
    let mut shown = 0usize;
    for (n, c) in line.chars().enumerate() {
        let w = unit_width(c, cell);
        let end = cell + w;
        if end > win {
            if end > win + width {
                break; // целиком не помещается
            }
            if cell < win {
                // разрезан левым краем: добираем пробелами до его правого края
                out.push_str(&" ".repeat(end - win));
                shown += end - win;
            } else if c == '\t' {
                out.push_str(&" ".repeat(w));
                shown += w;
            } else if c.is_control() {
                out.push_str(&format!("^{}", ctrl_name(c)));
                shown += 2;
            } else if hot.is_some_and(|(a, b)| n >= a && n < b) {
                out.push_str(HL_CURRENT);
                out.push(c);
                out.push_str(RESET);
                shown += w;
            } else if hl.iter().any(|&(a, b)| n >= a && n < b) {
                out.push_str(HL_MATCH);
                out.push(c);
                out.push_str(RESET);
                shown += w;
            } else {
                out.push(c);
                shown += w;
            }
        }
        cell = end;
    }
    (out, shown)
}

/// Буква обозначения управляющего символа: ^A..^Z, ^[, ^?, для C1 — «?».
fn ctrl_name(c: char) -> char {
    match c {
        '\x00'..='\x1f' => (b'@' + c as u8) as char,
        '\x7f' => '?',
        _ => '?',
    }
}

/* ===== Мышь ===== */

/// Клик и колесо. Пока открыты диалог, запрос имени или поле поиска —
/// не действуют: это режимы клавиатуры, и курсор под ними не ходит.
/// Координаты отчёта — с 1.
fn mouse_event(t: &mut Tui, mouse: Mouse) {
    if !t.mouse || t.save_as.is_some() || t.dialog.is_some() || t.search_prompt {
        return;
    }
    // отчёт мог прийти по позиции, которой после сжатия окна нет
    let col = |x: usize| x.min(t.cols) - 1;
    let row = |y: usize| y.min(t.rows) - 1;
    match mouse {
        Mouse::Click { x, y } => {
            if t.mode == Mode::Edit {
                click(t, col(x), row(y));
            }
        }
        Mouse::Wheel { x, y: _, down } => wheel(t, col(x), down),
    }
}

/// Клик в клетку (col, row) панели правки, с нуля — курсор туда: на символ,
/// чья клетка не правее нажатой; правее конца текста — на последнем символе
/// ряда, а в конце логической строки — за ним. Клик по гуттеру — в начало
/// экранной строки, ниже последней строки — в конец текста. По разделителю
/// и превью — ничего.
fn click(t: &mut Tui, col: usize, row: usize) {
    if col >= editor_w(t) {
        return;
    }
    let cw = content_w(t);
    let Some((li, k)) = row_at(&t.editor.lines, t.top, row, cw) else {
        let last = t.editor.lines.len() - 1;
        t.editor.row = last;
        t.editor.col = t.editor.lines[last].chars().count();
        t.goal = None;
        return;
    };
    // ряд с курсором бывает сдвинут на клетку влево: его видимая клетка 0 —
    // не начало сегмента
    let line = &t.editor.lines[li];
    let segs = segments(line, cw);
    let shift = if li == t.editor.row {
        let (k_cur, rel, under) = cursor_row(line, t.editor.col, &segs);
        if k_cur == k {
            edge_shift(rel, under, cw)
        } else {
            0
        }
    } else {
        0
    };
    let cell = col.saturating_sub(gutter_w(t)) + shift;
    let at = col_at(line, &segs, k, cell);
    t.editor.row = li;
    t.editor.col = at;
    t.goal = None;
}

/// Шаг колеса в колонке `col` (с нуля): прокручивает панель под указателем —
/// окно панели правки на WHEEL_ROWS экранных строк, превью на столько же
/// строк рендера. Границы превью — как у клавиш прокрутки. В просмотре
/// панель одна.
fn wheel(t: &mut Tui, col: usize, down: bool) {
    let scroll = |top: usize, total: usize| {
        if down {
            (top + WHEEL_ROWS).min(total.saturating_sub(1))
        } else {
            top.saturating_sub(WHEEL_ROWS)
        }
    };
    if t.mode == Mode::View {
        t.pv_top = scroll(t.pv_top, t.preview.len());
    } else if col < editor_w(t) {
        // панель правки: едет окно, курсор остаётся в тексте на месте
        t.top = screen_step(&t.editor.lines, t.top, down, WHEEL_ROWS, content_w(t));
        t.scrolled_at = Some((t.editor.row, t.editor.col));
    } else {
        t.pv_top = scroll(t.pv_top, t.preview.len());
        t.pv_scrolled_row = Some(t.editor.row);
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

const FILTER_LABEL: &str = " filter: ";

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
    frame.push_str("\x1b[7m open file — Ctrl+O closes \x1b[0m");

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
        &format!(" root: {}", dialog.root().display()),
        w.saturating_sub(3),
    );
    frame.push_str(&root_line);
    frame.push_str(RESET);

    // строки дерева (на строку ниже из-за пути корня). Вверх — фильтр и
    // корень (2) и рамки (2); снизу — подсказка: раньше дерево занимало
    // h−5 и его последняя строка выводилась поверх подсказки
    let rows = dialog.rows();
    let tree_top = top + 4;
    let show_hint = h >= 8;
    let tree_h = h
        .saturating_sub(if show_hint { 6 } else { 5 })
        .max(1)
        .min(t.rows.saturating_sub(tree_top));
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

    // подсказка — когда на неё есть место: в малом окне она съедала
    // последнюю строку дерева вместе с выбранной строкой
    if show_hint {
        let hint = " type to filter · Enter opens/expands · ←→ collapse/expand · .. — up ";
        frame.push_str(&format!("\x1b[{};{}H{}", top + h - 2, left + 1, dim));
        frame.push_str(&fit_to_width(hint, w.saturating_sub(2)));
        frame.push_str(RESET);
    }
}

/* ===== Поиск по F3 ===== */

/// Клавиши поля поиска: запрос вводится в строке статуса. Enter и F3 —
/// к следующему совпадению после курсора (с заворотом к началу), Esc и
/// Ctrl+Q — закрыть поле и СБРОСИТЬ запрос с подсветкой совпадений:
/// иначе непонятно, где кончился поиск (Ctrl+Q в поле не выходит из
/// редактора).
fn search_key(t: &mut Tui, key: Key) {
    match key {
        Key::Char(c) => {
            t.search.push(c);
            t.search_pos = None;
        }
        Key::Backspace => {
            t.search.pop();
            t.search_pos = None;
        }
        Key::Esc | Key::Ctrl('q') => {
            t.search_prompt = false;
            // сброс запроса и подсветки: закрыли поле — поиск кончился
            t.search.clear();
            t.search_pos = None;
            // строка режима с позицией: видно, куда пришёл прыжок
            set_status(t, "", false);
        }
        Key::Enter | Key::F3 => {
            t.search_pos = search_next(t);
        }
        _ => {}
    }
}

/// Все совпадения запроса в буфере: (строка, колонка в СИМВОЛАХ). Регистр
/// не учитывается (юникодное приведение обеих сторон); внутри строки.
fn find_matches(lines: &[String], query: &str) -> Vec<(usize, usize)> {
    let q: Vec<char> = query.to_lowercase().chars().collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        let hay: Vec<char> = line.to_lowercase().chars().collect();
        for start in 0..hay.len().saturating_sub(q.len() - 1) {
            if hay[start..start + q.len()] == q[..] {
                out.push((row, start));
            }
        }
    }
    out
}

/// Диапазоны совпадений запроса в логической строке (символы, для подсветки).
fn highlight_ranges(line: &str, q: &[char]) -> Vec<(usize, usize)> {
    if q.is_empty() {
        return Vec::new();
    }
    let hay: Vec<char> = line.to_lowercase().chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= hay.len() {
        if hay[i..i + q.len()] == q[..] {
            out.push((i, i + q.len()));
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

/// Перейти к следующему совпадению после курсора (строго после позиции,
/// иначе повторный Enter топтался бы на месте); нет такого — заворот к
/// первому. Возвращает номер найденного (с 1); None — совпадений нет,
/// курсор не тронут.
fn search_next(t: &mut Tui) -> Option<usize> {
    let all = find_matches(&t.editor.lines, &t.search);
    let cur = (t.editor.row, t.editor.col);
    let (k, next) = next_match(&all, cur)?;
    t.editor.row = next.0;
    t.editor.col = next.1;
    t.goal = None;
    t.scrolled_at = None;
    Some(k)
}

/// Следующее совпадение строго после `cur`, с заворотом к первому:
/// (номер с 1, позиция). None — совпадений нет.
fn next_match(all: &[(usize, usize)], cur: (usize, usize)) -> Option<(usize, (usize, usize))> {
    if all.is_empty() {
        return None;
    }
    let pos = all.iter().find(|&&p| p > cur).copied().unwrap_or(all[0]);
    Some((all.iter().position(|&p| p == pos).unwrap() + 1, pos))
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
    if t.search_prompt {
        // поле поиска: вся строка статуса — ввод. Сообщение (например,
        // о resize) его не вытесняет: запрос должен оставаться виден
        frame.push_str("\x1b[7m");
        let mut line = format!(" find: {}▌", t.search);
        if !t.search.is_empty() {
            let total = find_matches(&t.editor.lines, &t.search).len();
            line.push_str(&match t.search_pos {
                Some(k) if k <= total => format!(" · match {k} of {total}"),
                _ if total == 0 => " · no matches".to_string(),
                _ => format!(" · matches: {total}"),
            });
        }
        line.push_str("  (Enter — find · F3 — next · Esc — close)");
        let head = fit_to_width(&line, t.cols);
        frame.push_str(&head);
        frame.push_str(&" ".repeat(t.cols.saturating_sub(str_width(&head))));
        frame.push_str(RESET);
        return;
    }
    if let Some(name) = &t.save_as {
        // запрос имени: вся строка статуса — поле ввода. Сообщение (например,
        // о resize) его не вытесняет: вводимое имя должно оставаться видно
        frame.push_str("\x1b[7m");
        let head = fit_to_width(
            &format!(
                " save as: {name}▌  (Enter — save to the working directory, empty name — cancel)"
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
        format!(" · issues: {}", t.lint_count)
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
    let (head, mode, hints): (String, &str, [&str; 5]) = if t.mode == Mode::View {
        (
            format!(" {file}{lint_msg}"),
            "VIEW",
            [
                "F3 find",
                "F5 edit",
                "↑↓ scroll",
                "Ctrl+S save",
                "Ctrl+Q quit",
            ],
        )
    } else {
        (
            format!("{place}{lint_msg}"),
            "EDIT",
            ["Ctrl+S", "Ctrl+O open", "F3 find", "F5 view", "Ctrl+Q quit"],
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

/// Правый конец строки режима шириной ровно `rest` клеток. Режим — всегда:
/// он важнее подсказок (в узком терминале по слову режима понятно, где ты).
/// Подсказки берутся целиком и с конца («Ctrl+Q выход» важнее прочих) и
/// показываются в своём порядке. Резать по клеткам нельзя: выйдет обрубок
/// («rl+O открыть»).
fn status_tail(mode: &str, hints: &[&str], rest: usize) -> String {
    let mode_w = str_width(mode) + 4; // «│ режим │»
    if rest < mode_w {
        return " ".repeat(rest);
    }
    // сколько подсказок влезает с конца; первой нужен пробел после «│»,
    // дальше — разделитель « · »
    let mut keep = 0usize;
    let mut w = mode_w;
    for h in hints.iter().rev() {
        let add = str_width(h) + if keep == 0 { 1 } else { 3 };
        if w + add > rest {
            break;
        }
        w += add;
        keep += 1;
    }
    let body = if keep == 0 {
        format!("│ {mode} │")
    } else {
        let first = hints.len() - keep;
        format!("│ {mode} │ {}", hints[first..].join(" · "))
    };
    " ".repeat(rest - w) + &body
}

fn draw(t: &mut Tui) -> Result<(), String> {
    let h = pane_h(t);
    let ew = editor_w(t);
    let gutter = gutter_w(t);
    let cw = content_w(t);
    let mut frame = String::with_capacity(t.rows * t.cols * 2);
    frame.push_str("\x1b[?25l"); // курсор спрятан на время кадра
    frame.push_str("\x1b[H");
    // передача картинок — до всего: заполнители превью ссылаются на них
    for tx in &t.graphics_tx {
        frame.push_str(tx);
    }

    // панель правки — экранные строки от верхней видимой, по числу строк кадра;
    // в режиме просмотра её нет (рендер на всю ширину терминала)
    let mut left: Vec<String> = Vec::new();
    // (строка кадра, клетка) курсора — заполняется, когда он попал в окно
    let mut cursor_at: Option<(usize, usize)> = None;
    if t.mode == Mode::Edit {
        let mut li = t.top.0;
        // запрос подсветки в символах: совпадения поиска в этой строке
        let q: Vec<char> = if t.search.is_empty() {
            Vec::new()
        } else {
            t.search.to_lowercase().chars().collect()
        };
        while left.len() < h {
            let Some(line) = t.editor.lines.get(li) else {
                break;
            };
            let segs = segments(line, cw);
            // (экранная строка, клетка, ширина символа) курсора — в том же
            // проходе, что и разрезка: строка в миллион символов не
            // сканируется дважды
            let cur = (li == t.editor.row).then(|| cursor_row(line, t.editor.col, &segs));
            let from = if li == t.top.0 { t.top.1 } else { 0 };
            // подсветка совпадений поиска на этой логической строке
            let hl = highlight_ranges(line, &q);
            // совпадение под курсором (куда пришёл прыжок) — жирная инверсия:
            // среди прочих подсвеченных его сразу видно
            let hot = if li == t.editor.row && !q.is_empty() {
                let cand = (t.editor.col, t.editor.col + q.len());
                hl.iter()
                    .any(|&(a, b)| a == cand.0 && b == cand.1)
                    .then_some(cand)
            } else {
                None
            };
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
                if let Some((k, rel, under)) = cur {
                    if si == k {
                        x_off = edge_shift(rel, under, cw);
                        cursor_at = Some((left.len(), gutter + rel - x_off));
                    }
                }
                // диапазоны подсветки внутри сегмента — в его локальных символах
                let seg_hl: Vec<(usize, usize)> = hl
                    .iter()
                    .filter_map(|&(a, b)| {
                        let lo = a.max(seg.start);
                        let hi = b.min(seg.end);
                        (lo < hi).then_some((lo - seg.start, hi - seg.start))
                    })
                    .collect();
                let seg_hot = hot.and_then(|(a, b)| {
                    let lo = a.max(seg.start);
                    let hi = b.min(seg.end);
                    (lo < hi).then_some((lo - seg.start, hi - seg.start))
                });
                let (slice, visible) = pane_slice(
                    &line[seg.bytes.0..seg.bytes.1],
                    seg.cell,
                    x_off,
                    cw,
                    &seg_hl,
                    seg_hot,
                );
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
        frame.push_str("\x1b[?25h"); // курсор фильтра виден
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
    io::stdout().flush().map_err(|e| e.to_string())?;
    // передача ушла в терминал: помечается отосланной после записи, а не
    // при разборе, и кадры навигации её не повторяют. При ошибке записи
    // очередь сохраняется — передача уйдёт с возвратом вывода
    let now = Instant::now();
    for h in t.tx_pending.drain(..) {
        if let Some(i) = t.tx_sent.iter().position(|(sh, _)| *sh == h) {
            t.tx_sent[i].1 = now;
        }
    }
    t.graphics_tx.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// передача отделяется от строк, повтор не шлётся, новая — шлётся
    #[test]
    fn split_graphics_tx_keeps_rows_and_dedups() {
        let tx = "\x1b_Ga=T,U=1,i=7,q=2;AAA\x1b\\".to_string();
        let lines = vec![tx.clone(), "ряд превью".to_string(), "ещё ряд".to_string()];
        let mut sent = Vec::new();
        let mut pending = Vec::new();
        let t0 = Instant::now();
        let (out_tx, rows) = split_graphics_tx(lines, &mut sent, &mut pending, t0);
        assert_eq!(out_tx, vec![tx.clone()]);
        assert_eq!(pending, vec![fnv1a64(tx.as_bytes())], "передача в очереди");
        assert_eq!(rows, vec!["ряд превью".to_string(), "ещё ряд".to_string()]);
        // передача записана в кадр: очередь очищена, дедуп по sent
        pending.clear();
        // тот же текст схемы — передача уже ушла, кадр её не повторяет
        let lines = vec![tx.clone(), "ряд превью".to_string()];
        let (out_tx, rows) = split_graphics_tx(lines, &mut sent, &mut pending, t0);
        assert!(out_tx.is_empty());
        assert_eq!(rows.len(), 1);
        // изменился текст — новый идентификатор уходит
        let tx2 = "\x1b_Ga=T,U=1,i=8,q=2;BBB\x1b\\".to_string();
        let lines = vec![tx2.clone(), "ряд".to_string()];
        let (out_tx, _) = split_graphics_tx(lines, &mut sent, &mut pending, t0);
        assert_eq!(out_tx, vec![tx2.clone()]);
        // тот же кадр дважды в документе: картинка одна, передача одна
        let lines = vec![tx2.clone(), tx2.clone()];
        let (out_tx, _) = split_graphics_tx(lines, &mut sent, &mut pending, t0);
        assert!(out_tx.is_empty(), "дубль шлётся второй раз");
    }

    /// T06: пересчёт превью дважды без записи кадра очередь не теряет —
    /// передача остаётся в graphics_tx и не дублируется
    #[test]
    fn double_refresh_keeps_pending_tx() {
        let tx = "\x1b_Ga=T,U=1,i=7,q=2;AAA\x1b\\".to_string();
        let mut sent = Vec::new();
        let mut pending = Vec::new();
        let t0 = Instant::now();
        let (out_tx, _) = split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        assert_eq!(out_tx.len(), 1);
        let mut graphics_tx = out_tx;
        // вторая перерисовка до записи кадра (правка и Ctrl+R одним пакетом):
        // раньше замена graphics_tx пустым теряла передачу навсегда
        let (out_tx, _) = split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        assert!(out_tx.is_empty(), "дубль в очередь не добавляется");
        assert_eq!(pending.len(), 1, "передача всё ещё ждёт записи");
        assert_eq!(graphics_tx.len(), 1, "накопленная очередь сохранилась");
        // запись кадра: пометка отосланной и очистка
        pending.clear();
        graphics_tx.clear();
        let (out_tx, _) = split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        assert!(
            out_tx.is_empty(),
            "отосланная в свежем сроке не повторяется"
        );
    }

    /// дедуп не навсегда: устаревшая передача уходит повторно — терминал мог
    /// вытеснить картинку, и заполнители остались бы сырыми знаками
    #[test]
    fn stale_tx_is_resent() {
        let tx = "\x1b_Ga=T,U=1,i=7,q=2;AAA\x1b\\".to_string();
        let mut sent = Vec::new();
        let mut pending = Vec::new();
        let t0 = Instant::now();
        split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        pending.clear(); // запись кадра
        let lines = vec![tx.clone()];
        let (out_tx, _) = split_graphics_tx(lines, &mut sent, &mut pending, t0 + TX_RESEND / 2);
        assert!(out_tx.is_empty(), "свежая передача повторяется");
        let (out_tx, _) =
            split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0 + TX_RESEND);
        assert_eq!(out_tx, vec![tx], "состарившаяся не ушла повторно");
    }

    /// схемы, ушедшие из документа, выбрасываются из кеша — он не растёт
    #[test]
    fn tx_cache_holds_only_current_document() {
        let tx = "\x1b_Ga=T,U=1,i=7,q=2;AAA\x1b\\".to_string();
        let tx2 = "\x1b_Ga=T,U=1,i=8,q=2;BBB\x1b\\".to_string();
        let mut sent = Vec::new();
        let mut pending = Vec::new();
        let t0 = Instant::now();
        split_graphics_tx(vec![tx.clone(), tx2.clone()], &mut sent, &mut pending, t0);
        pending.clear(); // запись кадра
        assert_eq!(sent.len(), 2);
        // во втором кадре осталась одна схема — кеш обрезался до неё
        let (out_tx, _) = split_graphics_tx(vec![tx2.clone()], &mut sent, &mut pending, t0);
        assert!(out_tx.is_empty());
        assert_eq!(sent.len(), 1);
        // схема вернулась в документ — её уже нет в кеше, передача уходит
        let (out_tx, _) = split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        assert_eq!(out_tx, vec![tx]);
    }

    /// хеш — не строка: передача на сотни килобайтов не копится в кеше
    #[test]
    fn tx_cache_stores_hashes_not_payloads() {
        let payload = "A".repeat(256 * 1024);
        let tx = format!("\x1b_Ga=T,U=1,i=7,q=2;{payload}\x1b\\");
        let mut sent = Vec::new();
        let mut pending = Vec::new();
        let t0 = Instant::now();
        split_graphics_tx(vec![tx.clone()], &mut sent, &mut pending, t0);
        assert!(sent.iter().all(|(h, _)| *h == fnv1a64(tx.as_bytes())));
        // другая передача — другой хеш
        let tx2 = format!("\x1b_Ga=T,U=1,i=8,q=2;{payload}\x1b\\");
        assert_ne!(fnv1a64(tx.as_bytes()), fnv1a64(tx2.as_bytes()));
    }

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
        assert_eq!(
            pane_slice("abcdef", 0, 0, 6, &[], None),
            ("abcdef".into(), 6)
        );
        assert_eq!(pane_slice("abcdef", 0, 2, 6, &[], None), ("cdef".into(), 4));
        assert_eq!(pane_slice("abcdef", 0, 0, 3, &[], None), ("abc".into(), 3));
        // широкий символ не разрезается правым краем
        assert_eq!(pane_slice("世界人", 0, 0, 3, &[], None), ("世".into(), 2));
        assert_eq!(pane_slice("世界人", 0, 0, 4, &[], None), ("世界".into(), 4));
        // ...и левым: добирается пробелами
        assert_eq!(pane_slice("世界人", 0, 1, 4, &[], None), (" 界".into(), 3));
        assert_eq!(pane_slice("世界人", 0, 2, 4, &[], None), ("界人".into(), 4));
        // таб раскрывается и режется краем
        assert_eq!(pane_slice("a\tb", 0, 0, 6, &[], None), ("a   b".into(), 5));
        assert_eq!(pane_slice("a\tb", 0, 2, 6, &[], None), ("  b".into(), 3));
        // стопки табов — от начала логической строки: продолжение после
        // переноса, начавшееся с 2-й клетки, держит ту же сетку
        assert_eq!(pane_slice("z\tq", 0, 0, 5, &[], None), ("z   q".into(), 5));
        assert_eq!(pane_slice("z\tq", 2, 0, 5, &[], None), ("z q".into(), 3));
        // окно сегмента-продолжения — от ЕГО начала, а не от начала логической
        // строки: иначе продолжение рисовалось одним символом
        assert_eq!(
            pane_slice("слово слово", 36, 0, 37, &[], None),
            ("слово слово".into(), 11)
        );
        assert_eq!(
            pane_slice("слово слово", 36, 6, 37, &[], None),
            ("слово".into(), 5)
        );
        // управляющие символы — обозначениями, не сырыми байтами
        assert_eq!(pane_slice("a\rb", 0, 0, 6, &[], None), ("a^Mb".into(), 4));
        assert_eq!(
            pane_slice("x\x1b[2J", 0, 0, 6, &[], None),
            ("x^[[2J".into(), 6)
        );
        assert_eq!(
            pane_slice("x\x1b[2J", 0, 0, 5, &[], None),
            ("x^[[2".into(), 5)
        );
        // объединяющий знак не занимает клетку
        assert_eq!(
            pane_slice("a\u{0301}b", 0, 0, 6, &[], None),
            ("a\u{0301}b".into(), 2)
        );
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

    /// «one» | «aa bb cc» (три экранные строки) | «two» | «x» — шесть рядов.
    fn wheel_lines() -> Vec<String> {
        ["one", "aa bb cc", "two", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn wheel_steps_the_window() {
        let lines = wheel_lines();
        let step = |top, down, steps| screen_step(&lines, top, down, steps, 4);
        // вниз — по сегментам строки, дальше по строкам
        assert_eq!(step((0, 0), true, 1), (1, 0));
        assert_eq!(step((1, 0), true, 1), (1, 1));
        assert_eq!(step((1, 1), true, 2), (2, 0));
        assert_eq!(step((1, 1), true, 3), (3, 0));
        assert_eq!(
            step((1, 2), true, 5),
            (3, 0),
            "за последней строкой — на месте"
        );
        // вверх — обратно, у начала — на месте
        assert_eq!(step((3, 0), false, 1), (2, 0));
        assert_eq!(step((2, 0), false, 1), (1, 2));
        assert_eq!(step((1, 0), false, 5), (0, 0));
        assert_eq!(step((0, 0), false, 1), (0, 0));
    }

    #[test]
    fn scrolled_window_keeps_text_behind_it() {
        let lines = wheel_lines();
        // окно высоты 3: текст ниже есть — верх не трогается
        assert_eq!(bound_top(&lines, (1, 0), 3, 4), (1, 0));
        assert_eq!(bound_top(&lines, (1, 2), 3, 4), (1, 2));
        // за окном текст кончился: окно поднимается на недостающие ряды
        assert_eq!(bound_top(&lines, (2, 0), 3, 4), (1, 2));
        assert_eq!(bound_top(&lines, (3, 0), 3, 4), (1, 2));
        // окно выше текста: весь текст короче окна — верх в начале
        assert_eq!(bound_top(&lines, (2, 0), 6, 4), (0, 0));
        assert_eq!(bound_top(&lines, (0, 0), 6, 4), (0, 0));
        // верх указывал на строку или сегмент, которых больше нет
        assert_eq!(bound_top(&lines, (9, 0), 3, 4), (1, 2));
        assert_eq!(bound_top(&lines, (1, 9), 3, 4), (1, 2));
        // текст из одной пустой строки
        let lines: Vec<String> = vec![String::new()];
        assert_eq!(bound_top(&lines, (0, 0), 3, 4), (0, 0));
    }

    #[test]
    fn frame_rows_map_to_segments() {
        let lines = wheel_lines();
        // ряд кадра → (логическая строка, сегмент)
        assert_eq!(row_at(&lines, (0, 0), 0, 4), Some((0, 0)));
        assert_eq!(row_at(&lines, (0, 0), 1, 4), Some((1, 0)));
        assert_eq!(row_at(&lines, (0, 0), 2, 4), Some((1, 1)));
        assert_eq!(row_at(&lines, (0, 0), 3, 4), Some((1, 2)));
        assert_eq!(row_at(&lines, (0, 0), 4, 4), Some((2, 0)));
        assert_eq!(row_at(&lines, (0, 0), 5, 4), Some((3, 0)));
        assert_eq!(row_at(&lines, (0, 0), 6, 4), None, "ниже текста");
        // окно начато с середины логической строки
        assert_eq!(row_at(&lines, (1, 1), 0, 4), Some((1, 1)));
        assert_eq!(row_at(&lines, (1, 2), 1, 4), Some((2, 0)));
        assert_eq!(row_at(&lines, (1, 2), 2, 4), Some((3, 0)));
        assert_eq!(row_at(&lines, (1, 2), 3, 4), None);
    }

    #[test]
    fn cursor_row_counts_from_its_segment() {
        // «abcd ef» в 4 клетки: «abcd » | «ef»
        let s = segments("abcd ef", 4);
        // курсор на «e» — первая клетка второго сегмента
        assert_eq!(cursor_row("abcd ef", 5, &s), (1, 0, 1));
        // курсор на свисающем пробеле — за правым краем ряда
        assert_eq!(cursor_row("abcd ef", 4, &s), (0, 4, 1));
        // за последним символом — клетка правее, шириной в одну
        assert_eq!(cursor_row("abcd ef", 7, &s), (1, 2, 1));
        // широкий символ под курсором — целиком
        let s = segments("世界", 3);
        assert_eq!(cursor_row("世界", 1, &s), (1, 0, 2));
        // ряд сдвигается, только когда курсор правее последней клетки
        assert_eq!(edge_shift(3, 1, 4), 0);
        assert_eq!(edge_shift(4, 1, 4), 1);
        assert_eq!(edge_shift(2, 2, 3), 1);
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
        let hints = ["Ctrl+S", "Ctrl+O open", "F3 find", "F5 view", "Ctrl+Q quit"];
        // всё влезает: режим и все подсказки
        assert_eq!(
            status_tail("EDIT", &hints, 63),
            "│ EDIT │ Ctrl+S · Ctrl+O open · F3 find · F5 view · Ctrl+Q quit"
        );
        // тесно: режим на месте, подсказки — целые с конца
        assert_eq!(
            status_tail("EDIT", &hints, 30),
            "│ EDIT │ F5 view · Ctrl+Q quit"
        );
        assert_eq!(
            status_tail("EDIT", &hints, 29),
            "         │ EDIT │ Ctrl+Q quit"
        );
        assert_eq!(status_tail("EDIT", &hints, 20), "│ EDIT │ Ctrl+Q quit");
        // подсказка не влезает — остаётся один режим
        assert_eq!(status_tail("EDIT", &hints, 19), "           │ EDIT │");
        assert_eq!(status_tail("EDIT", &hints, 8), "│ EDIT │");
        assert_eq!(status_tail("EDIT", &hints, 7), "       ");
        assert_eq!(status_tail("EDIT", &hints, 0), "");
    }

    #[test]
    fn search_finds_case_insensitive() {
        let lines = vec!["Привет мир".to_string(), "пока ПРИВЕТ".to_string()];
        assert_eq!(find_matches(&lines, "привет"), [(0, 0), (1, 5)]);
        // несколько в одной строке; колокны в символах, не байтах
        let lines = vec!["мама мыла раму".to_string()];
        assert_eq!(find_matches(&lines, "ма"), [(0, 0), (0, 2)]);
        // пустой запрос и без совпадений — пусто
        assert!(find_matches(&lines, "").is_empty());
        assert!(find_matches(&lines, "папа").is_empty());
    }

    #[test]
    fn next_match_wraps_after_cursor() {
        let all = [(0usize, 2usize), (1, 0), (3, 4)];
        // строго после курсора, номер с 1
        assert_eq!(next_match(&all, (0, 0)), Some((1, (0, 2))));
        assert_eq!(next_match(&all, (0, 2)), Some((2, (1, 0))));
        // заворот к первому
        assert_eq!(next_match(&all, (3, 4)), Some((1, (0, 2))));
        assert_eq!(next_match(&all, (9, 9)), Some((1, (0, 2))));
        assert_eq!(next_match(&[], (0, 0)), None);
    }

    #[test]
    fn pane_slice_highlights_matches() {
        // инверсия нулевой ширины: ширина — по клеткам текста; каждый символ
        // диапазона оборачивается своей парой инверсии
        let (s, w) = pane_slice("привет", 0, 0, 10, &[(0, 3)], None);
        assert_eq!(s, "\x1b[7mп\x1b[0m\x1b[7mр\x1b[0m\x1b[7mи\x1b[0mвет");
        assert_eq!(w, 6);
        // совпадение под курсором — жирная инверсия, прочие — обычная
        let (s, w) = pane_slice("мама", 0, 0, 10, &[(0, 2)], Some((2, 4)));
        assert_eq!(
            s,
            "\x1b[7mм\x1b[0m\x1b[7mа\x1b[0m\x1b[7m\x1b[1mм\x1b[0m\x1b[7m\x1b[1mа\x1b[0m"
        );
        assert_eq!(w, 4);
        // hot и без совпадений в списке подсвечивает свой диапазон
        let (s, _) = pane_slice("xy", 0, 0, 10, &[], Some((0, 1)));
        assert_eq!(s, "\x1b[7m\x1b[1mx\x1b[0my");
        // подсветка за окном не попадает в срез
        let (s, w) = pane_slice("abcdef", 0, 2, 4, &[(0, 2)], None);
        assert_eq!(s, "cdef");
        assert_eq!(w, 4);
        // подсветка и на стыке переноса: сегмент держит свои индексы
        let (s, w) = pane_slice("abcdef", 0, 0, 3, &[(2, 5)], None);
        assert_eq!(s, "ab\x1b[7mc\x1b[0m");
        assert_eq!(w, 3);
    }
}
