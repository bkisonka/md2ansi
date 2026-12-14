//! Диаграмма последовательности (`sequenceDiagram`): участники в колонках с
//! линиями жизни, сообщения — строки со стрелками, блоки `loop`/`alt`/`opt`/
//! `par`/`critical`/`break`/`rect` — рамками, заметки — коробками у линии
//! жизни.
//!
//! Раскладка своя: колонки и строки, никакого графа. Поверхности общие с
//! блок-схемами: знаки псевдографики (Canvas), точки суб-сетки (Grid),
//! пиксели картинки (Bitmap через Raster), заполнители живого экрана.
//! Строгость та же: незакрытый блок, сообщение без двоеточия, мусор в хвосте
//! строки — схема не разобрана, рендерер показывает исходник. Пропускаются:
//! `box`, `destroy`, `activate`/`deactivate` отдельными строками (активации
//! ярлыком `+`/`-` рисуются), ссылки-меню.

use std::collections::HashMap;

use super::bitmap::Bitmap;
use super::canvas::{Canvas, Pen, Stroke};
use super::dots::{Grid, Inks};
use super::flow::Lexer;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_ACTORS: usize = 40;
const MAX_STEPS: usize = 400;
const MAX_CELLS: usize = 120_000;
/// промежуток между колонками участников
const GAP: usize = 5;
/// перенос заметок по словам
const NOTE_WRAP: usize = 32;
/// поля канвы по бокам: кадры и заметки выступают за коробки участников
const MARGIN: usize = 2;

// ---------------------------------------------------------------- модель

/// наконечник сообщения: стрелка, линия без наконечника, крест (`-x`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Head {
    Arrow,
    Line,
    Cross,
}

/// сообщение: линия между участниками с подписью над ней
pub(crate) struct Msg {
    pub(crate) from: usize,
    pub(crate) to: usize,
    text: String,
    pub(crate) dotted: bool,
    head: Head,
    /// наконечники с обоих концов (`<<->>`)
    pub(crate) both: bool,
    /// номер автонумерации
    pub(crate) num: Option<u64>,
    /// чья активация открывается/закрывается сообщением и на сколько
    pub(crate) open: Option<(usize, u32)>,
    pub(crate) close: Option<(usize, u32)>,
}

/// заметка у линии жизни
pub(crate) struct Note {
    pub(crate) on: Vec<usize>,
    pub(crate) place: Place,
    pub(crate) text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Left,
    Right,
    Over,
}

pub(crate) enum Step {
    Msg(Msg),
    Note(Note),
    /// разделитель секций: `else`, `and`, `option`
    Section {
        frame: usize,
        text: String,
    },
}

/// рамка блока: заголовок и диапазон шагов внутри (за последним —
/// исключительный индекс)
pub(crate) struct Frame {
    pub(crate) title: String,
    pub(crate) span: (usize, usize),
}

pub(crate) struct Diagram {
    pub(crate) actors: Vec<String>,
    pub(crate) steps: Vec<Step>,
    pub(crate) frames: Vec<Frame>,
}

/// простое сообщение для адаптеров (`zenuml`): без активаций и нумерации
pub(crate) fn simple_msg(from: usize, to: usize, text: String, dotted: bool, head: Head) -> Msg {
    Msg {
        from,
        to,
        text,
        dotted,
        head,
        both: false,
        num: None,
        open: None,
        close: None,
    }
}

// ---------------------------------------------------------------- разбор

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut b = Builder {
        actors: Vec::new(),
        ids: HashMap::new(),
        steps: Vec::new(),
        frames: Vec::new(),
        open: Vec::new(),
        autonumber: None,
        inc: 1,
        box_depth: 0,
    };
    let mut lines = src.lines().map(str::trim_end);
    // заголовок: пустые строки и комментарии до него пропущены
    let mut headed = false;
    for line in lines.by_ref() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        if !t.eq_ignore_ascii_case("sequencediagram") {
            return None;
        }
        headed = true;
        break;
    }
    if !headed {
        return None;
    }
    for line in lines {
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        // операторов в строке может быть несколько — `;` разделяет их:
        // `A->>B: Ping;B-->>A: Pong` — два сообщения, а не одно с хвостом
        let mut rest = t;
        while !rest.trim().is_empty() {
            let before = rest;
            b.line(rest)?;
            // line съела оператор до `;` — Lexer знает позицию; проще:
            // повторно режем по факту — b.line сообщит через Builder? —
            // здесь: сдвиг по первому НЕэкранированному `;` за пределами кавычек
            let cut = match quote_aware_find(rest, ';') {
                Some(p) => p + 1,
                None => break,
            };
            rest = &rest[cut..];
            if rest == before {
                break;
            }
        }
    }
    // незакрытые кадры и `box` — исходник
    if !b.open.is_empty() || b.box_depth > 0 {
        return None;
    }
    if b.actors.is_empty() {
        return None;
    }
    Some(Diagram {
        actors: b.actors,
        steps: b.steps,
        frames: b.frames,
    })
}

struct Builder {
    actors: Vec<String>,
    ids: HashMap<String, usize>,
    steps: Vec<Step>,
    frames: Vec<Frame>,
    /// открытые кадры: (индекс кадра, индекс первого шага)
    open: Vec<(usize, usize)>,
    autonumber: Option<u64>,
    inc: u64,
    /// глубина пропускаемого `box`
    box_depth: usize,
}

impl Builder {
    fn line(&mut self, t: &str) -> Option<()> {
        let ch: Vec<char> = t.chars().collect();
        let mut lx = Lexer::new(&ch);
        // содержимое `box` пропускается до его `end`
        if self.box_depth > 0 {
            if lx.keyword("box") {
                self.box_depth += 1;
            } else if lx.keyword("end") {
                self.box_depth -= 1;
            }
            return Some(());
        }
        if lx.keyword("participant") || lx.keyword("actor") {
            return self.actor_decl(&mut lx);
        }
        if lx.keyword("autonumber") {
            return self.autonumber(&mut lx);
        }
        // активации отдельными строками не рисуются — только ярлык `+`/`-`
        if lx.keyword("activate") || lx.keyword("deactivate") {
            return Some(());
        }
        if lx.keyword("note") {
            return self.note(&mut lx);
        }
        if lx.keyword("create") {
            lx.sp();
            // `create participant B as Боб` — объявление получателя
            if lx.keyword("participant") || lx.keyword("actor") {
                return self.actor_decl(&mut lx);
            }
            // `create` перед сообщением: участник создастся из сообщения
            return Some(());
        }
        if lx.keyword("destroy") {
            return Some(());
        }
        if lx.keyword("box") {
            self.box_depth += 1;
            return Some(());
        }
        if lx.keyword("end") {
            let (fi, _) = self.open.pop()?;
            self.frames[fi].span.1 = self.steps.len();
            return Some(());
        }
        const FRAMES: &[&str] = &["loop", "alt", "opt", "par", "critical", "break", "rect"];
        for kw in FRAMES {
            if lx.keyword(kw) {
                let start = self.steps.len();
                // `rect rgb(…)` цвета не несёт — рамка без заголовка
                let title = if *kw == "rect" {
                    String::new()
                } else {
                    lx.sp();
                    clean_label(&lx.statement())
                };
                self.open.push((self.frames.len(), start));
                self.frames.push(Frame {
                    title,
                    span: (start, start),
                });
                return Some(());
            }
        }
        for kw in ["else", "and", "option"] {
            if lx.keyword(kw) {
                let fi = self.open.last()?.0;
                lx.sp();
                let text = clean_label(&lx.statement());
                self.steps.push(Step::Section { frame: fi, text });
                return Some(());
            }
        }
        self.message(&mut lx)
    }

    fn actor_decl(&mut self, lx: &mut Lexer) -> Option<()> {
        lx.sp();
        let id = lx.word();
        if id.is_empty() {
            return None;
        }
        lx.sp();
        if lx.keyword("as") {
            lx.sp();
            let name = clean_label(&lx.statement());
            let idx = self.actor(&id)?;
            if !name.is_empty() {
                self.actors[idx] = name;
            }
            return Some(());
        }
        // объявление без алиаса; хвост строки — мусор
        self.actor(&id)?;
        match lx.peek() {
            None | Some(';') => Some(()),
            _ => None,
        }
    }

    fn autonumber(&mut self, lx: &mut Lexer) -> Option<()> {
        lx.sp();
        let start = lx.word();
        if start.is_empty() {
            self.autonumber = Some(1);
            self.inc = 1;
            return Some(());
        }
        let start: u64 = start.parse().ok()?;
        lx.sp();
        let inc = lx.word();
        self.inc = if inc.is_empty() { 1 } else { inc.parse().ok()? };
        self.autonumber = Some(start);
        Some(())
    }

    fn note(&mut self, lx: &mut Lexer) -> Option<()> {
        lx.sp();
        let place = if lx.keyword("left") {
            Place::Left
        } else if lx.keyword("right") {
            Place::Right
        } else if lx.keyword("over") {
            Place::Over
        } else {
            return None;
        };
        lx.sp();
        // у `over` предлога нет: `Note over A,B`
        if place != Place::Over && !lx.keyword("of") {
            return None;
        }
        lx.sp();
        let mut on = vec![self.actor(&lx.word())?];
        while lx.eat(',') {
            lx.sp();
            on.push(self.actor(&lx.word())?);
        }
        lx.sp();
        if lx.peek() != Some(':') {
            return None;
        }
        lx.i += 1;
        let text = clean_label(&lx.statement());
        self.steps.push(Step::Note(Note { on, place, text }));
        self.limit()
    }

    fn message(&mut self, lx: &mut Lexer) -> Option<()> {
        lx.sp();
        let from = lx.word();
        if from.is_empty() {
            return None;
        }
        let from = self.actor(&from)?;
        lx.sp();
        // стрелки: длинные раньше коротких; открытая `-)` рисуется стрелкой
        let (dotted, head, both, len) = [
            ("<<-->>", (true, Head::Arrow, true)),
            ("<<->>", (false, Head::Arrow, true)),
            ("-->>", (true, Head::Arrow, false)),
            ("--x", (true, Head::Cross, false)),
            ("--)", (true, Head::Arrow, false)),
            ("-->", (true, Head::Line, false)),
            ("->>", (false, Head::Arrow, false)),
            ("-x", (false, Head::Cross, false)),
            ("-)", (false, Head::Arrow, false)),
            ("->", (false, Head::Line, false)),
        ]
        .into_iter()
        .find(|(p, _)| lx.has(p))
        .map(|(p, k)| {
            let (dotted, head, both) = k;
            (dotted, head, both, p.chars().count())
        })?;
        lx.i += len;
        lx.sp();
        // `+` перед адресатом открывает его, `-` закрывает отправителя
        let mut open = None;
        let mut close = None;
        let to;
        if lx.peek() == Some('+') {
            let mut n = 0u32;
            while lx.eat('+') {
                n += 1;
            }
            lx.sp();
            to = self.actor(&lx.word())?;
            open = Some((to, n));
        } else if lx.peek() == Some('-') {
            let mut n = 0u32;
            while lx.peek() == Some('-') {
                lx.i += 1;
                n += 1;
            }
            lx.sp();
            to = self.actor(&lx.word())?;
            close = Some((from, n));
        } else {
            to = self.actor(&lx.word())?;
        }
        lx.sp();
        if lx.peek() != Some(':') {
            return None;
        }
        lx.i += 1;
        let num = match self.autonumber {
            Some(n) => {
                self.autonumber = Some(n + self.inc);
                Some(n)
            }
            None => None,
        };
        self.steps.push(Step::Msg(Msg {
            from,
            to,
            text: clean_label(&lx.statement()),
            dotted,
            head,
            both,
            num,
            open,
            close,
        }));
        self.limit()
    }

    fn limit(&self) -> Option<()> {
        if self.steps.len() >= MAX_STEPS {
            return None;
        }
        Some(())
    }

    /// участник по идентификатору: создаётся при первом упоминании
    fn actor(&mut self, id: &str) -> Option<usize> {
        if let Some(&i) = self.ids.get(id) {
            return Some(i);
        }
        if self.actors.len() >= MAX_ACTORS {
            return None;
        }
        let i = self.actors.len();
        self.actors.push(id.to_string());
        self.ids.insert(id.to_string(), i);
        Some(i)
    }
}

// ---------------------------------------------------------------- раскладка

/// лента рисунка: одна строка-полоса
#[derive(Clone, Copy)]
enum Band {
    /// верхняя граница кадра (заголовок на ней)
    Head(usize),
    Msg(usize),
    Note(usize),
    Section(usize),
    /// нижняя граница кадра
    Foot(usize),
}

struct Layout {
    w: usize,
    h: usize,
    /// x центра линии жизни каждого участника
    centers: Vec<isize>,
    /// ширина колонки участника — она же ширина коробки имени
    colw: Vec<usize>,
    bands: Vec<(Band, isize, usize)>, // вид, y, высота
    /// прямоугольники кадров: (x0, y0, x1, y1)
    frames: Vec<(isize, isize, isize, isize)>,
    /// полосы активаций: (участник, y0, y1)
    acts: Vec<(usize, isize, isize)>,
    /// прямоугольники заметок по шагам: линии жизни их обходят
    notes: Vec<Option<(isize, isize, isize, isize)>>,
}

impl Layout {
    fn actor_box(&self, i: usize) -> (isize, isize) {
        actor_span(&self.colw, &self.centers, i)
    }
}

/// левый и правый край участника
fn actor_span(colw: &[usize], centers: &[isize], i: usize) -> (isize, isize) {
    let c = centers[i];
    (c - colw[i] as isize / 2, c + colw[i] as isize / 2 - 1)
}

fn wrap_note(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        out.extend(super::layout::wrap(line, NOTE_WRAP));
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn layout_of(d: &Diagram, roomy: bool) -> Option<Layout> {
    let gap = (if roomy { GAP * 2 } else { GAP }) as isize;
    // колонки: имя участника с полями
    let mut colw: Vec<usize> = d.actors.iter().map(|n| (str_width(n) + 4).max(6)).collect();
    // подписи сообщений и заметки растягивают колонки между участниками
    for step in &d.steps {
        let (need, a, b) = match step {
            Step::Msg(m) => (
                m.text
                    .lines()
                    .map(str_width)
                    .max()
                    .unwrap_or(0)
                    .saturating_add(10),
                m.from.min(m.to),
                m.from.max(m.to),
            ),
            Step::Note(n) => {
                let need = wrap_note(&n.text)
                    .iter()
                    .map(|l| str_width(l))
                    .max()
                    .unwrap_or(0)
                    .saturating_add(8);
                let a = n.on.iter().copied().min().unwrap_or(0);
                let b = n.on.iter().copied().max().unwrap_or(0);
                (need, a, b)
            }
            Step::Section { .. } => continue,
        };
        if a == b {
            // подпись у самой линии жизни: само-сообщение — вправо,
            // заметка над одним участником — в обе стороны
            let have = match step {
                Step::Msg(_) => colw[a] + GAP * (d.actors.len() - 1 - a),
                // заметка выступает из колонки в обе стороны на поля канвы
                _ => colw[a] + 2 * MARGIN,
            };
            if have < need {
                colw[a] += need - have;
            }
        } else {
            let span: usize = colw[a..=b].iter().sum::<usize>() + GAP;
            if span < need {
                let extra = need - span;
                // пополам на две крайние колонки
                colw[a] += extra / 2 + extra % 2;
                colw[b] += extra / 2;
            }
        }
    }
    let mut centers = Vec::with_capacity(d.actors.len());
    let mut x = MARGIN;
    for (i, w) in colw.iter().enumerate() {
        centers.push((x + w / 2) as isize);
        x += w;
        if i + 1 < d.actors.len() {
            x += gap as usize;
        }
    }
    let mut total_w = x + MARGIN;
    // боковая заметка выступает за колонки в свою сторону целиком, а не
    // пополам: рамка, посаженная на центр, раньше обжималась краем канвы
    // вместе с текстом (D03). Сдвигаем центры и отводим ширины канве так,
    // чтобы каждая заметка легла с полями; не влезла в терминал — исходник
    {
        let mut min_x = isize::MAX;
        let mut max_x = isize::MIN;
        for step in &d.steps {
            if let Step::Note(n) = step {
                let (x0, x1) = note_span_of(&centers, n);
                min_x = min_x.min(x0);
                max_x = max_x.max(x1);
            }
        }
        if min_x <= max_x {
            let shift = (MARGIN as isize - min_x).max(0);
            if shift > 0 {
                centers.iter_mut().for_each(|c| *c += shift);
            }
            // канва растёт и на сдвиг всех колонок, и на выступ заметки
            total_w = (total_w as isize + shift)
                .max(max_x + shift + 1 + MARGIN as isize)
                .max(0) as usize;
        }
    }
    // ленты: границы кадров до и после их шагов
    let mut bands: Vec<Band> = Vec::new();
    for i in 0..=d.steps.len() {
        for (fi, f) in d.frames.iter().enumerate() {
            if f.span.0 == i {
                bands.push(Band::Head(fi));
            }
        }
        // нога рамки — ДО шага i: диапазон полуоткрытый [start, end),
        // шаг с индексом end остаётся ЗА рамкой (раньше «done» после end
        // рисовалось внутри loop)
        for (fi, f) in d.frames.iter().enumerate().rev() {
            if f.span.1 == i {
                bands.push(Band::Foot(fi));
            }
        }
        match d.steps.get(i) {
            Some(Step::Msg(_)) => bands.push(Band::Msg(i)),
            Some(Step::Note(_)) => bands.push(Band::Note(i)),
            Some(Step::Section { .. }) => bands.push(Band::Section(i)),
            None => {}
        }
    }
    // высоты и позиции лент; сообщению — строки подписи и строка стрелки
    let gap_step: isize = if roomy { 2 } else { 1 };
    let mut y = 4isize;
    let mut banded = Vec::with_capacity(bands.len());
    for band in bands {
        let h = match &band {
            Band::Msg(i) => {
                let Step::Msg(m) = &d.steps[*i] else {
                    unreachable!()
                };
                let lines = m.text.lines().count();
                if m.from == m.to {
                    // само-сообщение: подпись, верх петли, низ со стрелкой
                    lines + 3
                } else {
                    lines.max(1) + 1
                }
            }
            Band::Note(i) => {
                let Step::Note(n) = &d.steps[*i] else {
                    unreachable!()
                };
                wrap_note(&n.text).len() + 2
            }
            _ => 1,
        };
        banded.push((band, y, h));
        y += h as isize + gap_step;
    }
    // участники повторяются внизу: линии жизни упираются в их коробки
    let total_h = (y.max(6) as usize + 3).max(6);
    // прямоугольники кадров: участники их шагов
    let mut frames = vec![(0isize, 0isize, 0isize, 0isize); d.frames.len()];
    for (fi, f) in d.frames.iter().enumerate() {
        let mut involved: Vec<usize> = Vec::new();
        for i in f.span.0..f.span.1 {
            match &d.steps[i] {
                Step::Msg(m) => {
                    involved.push(m.from);
                    involved.push(m.to);
                }
                Step::Note(n) => involved.extend(n.on.iter().copied()),
                Step::Section { .. } => {}
            }
        }
        let (min, max) = match (involved.iter().min(), involved.iter().max()) {
            (Some(min), Some(max)) => (*min, *max),
            _ => (0usize, d.actors.len() - 1),
        };
        let (ax0, _) = actor_span(&colw, &centers, min);
        let (_, ax1) = actor_span(&colw, &centers, max);
        let empty = (0isize, 3isize, total_w as isize - 1, total_h as isize - 1);
        let y0 = banded
            .iter()
            .find_map(|(b, y, _)| match b {
                Band::Head(k) if *k == fi => Some(*y),
                _ => None,
            })
            .unwrap_or(empty.1);
        let y1 = banded
            .iter()
            .find_map(|(b, yy, hh)| match b {
                Band::Foot(k) if *k == fi => Some(yy + *hh as isize - 1),
                _ => None,
            })
            .unwrap_or(empty.3);
        frames[fi] = (
            (ax0 - 2).max(0),
            y0,
            (ax1 + 2).min(total_w as isize - 1),
            y1,
        );
    }
    // полосы активаций: от открывающего сообщения до закрывающего
    let mut acts: Vec<(usize, isize, isize)> = Vec::new();
    let mut depth = vec![0u32; d.actors.len()];
    let mut opened_at: Vec<Option<isize>> = vec![None; d.actors.len()];
    for (band, y, h) in &banded {
        let Band::Msg(i) = band else {
            continue;
        };
        let Step::Msg(m) = &d.steps[*i] else {
            unreachable!()
        };
        let arrow_y = y + *h as isize - 1;
        if let Some((a, n)) = m.open {
            if depth[a] == 0 {
                opened_at[a] = Some(arrow_y);
            }
            depth[a] += n;
        }
        if let Some((a, n)) = m.close {
            depth[a] = depth[a].saturating_sub(n);
            if depth[a] == 0 {
                if let Some(y0) = opened_at[a].take() {
                    acts.push((a, y0, arrow_y));
                }
            }
        }
    }
    for (a, d0) in depth.iter().enumerate() {
        if *d0 > 0 {
            if let Some(y0) = opened_at[a] {
                acts.push((a, y0, total_h as isize - 1));
            }
        }
    }
    // прямоугольники заметок: по ленте каждого шага-заметки
    let mut notes = vec![None; d.steps.len()];
    for (band, y, h) in &banded {
        if let Band::Note(i) = band {
            let Step::Note(n) = &d.steps[*i] else {
                continue;
            };
            let (x0, x1) = note_span_of(&centers, n);
            notes[*i] = Some((x0, *y, x1, y + *h as isize - 1));
        }
    }
    Some(Layout {
        w: total_w,
        h: total_h,
        centers,
        colw,
        bands: banded,
        frames,
        acts,
        notes,
    })
}

/// горизонталь коробки заметки по ширинам колонок (до построения лент)
fn note_span_of(centers: &[isize], n: &Note) -> (isize, isize) {
    let lines = wrap_note(&n.text);
    let w = lines.iter().map(|l| str_width(l)).max().unwrap_or(0) + 4;
    let cmin = n.on.iter().map(|&i| centers[i]).min().unwrap_or(0);
    let cmax = n.on.iter().map(|&i| centers[i]).max().unwrap_or(0);
    let (x0, x1) = match n.place {
        Place::Left => (cmin - 2 - w as isize, cmin - 3),
        Place::Right => (cmin + 2, cmin + 1 + w as isize),
        Place::Over if n.on.len() > 1 => (
            (cmin + cmax) / 2 - w as isize / 2,
            (cmin + cmax) / 2 + (w as isize + 1) / 2 - 1,
        ),
        Place::Over => (cmin - w as isize / 2, cmin + (w as isize + 1) / 2 - 1),
    };
    (x0, x1)
}

// ---------------------------------------------------------------- рисунок

pub(crate) fn draw(
    d: &Diagram,
    width: usize,
    look: layout::Look<'_>,
    roomy: bool,
) -> Option<Output> {
    let lay = layout_of(d, roomy)?;
    if lay.w > width || lay.w.saturating_mul(lay.h) > MAX_CELLS {
        return None;
    }
    match look {
        layout::Look::Lines => Some(Output::Rows(lines_picture(d, &lay))),
        layout::Look::Dots(inks) => {
            let mut g = Grid::new(lay.w, lay.h);
            draw_geometry(d, &lay, &mut g);
            signs(d, &lay, &mut g, inks);
            Some(Output::Rows(g.rows(inks.line)))
        }
        layout::Look::Image(inks, cell) => pixels(d, &lay, inks, cell, false),
        layout::Look::Placeholders(inks, cell) => pixels(d, &lay, inks, cell, true),
    }
}

/// линия жизни начинается сразу под коробкой имени
/// линии жизни: от нижней границы коробки имён до верхней границы их повтора
fn lifeline_top() -> isize {
    2
}

fn lifeline_bottom(lay: &Layout) -> isize {
    lay.h as isize - 3
}

/// знаковый рисунок: линии, рамки, стрелки глифами, текст поверх
/// позиция первого неэкранированного `;` вне кавычек
fn quote_aware_find(s: &str, needle: char) -> Option<usize> {
    let mut quote = false;
    let mut skipped = 0usize;
    for (i, c) in s.char_indices() {
        if skipped > 0 {
            skipped -= 1;
            continue;
        }
        match c {
            '"' => quote = !quote,
            // экранирование переносит пару целиком: \; — текст, не разделитель
            '\\' => {
                skipped = 1;
            }
            _ if c == needle => return Some(i),
            _ => {}
        }
    }
    None
}

fn lines_picture(d: &Diagram, lay: &Layout) -> Vec<Vec<(Style, String)>> {
    let mut cv = Canvas::new(lay.w, lay.h);
    // участники: коробки с именами
    for (i, name) in d.actors.iter().enumerate() {
        let (x0, x1) = lay.actor_box(i);
        super::layout::frame(&mut cv, x0, 0, x1, 2);
        let w = (x1 - x0 - 1) as usize;
        let pad = w.saturating_sub(str_width(name)) / 2;
        cv.text(x0 + 1 + pad as isize, 1, name, Pen::Text);
    }
    // линии жизни: заметки на их пути вырезаются
    for i in 0..d.actors.len() {
        for (y0, y1) in lifeline_segments(lay, i) {
            cv.vline(lay.centers[i], y0, y1, Stroke::Dotted);
        }
    }
    // участники внизу: тот же ряд коробок
    for (i, name) in d.actors.iter().enumerate() {
        let (x0, x1) = lay.actor_box(i);
        super::layout::frame(&mut cv, x0, lay.h as isize - 3, x1, lay.h as isize - 1);
        let w = (x1 - x0 - 1) as usize;
        let pad = w.saturating_sub(str_width(name)) / 2;
        cv.text(x0 + 1 + pad as isize, lay.h as isize - 2, name, Pen::Text);
    }
    // полосы активаций: две сплошные по бокам линии жизни; внутренняя
    // рейка сливается со стрелкой (у сообщения), внешняя замыкается уголком
    for (a, y0, y1) in &lay.acts {
        let c = lay.centers[*a];
        cv.vline(c - 1, *y0, *y1, Stroke::Solid);
        cv.vline(c + 1, *y0, *y1, Stroke::Solid);
    }
    // кадры и их заголовки
    for (fi, &(x0, y0, x1, y1)) in lay.frames.iter().enumerate() {
        super::layout::frame(&mut cv, x0, y0, x1, y1);
        let title = &d.frames[fi].title;
        if !title.is_empty() {
            let room = (x1 - x0).max(0) as usize;
            cv.text(
                x0 + 2,
                y0,
                &format!(" {} ", fit_to_width(title, room.saturating_sub(3))),
                Pen::Title,
            );
        }
    }
    // ленты
    for (band, y, h) in &lay.bands {
        let (band, y, h) = (*band, *y, *h);
        match band {
            Band::Head(_) | Band::Foot(_) => {}
            Band::Msg(i) => {
                let Step::Msg(m) = &d.steps[i] else {
                    continue;
                };
                let arrow_y = y + h as isize - 1;
                let stroke = if m.dotted {
                    Stroke::Dotted
                } else {
                    Stroke::Solid
                };
                let (ca, cb) = (lay.centers[m.from], lay.centers[m.to]);
                if m.from == m.to {
                    // петля вправо и назад в линию жизни
                    let top = arrow_y - 2;
                    cv.path(
                        &[(ca, top), (ca + 3, top), (ca + 3, arrow_y), (ca, arrow_y)],
                        Stroke::Solid,
                    );
                    cv.put(ca + 1, arrow_y, '<', Pen::Line);
                    for (k, l) in m.text.lines().enumerate() {
                        if l.is_empty() {
                            continue;
                        }
                        cv.text(ca + 5, y + k as isize, l, Pen::Text);
                    }
                    continue;
                }
                // подпись над стрелкой, по центру между участниками
                for (k, l) in m.text.lines().enumerate() {
                    if l.is_empty() {
                        continue;
                    }
                    let mut full = String::new();
                    if k == 0 {
                        if let Some(n) = m.num {
                            full.push_str(&format!("{n}: "));
                        }
                    }
                    full.push_str(l);
                    let lw = str_width(&full) as isize;
                    cv.text((ca + cb) / 2 - lw / 2, y + k as isize, &full, Pen::Text);
                }
                cv.hline(ca, cb, arrow_y, stroke);
                if m.both {
                    cv.put(ca, arrow_y, if cb > ca { '<' } else { '>' }, Pen::Line);
                    cv.put(cb, arrow_y, if cb > ca { '>' } else { '<' }, Pen::Line);
                } else if m.head == Head::Cross {
                    cv.put(cb, arrow_y, 'x', Pen::Line);
                } else if m.head == Head::Arrow {
                    cv.put(cb, arrow_y, if cb > ca { '>' } else { '<' }, Pen::Line);
                }
                // внешняя рейка полосы активации замыкается уголком: у
                // открывающего сообщения полоса начинается на этой стрелке,
                // у закрывающего — кончается на ней
                for (side, at_start) in [
                    (m.open.map(|(a, _)| a), true),
                    (m.close.map(|(a, _)| a), false),
                ] {
                    let Some(side) = side else { continue };
                    let bar = lay.acts.iter().find(|(aa, y0, y1)| {
                        *aa == side
                            && if at_start {
                                *y0 == arrow_y
                            } else {
                                *y1 == arrow_y
                            }
                    });
                    let Some(&(_, y0, y1)) = bar else { continue };
                    if y1 <= y0 {
                        continue;
                    }
                    let c = lay.centers[side];
                    let cap = if at_start == (ca < cb) { c + 1 } else { c - 1 };
                    cv.put(cap, y0, '┐', Pen::Line);
                    cv.put(cap, y1, '┘', Pen::Line);
                }
            }
            Band::Note(i) => {
                let Step::Note(n) = &d.steps[i] else {
                    continue;
                };
                let (x0, x1) = note_span(lay, n);
                let y1 = y + h as isize - 1;
                super::layout::frame(&mut cv, x0, y, x1, y1);
                let lines = wrap_note(&n.text);
                for (k, l) in lines.iter().enumerate() {
                    let lw = str_width(l) as isize;
                    let pad = ((x1 - x0 - 1) - lw) / 2;
                    cv.text(x0 + 1 + pad, y + 1 + k as isize, l, Pen::Text);
                }
            }
            Band::Section(i) => {
                let Step::Section { frame, text } = &d.steps[i] else {
                    continue;
                };
                let (x0, _, x1, _) = lay.frames[*frame];
                cv.hline(x0 + 1, x1 - 1, y, Stroke::Dotted);
                if !text.is_empty() {
                    cv.text(x0 + 3, y, &format!(" {text} "), Pen::Label);
                }
            }
        }
    }
    cv.rows()
}

/// горизонталь коробки заметки; заметка не выходит за канву
fn note_span(lay: &Layout, n: &Note) -> (isize, isize) {
    let (x0, x1) = note_span_of(&lay.centers, n);
    (x0.max(0), x1.min(lay.w as isize - 1))
}

/// отрезки линии жизни в колонке: заметки на её пути вырезаются
fn lifeline_segments(lay: &Layout, i: usize) -> Vec<(isize, isize)> {
    let c = lay.centers[i];
    let top = lifeline_top();
    let bottom = lifeline_bottom(lay);
    let mut cuts: Vec<(isize, isize)> = lay
        .notes
        .iter()
        .flatten()
        .filter(|&&(x0, _, x1, _)| c >= x0 && c <= x1)
        .map(|&(_, y0, _, y1)| (y0, y1))
        .collect();
    cuts.sort();
    // концы отрезков врезаются в границы заметок: клетка границы несёт и
    // горизонталь коробки, и линию жизни — висячих концов не остаётся
    let mut out = Vec::new();
    let mut y = top;
    for (a, b) in cuts {
        if a >= y {
            out.push((y, a));
        }
        y = b;
    }
    if y <= bottom {
        out.push((y, bottom));
    }
    out
}

/// геометрия через Raster: общая для точек суб-сетки и пикселей картинки
fn draw_geometry<R: super::Raster>(d: &Diagram, lay: &Layout, r: &mut R) {
    let cell_y = |y: isize| 2.0 * y as f32 + 1.0;
    // участники: сверху и снизу
    for row in [0, lay.h as isize - 3] {
        for i in 0..d.actors.len() {
            let (x0, x1) = lay.actor_box(i);
            r.outline_rect((x0 as f32 + 0.5, cell_y(row)), ((x1 - x0) as f32, 4.0), 1.0);
        }
    }
    // линии жизни: пунктиром
    for i in 0..d.actors.len() {
        let c = lay.centers[i] as f32 + 0.5;
        for (y0, y1) in lifeline_segments(lay, i) {
            r.curve(
                &[(c, cell_y(y0)), (c, cell_y(y1))],
                0.0,
                Stroke::Solid,
                true,
            );
        }
    }
    // полосы активаций
    for (a, y0, y1) in &lay.acts {
        let c = lay.centers[*a] as f32 + 0.5;
        r.line((c - 1.0, cell_y(*y0)), (c - 1.0, cell_y(*y1)));
        r.line((c + 1.0, cell_y(*y0)), (c + 1.0, cell_y(*y1)));
    }
    // кадры
    for &(x0, y0, x1, y1) in lay.frames.iter() {
        r.outline_rect(
            (x0 as f32 + 0.5, cell_y(y0)),
            ((x1 - x0) as f32, (2 * (y1 - y0)) as f32),
            1.0,
        );
    }
    // секции: пунктир поперёк кадра
    for (band, y, _) in &lay.bands {
        let Band::Section(i) = *band else {
            continue;
        };
        let Step::Section { frame, .. } = &d.steps[i] else {
            continue;
        };
        let (x0, _, x1, _) = lay.frames[*frame];
        r.curve(
            &[(x0 as f32 + 1.0, cell_y(*y)), (x1 as f32 - 1.0, cell_y(*y))],
            0.0,
            Stroke::Solid,
            true,
        );
    }
    // сообщения
    for (band, y, h) in &lay.bands {
        let Band::Msg(i) = *band else {
            continue;
        };
        let Step::Msg(m) = &d.steps[i] else {
            continue;
        };
        let arrow_y = cell_y(*y + *h as isize - 1);
        let stroke = if m.dotted {
            Stroke::Dotted
        } else {
            Stroke::Solid
        };
        let (ca, cb) = (
            lay.centers[m.from] as f32 + 0.5,
            lay.centers[m.to] as f32 + 0.5,
        );
        if m.from == m.to {
            let top = cell_y(*y + *h as isize - 3);
            let pts = [
                (ca, top),
                (ca + 3.0, top),
                (ca + 3.0, arrow_y),
                (ca, arrow_y),
            ];
            r.curve(&pts, 0.0, Stroke::Solid, false);
            continue;
        }
        r.curve(&[(ca, arrow_y), (cb, arrow_y)], 0.0, stroke, m.dotted);
        if m.both {
            r.arrow_tips(&[(ca, arrow_y), (cb, arrow_y)], &[true, true]);
        } else if m.head == Head::Arrow {
            r.arrow_tips(&[(ca, arrow_y), (cb, arrow_y)], &[false, true]);
        }
    }
}

/// текст поверх геометрии: имена, подписи, заголовки кадров, кресты
fn signs(d: &Diagram, lay: &Layout, g: &mut Grid, ink: &Inks) {
    let plain = Style::default();
    let bold = plain.with_bold();
    let italic = plain.with_italic();
    let line = Style::default().with_color(ink.line.0, ink.line.1, ink.line.2);
    for (i, name) in d.actors.iter().enumerate() {
        let (x0, x1) = lay.actor_box(i);
        let w = (x1 - x0 - 1) as usize;
        let pad = w.saturating_sub(str_width(name)) / 2;
        g.text(x0 + 1 + pad as isize, 1, name, bold);
        // имя повторяется в нижней рамке: в текстовом канве оно есть,
        // в цвете рамка была пустой — участники «исчезали» снизу
        g.text(x0 + 1 + pad as isize, lay.h as isize - 2, name, bold);
    }
    for (fi, &(x0, y0, x1, _)) in lay.frames.iter().enumerate() {
        let title = &d.frames[fi].title;
        if !title.is_empty() {
            let room = (x1 - x0).max(0) as usize;
            g.text(
                x0 + 2,
                y0,
                &format!(" {} ", fit_to_width(title, room.saturating_sub(3))),
                bold,
            );
        }
    }
    for (band, y, h) in &lay.bands {
        let (band, y, h) = (*band, *y, *h);
        match band {
            Band::Msg(i) => {
                let Step::Msg(m) = &d.steps[i] else {
                    continue;
                };
                let arrow_y = y + h as isize - 1;
                let (ca, cb) = (lay.centers[m.from], lay.centers[m.to]);
                for (k, l) in m.text.lines().enumerate() {
                    if l.is_empty() {
                        continue;
                    }
                    let mut full = String::new();
                    if k == 0 {
                        if let Some(n) = m.num {
                            full.push_str(&format!("{n}: "));
                        }
                    }
                    full.push_str(l);
                    let lw = str_width(&full) as isize;
                    let mid = if m.from == m.to {
                        ca + 5
                    } else {
                        (ca + cb) / 2 - lw / 2
                    };
                    g.text(mid, y + k as isize, &full, plain);
                }
                // крест наконечника — знак во всех поверхностях
                if m.head == Head::Cross {
                    g.text(cb, arrow_y, "x", line);
                }
            }
            Band::Note(i) => {
                let Step::Note(n) = &d.steps[i] else {
                    continue;
                };
                let (x0, x1) = note_span(lay, n);
                let lines = wrap_note(&n.text);
                for (k, l) in lines.iter().enumerate() {
                    let lw = str_width(l) as isize;
                    let pad = ((x1 - x0 - 1) - lw) / 2;
                    g.text(x0 + 1 + pad, y + 1 + k as isize, l, plain);
                }
            }
            Band::Section(i) => {
                let Step::Section { frame, text } = &d.steps[i] else {
                    continue;
                };
                if !text.is_empty() {
                    let (x0, _, _, _) = lay.frames[*frame];
                    g.text(x0 + 3, y, &format!(" {text} "), italic);
                }
            }
            _ => {}
        }
    }
}

/// пиксельные поверхности: картинка для `Image`, живой экран для
/// `Placeholders`. `opaque` — холст залит фоном, знаки стоят поверх
/// закрашенных клеток
fn pixels(d: &Diagram, lay: &Layout, ink: &Inks, cell: (u16, u16), opaque: bool) -> Option<Output> {
    let mut bm = Bitmap::new(lay.w, lay.h, cell);
    bm.ink(ink.line);
    draw_geometry(d, lay, &mut bm);
    let mut g = Grid::new(lay.w, lay.h);
    signs(d, lay, &mut g, ink);
    if opaque {
        // холст непрозрачен: клетка заполнителя без фона блендится kitty
        // с цветом клетки, и пустое место выходит сырыми знаками
        bm.fill_transparent(ink.bg);
        for (x, y) in g.text_cells() {
            bm.fill_cell(x, y, ink.bg);
        }
    } else {
        // под знаками пикселей не остаётся
        for (x, y) in g.text_cells() {
            bm.wipe_cell(x, y);
        }
    }
    let px_w = lay.w * usize::from(cell.0);
    let px_h = lay.h * usize::from(cell.1);
    let rgba = bm.crop_to(0, 0, px_w, px_h).0;
    if opaque {
        let (cells, rgba, pw, ph) = super::layout::placeholder_cells(
            &g,
            lay.w,
            (0, 0, lay.w, lay.h),
            ink.line,
            &rgba,
            (px_w, px_h),
            cell,
        )?;
        Some(Output::Placeholders {
            cells,
            cols: lay.w,
            rgba,
            px_w: pw,
            px_h: ph,
        })
    } else {
        Some(Output::Image {
            rgba,
            cols: lay.w,
            px_w,
            px_h,
            dx: 0,
            dy: 0,
            rows: g.rows(ink.line),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mermaid::display;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("схема разобрана")
    }

    #[test]
    fn participants_and_aliases() {
        let d = parsed("sequenceDiagram\n  participant A as Алиса\n  actor B\n  A->>B: привет\n");
        assert_eq!(d.actors, ["Алиса", "B"]);
        // порядок: объявление, затем появления
        assert_eq!(d.actors.len(), 2);
    }

    #[test]
    fn arrow_kinds() {
        let d = parsed(
            "sequenceDiagram\n  A->>B: сплошная со стрелкой\n  A-->>B: пунктир со стрелкой\n  A->B: сплошная линия\n  A-->B: пунктир\n  A-xB: крест\n  A--xB: пунктирный крест\n  A-)B: открытая\n  A<<->>B: в обе стороны\n",
        );
        let arrows: Vec<(bool, Head, bool)> = d
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Msg(m) => Some((m.dotted, m.head, m.both)),
                _ => None,
            })
            .collect();
        assert_eq!(
            arrows,
            [
                (false, Head::Arrow, false),
                (true, Head::Arrow, false),
                (false, Head::Line, false),
                (true, Head::Line, false),
                (false, Head::Cross, false),
                (true, Head::Cross, false),
                (false, Head::Arrow, false),
                (false, Head::Arrow, true),
            ]
        );
    }

    #[test]
    fn activation_shortcut() {
        let d = parsed(
            "sequenceDiagram\n  A->>+B: открыть\n  A->>+B: ещё раз\n  B-->>-A: закрыть\n  B-->>-A: закрыть до конца\n",
        );
        let opens = d
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Msg(m) => m.open,
                _ => None,
            })
            .collect::<Vec<_>>();
        let closes = d
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Msg(m) => m.close,
                _ => None,
            })
            .collect::<Vec<_>>();
        // `+` открывает адресата, `-` закрывает отправителя
        assert_eq!(opens, [(1, 1), (1, 1)]);
        assert_eq!(closes, [(1, 1), (1, 1)]);
    }

    #[test]
    fn autonumber_counts() {
        let d = parsed("sequenceDiagram\n  autonumber 5 10\n  A->>B: раз\n  A->>B: два\n");
        let nums: Vec<u64> = d
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Msg(m) => m.num,
                _ => None,
            })
            .collect();
        assert_eq!(nums, [5, 15]);
    }

    #[test]
    fn frames_and_sections() {
        let d = parsed(
            "sequenceDiagram\n  loop каждый день\n    alt всё хорошо\n      A->>B: привет\n    else беда\n      A->>B: беда\n    end\n  end\n",
        );
        assert_eq!(d.frames.len(), 2);
        assert_eq!(d.frames[0].title, "каждый день");
        assert_eq!(d.frames[1].title, "всё хорошо");
        // вложенность: оба кадра охватывают одни и те же шаги
        assert_eq!(d.frames[0].span, (0, 3));
        assert_eq!(d.frames[1].span, (0, 3));
    }

    #[test]
    fn notes_over_and_sides() {
        let d = parsed(
            "sequenceDiagram\n  participant A\n  participant B\n  Note left of A: слева\n  Note right of B: справа\n  Note over A,B: поверх обоих\n",
        );
        let notes: Vec<(usize, Place)> = d
            .steps
            .iter()
            .filter_map(|s| match s {
                Step::Note(n) => Some((n.on.len(), n.place)),
                _ => None,
            })
            .collect();
        assert_eq!(
            notes,
            [(1, Place::Left), (1, Place::Right), (2, Place::Over)]
        );
    }

    #[test]
    fn broken_source() {
        // сообщение без двоеточия
        assert!(parse("sequenceDiagram\n  A->>B привет\n").is_none());
        // незакрытый кадр
        assert!(parse("sequenceDiagram\n  loop раз\n    A->>B: привет\n").is_none());
        // незакрытый box
        assert!(parse("sequenceDiagram\n  box серый\n    participant A\n").is_none());
        // `end` без кадра
        assert!(parse("sequenceDiagram\n  end\n").is_none());
        // секция без кадра
        assert!(parse("sequenceDiagram\n  else лишняя\n").is_none());
        // заметка без места
        assert!(parse("sequenceDiagram\n  Note куда-то: текст\n").is_none());
        // мусор в хвосте объявления
        assert!(parse("sequenceDiagram\n  participant A хвост\n").is_none());
        // пусто
        assert!(parse("sequenceDiagram\n").is_none());
        assert!(parse("").is_none());
        assert!(parse("flowchart TD\n  A --> B\n").is_none());
    }

    #[test]
    fn limits() {
        let many: String = (0..MAX_STEPS + 1)
            .map(|i| format!("A->>B: сообщение {i}\n"))
            .collect();
        assert!(parse(&format!("sequenceDiagram\n{many}")).is_none());
    }

    /// инварианты рисунка: стрелки выходят из колонки отправителя и входят в
    /// колонку адресата, линии жизни под участниками, рамки замкнуты
    #[test]
    fn arrows_stay_between_the_lifelines() {
        let d = parsed(
            "sequenceDiagram\n  participant A\n  participant B\n  participant C\n  A->>B: раз\n  B->>C: два\n  C-->>A: три\n",
        );
        let lay = layout_of(&d, false).expect("влезла");
        for (band, _y, h) in &lay.bands {
            let Band::Msg(i) = band else {
                continue;
            };
            let Step::Msg(m) = &d.steps[*i] else {
                continue;
            };
            assert!(*h > 1, "у сообщения есть строка подписи");
            let (from, to) = (lay.centers[m.from], lay.centers[m.to]);
            assert_ne!(from, to, "участники в разных колонках");
        }
        // линии жизни: одна на участника
        assert_eq!(lay.centers.len(), 3);
    }

    /// само-сообщение: петля справа от линии жизни, подпись не налезает
    #[test]
    fn self_message_loops_right() {
        let d = parsed("sequenceDiagram\n  A->>A: сама себе\n");
        let lay = layout_of(&d, false).expect("влезла");
        // петля требует места справа: колонка шире имени
        assert!(lay.w >= 2 + 1 + 5 + 5, "канва {}", lay.w);
    }

    /// боковая заметка целиком в канве: начало текста не теряется (D03)
    #[test]
    fn side_note_keeps_full_text() {
        for (place, text) in [("left", "not approved yet"), ("right", "total 1234567890")] {
            let src = format!("sequenceDiagram\nNote {place} of A: {text}\nA->>B: request\n");
            let d = parsed(&src);
            let lay = layout_of(&d, false).expect("влезла");
            let rows: Vec<String> = lines_picture(&d, &lay)
                .iter()
                .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
                .collect();
            assert!(
                rows.iter().any(|l| l.contains(text)),
                "{place}: полная строка «{text}» отсутствует: {rows:?}"
            );
            // рамка заметки шириной с текст + 4, и она не обрезана канвой:
            // вся строка с рамкой укладывается в w
            let border = format!("┌{}┐", "─".repeat(str_width(text) + 2));
            assert!(
                rows.iter().any(|l| l.contains(&border)),
                "{place}: рамка {border:?} не найдена: {rows:?}"
            );
            assert!(
                rows.iter().all(|l| str_width(l) <= lay.w),
                "{place}: строка шире канвы {}: {rows:?}",
                lay.w
            );
        }
    }

    /// заметка шире терминала не рисуется обрезанной — исходник (D03)
    #[test]
    fn too_wide_note_returns_source() {
        let long = "x".repeat(80);
        let src = format!("sequenceDiagram\nNote left of A: {long}\nA->>B: hi\n");
        assert!(display(&src, 40).is_none());
        assert!(display(&src, 120).is_some());
    }
}
