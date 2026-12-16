# md2ansi

[![Packaging status: ALT Sisyphus](https://repology.org/badge/version-for-repo/altsisyphus/md2ansi.svg)](https://repology.org/project/md2ansi/versions)

[Русская версия](README.ru.md)

## Contents

1. [Why](#why)
2. [Installation](#installation)
3. [First run](#first-run)
4. [What you will see](#what-you-will-see)
5. [Color](#color)
6. [Formulas](#formulas)
7. [Diagrams](#diagrams)
8. [Editor: `--tui`](#editor---tui)
9. [Midnight Commander](#midnight-commander)
10. [Checking and fixing markup](#checking-and-fixing-markup)
11. [Flag reference](#flag-reference)
12. [Environment](#environment)
13. [Exit codes](#exit-codes)
14. [How it works](#how-it-works)
15. [Tests](#tests)
16. [License](#license)

---

md2ansi turns Markdown into text for the terminal: it reads a file or standard
input, parses the markup, and prints it the way it should look on screen.
Headings stand out, lists get their markers, tables line up in columns, code is
highlighted, LaTeX formulas are drawn with Unicode characters — fractions
with a bar, roots with an overline, superscripts and subscripts — and block
diagrams from `mermaid` fences come out as drawings — whatever the
terminal can do: a sub-pixel image, dots, or line characters.

It is a single executable built from the Rust standard library alone. It needs
no interpreter, no fonts, and no graphical environment: it works over ssh, in a
pipeline, inside `less -R`, and in the built-in viewer of Midnight Commander.
If the terminal cannot do color, md2ansi notices and prints text without escape
sequences; if it cannot do even that, you still get neatly laid-out text.

![The --tui editor: the source on the left, the live preview on the right](docs/screenshot-tui.png)

## Why

Markdown is convenient to write but inconvenient to read in a terminal: a source
full of hash marks, asterisks, and tables made of vertical bars has to be
deciphered by eye. Graphical viewers solve the problem only on a machine that
has a desktop; on a server, in an `ssh` session, or in a file manager you are
left with either the source or makeshift output.

md2ansi fills the niche of a filter, like `cat` or `highlight`: it stores
nothing, needs no configuration, and opens no windows. It can be the last link
of a pipeline, it can take a file from Midnight Commander, or you can edit a
document right in it — with a live preview on the right.

The markup is parsed by a port of the parser of the
[mdreader](https://github.com/bkisonka/mdreader) web editor: CommonMark 0.31.2
with tables and strikethrough from GFM. Conformance is verified against the
official example suite on every build, so the behavior is predictable wherever
the reader already knows Markdown.

## Installation

On [ALT Linux](https://www.altlinux.org/) the package is in the Sisyphus
repository: `apt-get update && apt-get install md2ansi`.

Without a compiler — a ready-made binary from the
[Releases](https://github.com/bkisonka/md2ansi/releases) page: Linux (x86_64
and arm64, static) and macOS (Apple Silicon and Intel). To build it
yourself, the shortest route is crates.io: all you need is Rust 1.70 or
newer, and cargo does the rest:

```sh
cargo install md2ansi
md2ansi --version
```

The binary ends up in `~/.cargo/bin`. The project has no external dependencies
— no libraries, no interpreter, no fonts: only the Rust standard library. The
same from source:

```sh
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/md2ansi ~/.local/bin/md2ansi
```

`install` sets the permissions explicitly — `cp` would apply the current umask
to the copy. Before building, whether from crates.io or from source, you need a
toolchain, and it depends on the system:

| System | What you need |
|:--|:--|
| macOS | Xcode Command Line Tools and Rust (rustup or Homebrew) |
| Linux | `gcc` and Rust; without a compiler, a ready-made binary |
| FreeBSD, OpenBSD, NetBSD, DragonFly BSD | Rust from the system packages |
| Windows | WSL: there is no native build, and the Linux instructions apply inside |

Python is not among the requirements: the tables that depend on Unicode are
part of the source — punctuation and symbol categories in `src/unipunct.rs`,
superscript and subscript characters in `src/math.rs`. Only the first table is
generated, and only when the script itself changes or the project moves to a
new version of Unicode:

```sh
python3 dev/gen_unipunct.py > src/unipunct.rs
cargo fmt
```

Two things to know here. The script has no Unicode database of its own: it
reads the one built into the Python that runs it. The committed table is
Unicode 13.0.0, as in Python 3.9 and 3.10; under a newer Python the same
command silently yields a different table. And the raw output of the script is
not formatted: without `cargo fmt` it does not pass `cargo fmt --check`. The
check of the second table, `dev/verify_script_glyphs.py`, depends on the
Python's Unicode version in the same way: it passes under Python 3.9 and 3.10,
and under newer versions reports the superscript letters that appeared in
Unicode after 13.0.

Step-by-step commands, ready-made binaries, and Midnight Commander are
covered in [install.md](install.md).

## First run

With no arguments, md2ansi reads standard input, so it is handy at the end of a
pipeline:

```sh
md2ansi README.md
git diff | md2ansi
md2ansi doc.md | less -R
```

If there are several files, a header with the file name is printed before each
one. A dash instead of a name means standard input, and it can be mixed with
files.

The width is taken from the `COLUMNS` variable, or from 80 columns when the
variable is not set. The `--width N` flag sets the width explicitly, and
`--no-wrap` turns line wrapping off entirely (hard `<br>` breaks still work).
An overly narrow width is not forbidden — the layout simply turns degenerate —
so in practice there is little point in going below twenty columns.

## What you will see

In color profiles headings get their color and bold weight by level; in
plain-text profiles they are underlined: the first with equals signs, the
second with dashes, and the rest are printed with the hash marks of their
level, so that the levels stay distinguishable without attributes.

Text is wrapped at word boundaries, and the edge of an emphasis span
(`**bold**`, `` `code` ``) never splits a word — otherwise the comma after a
bold word would be torn away from it by a space. A word longer than a line is
cut by cells. Width is measured in terminal cells, not bytes: CJK ideographs
and emoji take two cells, tabs in code blocks expand to four-column stops, and
control characters are shown as notations like `^M` and never reach the screen
as is.

A link is printed as text, and its address as a hint: in parentheses in color
profiles, in angle brackets in plain-text ones. A line break is allowed only
before the hint, so the address is never cut in the middle. If the terminal
supports OSC 8 hyperlinks, the `--osc8` flag turns them on instead of the hint.

Lists get markers: in color profiles these are `•` and numbers, in plain-text
profiles a dash, as in the source. Code blocks are highlighted when the language
is given: keywords, strings, comments, and numbers for rust, javascript and
typescript, python, shell, go, c and c++, json; for an unknown language a
generic mode kicks in. A block without a language is not highlighted at all —
guessing the language from the content means guessing wrong. Tables are boxed
with a frame in color profiles and laid out in columns aligned by `:---`,
`:---:`, and `---:` in plain-text ones.

An image is printed as a caption of the form `[img: caption]`, with the caption
text taken from `alt`. Raw HTML is shown as text, not parsed — a deliberate
departure from CommonMark inherited from the reference implementation: in a
terminal there is nowhere to execute markup, and hiding it from the reader would
be worse.

## Color

There are five color modes. The `text` mode does not print a single escape byte
and is meant for consumers that display escape sequences as text; the `plain`
mode removes color but keeps attributes such as bold and underline; the other
three differ in the number of shades.

| `--color` | What you get |
|---|---|
| `auto` (default) | the decision is made from the environment — check order below |
| `always` | truecolor no matter where the output goes |
| `never` | `plain`: no color, attributes stay |
| `text` | no ANSI at all; for the mc viewer and pipelines that need clean text |
| `truecolor`, `256`, `16` | the given palette, with no degradation |

In `auto` mode the checks run top to bottom, and the first one that applies
wins:

| Check | Result |
|---|---|
| running from the built-in mc viewer | `text` |
| a non-empty `NO_COLOR` or `TERM=dumb` | `plain` |
| output not going to a terminal and `CLICOLOR_FORCE` not set | `plain` |
| `COLORTERM` mentions `truecolor` or `24bit` | truecolor |
| `TERM` contains `256color` | `256` |
| a live terminal without hints | `16` |

The palette of roles — headings, code, markers, links, frames — is a set of
constants in `src/ansi.rs`, easy to rewrite for your own theme.

## Formulas

Formulas in Markdown are a story of their own: LaTeX notation is clear to the
author, but in a terminal it looks like a pile of backslashes and curly braces.
md2ansi draws them with Unicode characters, with no engine such as KaTeX and
not a single external dependency. A terminal is not TeX: it has neither fonts
nor sizes, so the notation is translated into what screen cells can convey at
Here are the rules and the behavior; the full sheet with a sample of every construct is in [`formulas.md`](formulas.md).
all. The numerator stands above the bar, the denominator below it, the root
gets an overline, superscripts and subscripts become superscript and subscript
characters, and where Unicode has no suitable character, they stand above and
below the base.

One formula is enough to see the difference. In the source it is written like
this:

```md
$$
x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
$$
```

and in a terminal 60 columns wide it looks like this:

```
                               ────────
                        −b ± ╲╱b² − 4ac
                   x = ─────────────────
                              2a
```

An inline formula stays on the paragraph line and does not break it:
`$x^2 + y_1$` is printed as x² + y₁, `$\frac{a+b}{c}$` as (a + b)/c, and
`$\sum_{k=0}^n k$` as ∑ₖ₌₀ⁿ k. The same is available in LaTeX notation:
`\(...\)` for the line and `\[…\]` for a display formula — inside a paragraph
they behave just like dollar formulas.

| Notation | Display (`$$`, a `math` fence) | Inline (`$…$`) |
|:--|:--|:--|
| `\frac{a+b}{c}` | numerator above the bar, denominator below it | `(a + b)/c` |
| `\sqrt{x+1}`, `\sqrt[3]{x}` | overline over the radicand, with the degree of the root | `√(x + 1)`, `∛x` |
| `x^2`, `x_i`, `x_{i+1}` | Unicode characters; if at least one character has no replacement — above and below the base | `x²`, `x₁`, `xᵢ₊₁` |
| `w^{q}`, `x^{2q}` | there is no superscript `q` in Unicode: the exponent stands above the base | `w^q`, `x^(2q)` |
| `\sum_{k=0}^{n}`, `\lim_{x\to 0}` | limits above and below | `∑ₖ₌₀ⁿ`, `lim_(x → 0)` |
| `\left(…\right)` | the parentheses stretch to the height of the content | ordinary parentheses |
| `\binom{n}{k}` | a column in parentheses | `C(n, k)` |
| `pmatrix`, `bmatrix`, `vmatrix`, `Vmatrix` | the matrix in its own delimiters | `(a, b; c, d)` |
| `cases` | a brace, with the variants on separate lines | `{x, a; y, b}` |
| `aligned`, `align`, `gather`, `array` | lines under one another, aligned by `&` | `a = b; c = d` |
| `\hat{x}`, `\bar{y}`, `\vec{v}` | a combining character over the letter | same |
| `\overline{AB}`, `\underline{x}` | a bar above or below | a combining character over each letter |
| `\text{and}` | text as written, with the spaces around it kept | same |
| `\alpha`, `\le`, `\infty`, `\mathbb{R}` | Unicode characters: α, ≤, ∞, ℝ | same |

### What counts as a formula

An inline formula is `$…$` in a paragraph, heading, quote, list item, table
cell, or link text. The delimiter rules repeat those of Pandoc and, along the
way, screen out prices: the character right after the opening dollar must be a
non-space one, the first following run of dollars is taken as the closing one,
a non-space character is required before it as well, and no digit may follow
it immediately. That is why `$ax^2 + bx + c = 0$` is a formula, while
`US$5 and CA$10`, `$100 and $200`, and `$5 and $10` stay plain text. A run of
three or more dollars and a lone dollar without a pair are text as well. A
formula may span several lines of the source, and dollars are not looked for
inside code spans or code fences: `\$` is an escaped dollar.

The "first following run" rule keeps a failed formula from swallowing its
neighbor. In `The price is $5 and $10, and the formula $x + y$ is here` there
is exactly one formula: for `$5` the first dollar met is the one that comes
after a space, and the search for the closing one ends there.

The delimiters of a display formula are written as `$$…$$` or `\[…\]`. Unlike
the inline case, spaces around the content are allowed here, and
`$$ E = mc^2 $$` is a formula; a pair that holds nothing but spaces stays text,
and a digit right after the closing dollar pair again means a price. What
matters next is where the pair stands, and the rule is the same for the
brackets. On the same line as text it is printed in the line, like an inline
formula, and does not break the paragraph: `\[ E = mc^2 \]` inside a paragraph
stays on the paragraph's line. When it takes a whole line or several lines, it
becomes a picture block, and the paragraph is broken around it, as if the
author had put blank lines:

```md
Text before.
$$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
$$
Text after.
```

A line that starts with `$$` or `\[` also counts as a formula block (up to
three spaces of indent are allowed, and in a quote or a list item it comes
after their prefix). The block behaves like a code fence: the content is
verbatim, blank lines inside are preserved, and an unclosed block extends to
the end of its container. A lone `$$` line inside a paragraph can either open
a block or close a pair started by earlier lines — exactly as `\]` does. A code
fence with the language `math` is the same block, only without highlighting.

The `\(...\)` and `\[…\]` notation is recognized on a par with dollars, but
more strictly: it is taken into account here that people type the same
characters when they want to show literal brackets. The opening `\(` must sit
right against the content, so `\(x\)` is a formula and `\( x\)` is text. The
content cannot be empty. After the closing `\]` there must be no `(` or `\(`,
otherwise these are brackets around a link: `\[x\](y)` is printed as is. A
space before the closing delimiter and a digit after it do not stop it from
being a formula — there is no such thing as a price in brackets.

When literal brackets are what you need, there are two ways: a code span
`` `[Enter]` `` or `\\[Enter\\]`.

LaTeX environments (`\begin{equation}`, `align`, `gather`, and the like) are
not recognized at the top level: wrap them in `$$…$$` or `\[…\]` — inside a
block they work.

### How formulas are drawn

A display formula is printed line by line, centered as a whole in the available
width (in a quote or a list item, centered in their width) and set off by blank
lines. In a heading or a table cell there is nowhere for a block to stand, so
there the formula is drawn on a single line.

Superscripts and subscripts become Unicode characters when every character of
the index has a replacement: `x²`, `yᵢ`, `X₂`, `a₁₁`, `xⁿ⁺¹`. One character
without a replacement is enough to send the whole index into the `^` and `_`
notation: `w^q`, `X_(AB)`, `x^(2q)`; in a display formula such a superscript
stands above the base and such a subscript below it. A nested index is not
expressed with characters: `e^{x^2}` is printed as `e^(x²)`, otherwise it would
read as (eˣ)². The replacement table is explicit and checked against Unicode:
every superscript lowercase Latin letter except `q`, nineteen of the
twenty-six capitals, and seventeen lowercase subscripts.

The `--ascii-indices` flag turns the characters off altogether and always
prints `x^2` and `y_1`. It is for fonts in which `⁴` is drawn as a diamond: the
terminal does not report that a glyph is missing, and only a human can notice.

`$a+b$` and `$a + b$` look the same, because spacing follows the rules of TeX
rather than the spaces in the source. Spaces and tabs inside a formula mean
nothing, except inside `\text{…}`.

If a formula does not fit the width, it comes out on a single line, like an
inline one. If that does not fit either, the source is printed as written: the
picture must not be cut at the edge, it would stop being readable.

An unknown command is not lost: it stays as written, together with its argument
in braces (`$\textcolor{red}{x}$`). A broken source is read to the end:
dangling `\right` and `\end` and a truncated command come out as text and do not
abort the formula.

Two more restrictions apply inside a formula. The linter and `--fix` do not look
inside: a backtick in a formula is not an unclosed code span, and a space at a
line join is not trailing whitespace. And in a table cell a vertical bar inside
a formula splits the cells, because that is the rule of GFM tables: write
`\vert` or `\mid`.

### Source: `--math=source`

The `--math=source` flag brings back verbatim output. An inline formula is
printed as inline code — one unbreakable word that wraps only as a whole; a
block is printed as a code block without a language, indented four columns and
without delimiters. The mode is for when a formula has to be carried from the
document into LaTeX, or when the picture gets in the way.

In an inline formula a soft line break and a tab become a single space; in a
block a tab expands to four-column stops, as in code. The markup inside is not
parsed: hash marks, asterisks, links, and entities stay as written.

Dangling delimiters are caught by the linter, and in the editor the problem
counter shows them as you type. All the formula rules are collected on a single
sheet — [formulas.md](formulas.md) (there is also a
[Russian version](formulas.ru.md)): you can look at it with
`md2ansi formulas.md`, open it with F3 in mc, or edit it in the editor. The
last section of the file is broken on purpose, so that `--lint` and `--fix`
have something to check.

## Diagrams

A diagram is even harder to read in a terminal than a formula: nodes in
brackets, edges in dashes. md2ansi draws flowcharts (`flowchart`, `graph`),
state diagrams (`stateDiagram-v2`), sequence diagrams (`sequenceDiagram`),
entity-relationship diagrams (`erDiagram`), class diagrams (`classDiagram`),
mindmaps (`mindmap`), git graphs (`gitGraph`), timelines (`timeline`), user
journeys (`journey`), Gantt charts (`gantt`), kanban boards (`kanban`),
packet diagrams (`packet`), quadrant charts (`quadrantChart`), pies (`pie`),
XY charts (`xychart`), sankeys (`sankey`), radars (`radar-beta`), requirement
diagrams (`requirementDiagram`), block diagrams (`block-beta`), architecture
diagrams (`architecture-beta`), C4 (`C4Context` and friends), `info` banners,
and ZenUML (`zenuml`) from a `mermaid` fence with box-drawing characters —
like formulas, without an engine and without a single external dependency.
Whatever does not parse — a broken source, or a construct with no honest
line drawing — is printed as the source, never as an error. A live gallery
with every type — [`diagrams.md`](diagrams.md) /
[`diagrams.ru.md`](diagrams.ru.md): run `md2ansi diagrams.md` and scroll.
In the editor (`--tui`) the gallery looks like this — the source on the
left, the diagrams drawn on the right:

![The diagrams gallery open in --tui: the mermaid source on the left, the diagrams drawn as images on the right](docs/screenshot-diagrams.png)

In the source it is written
like this:

```text
flowchart TD
    S([Start]) --> C{OK?}
    C -->|yes| P[Process]
    C -->|no| E([Error])
    P --> D[(Store)]
```

and in a terminal 40 columns wide it looks like this:

```
                 ╭─────╮
                ( Start )
                 ╰──┬──╯
                    │
                    │
                ╱───▼───╲
               ╱         ╲
               <   OK?   >
               ╲         ╱
                ╲┬─────┬╱
                 │ yes │ no
                 │     ╰───╮
                 │         │
        ┌────────▼┐     ╭──▼──╮
        │ Process │    ( Error )
        └────┬────┘     ╰─────╯
             │
             │
          ╭──▼──╮
         ╭┘     └╮
         │ Store │
         ╰┐     ┌╯
          ╰─────╯
```

The shape of a node follows its brackets: `[…]` is a rectangle, `(…)` is
rounded, `([…])` is a stadium, `[[…]]` is a subroutine with double sides,
`[(…)]` is a cylinder, `((…))` is a circle, `{…}` is a diamond for a
decision, and `{{…}}` is a hexagon. A label may run over several lines
(`<br>`), and a long one is wrapped. An edge is `-->`, `---`, `-.->`, or
`==>`; `--o`, `--x`, `<-->`, `o--o`, and `x--x` put a circle or a cross on
an end; its label is written as `-->|text|` or `-- text -->`. A `subgraph`
becomes a titled frame around its nodes.

The picture is laid out from scratch for the given width and centered as a
whole, like a formula. The direction comes from the source (`TD`, `BT`,
`LR`, `RL`); if the picture does not fit, the diagram is turned — top-down
becomes left-to-right — and if it does not fit either, the source is printed
as a code block. The same happens when the diagram cannot be drawn: the
source is broken (which is normal in the editor while you type), or the
structure has no line drawing yet — nested subgraphs, an edge to a subgraph
as a whole, or a loop from a node to itself. A picture is never cut at the
edge. What has no counterpart in a line drawing is skipped: `classDef`,
`style`, `click`, and themes; and the parallelogram `[/…/]` and the
trapezoid `[\…\]` are drawn as rectangles.

A state diagram is the same graph family: states as nodes, transitions as
labeled `-->` edges, composites (`state X { … }`) as titled frames, `[*]` as
start/stop dots, `<<choice>>` as a diamond, `<<fork>>`/`<<join>>` as bars.
Notes and `classDef`/`class`/`style` are skipped; concurrent sections (`--`)
and nested composites fall back to the source. An edge to a composite as a
whole arrives at its first state.

ER and class diagrams are the same graph family: text boxes (attributes and
members as label lines) joined by edges. In ER, cardinality is written as
text near each edge end (`1`, `0..1`, `0..*`, `1..*`); an identifying
relationship is solid, a non-identifying one (`..`) is dashed; an attribute
block `NAME { … }` becomes label lines with `PK`/`FK`/`UK` keys in
parentheses; a `subgraph` becomes a frame. In class diagrams, inheritance
`<|--` is a `△` triangle at the parent, composition `*--` a filled `◆`
diamond, aggregation `o--` an open `◇`, association `-->` an arrow,
dependency `..>` a dashed arrow; members are label lines with visibility
marks (`+ - # ~`), an `<<abstract>>` annotation is the first line, generics
`Name~T~` stay in the name, `"1"`/`"*"` cardinalities are text at the ends,
and a `namespace` is a frame. Notes and styling are skipped; unclosed
blocks and junk fall back to the source.

A mindmap is drawn as a tree listing, like `tree` output: `│ ├ └` guides
and node text with its shape brackets — `[…]` square, `(…)` rounded,
`((…))` circle, `))…((` bang, `)…(` cloud, `{{…}}` hexagon; nesting is set
by indentation from the root, icons and classes are skipped, a skipped
level falls back to the source.

A git graph: branches as horizontal lanes with names at their start,
commits as dots in order (`●`; `type: REVERSE` is open `○`, `HIGHLIGHT` is
double `◎`), the commit id above the dot, the tag below it; `branch` splits
a lane off with a vertical drop, `merge` brings an arc from the branch into
the merge dot. `cherry-pick` and `order:` are unsupported — source.

A timeline runs a vertical axis: the period on the left (a dot on the
axis), events on the right; `title` and `section` are bold headers. The
`TD:`/`LR:` direction is accepted, but the axis is always vertical.

A user journey is a list: sections in bold, each task with its score as
dots (`●●●●○`) and the actors in parentheses.

A Gantt chart: task bars on a time scale. Dates are `YYYY-MM-DD` only (own
calendar math, no crates); durations are `Nd`/`Nw` (decimals allowed); the
`done`/`crit` tags change the fill (`▒`/`▓`), `milestone` is drawn as a `◆`
diamond; a task starts by default where the previous one ended, `after id`
means the end of the listed ids. `excludes` (weekends) is unsupported — bars
are continuous.

Kanban: columns in bold, cards listed; `@{ … }` metadata is read: priority
in parentheses (only known values), ticket as `#number`, assignee as `@name`.

A quadrant chart: a field with axes and dotted mid-lines, `●` points with
names in their quarters, quadrant labels in the corners; point styles and
`classDef` are skipped.

A pie: slices as bars on a shared scale with percentages and values; the
label is quoted and the value must be positive.

An XY chart: a field with axes — `█` columns and `●` line points across the
X categories; a Y range is required (`min --> max`) — the terminal does not
guess the scale; a numeric X axis yields numbered columns. Values outside
the range are clamped to the edges.

A sankey: flows listed as `source ─▶ target` with a bar proportional to the
weight. The CSV format allows quoted labels (commas inside are fine).

A radar is a table: axes as rows, curves as columns with a value and a `█░`
bar; labeled axes (`axis food[Food]`), the `curve a{4, 3}` form and
`curve c{axis: value}` are read, `max` sets the bar scale.

A requirement diagram is the same graph family: requirements and elements as
nodes with their fields in the label (`id`, `text`, `risk`, …), links as
edges typed `contains`, `satisfies`, … with the arrow at the requirement;
`direction` turns the layout.

A block diagram (`block-beta`) is a graph too: blocks with shapes by their
brackets (`[…]`, `(…)`, `((…))`, `{{…}}`, `[[…]]`, `[(…)]`, `([…])`), a bare
name becomes a rectangle titled by it, a nested `block:ID` becomes a frame.
The `columns` grid, `:N` spans, `space` gaps, arrow-blocks `id<[…]>`, and
styles are skipped: the layout is the engine's job, not the author's grid.
Links are `A --> B` and `A --- B`, a label is `A -- "text" --> B`, and the
invisible `~~~` is not drawn.

An architecture diagram (`architecture-beta`): services and `junction` (a
dot) as nodes, `group` as a frame, connections `a:T -- B:b` and `<-->` as
edges. The sides (`T`/`B`/`L`/`R`) and `logos:…` icons are skipped; a nested
group falls back to the source.

C4 (`C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment`):
people as stadiums, databases and queues as cylinders, systems and
containers as rectangles with the name and description in the label;
boundaries (`*_Boundary`, `Deployment_Node`) as frames, `Rel`/`BiRel`/
`Rel_Back` with direction suffixes (`Rel_U` and friends) as edges. `title`,
`SHOW_LEGEND()`, and `UPDATE_*` are skipped, `LAYOUT_LEFT_RIGHT` turns the
layout, and numbered dynamic links `1. Rel(…)` are supported.

An `info` banner is a frame with centered text; the closing `showInfo` is
required, and the text is everything between.

ZenUML — the core of the syntax: participant declarations (`Alice`, possibly
comma-separated) and messages `A->B: text`, `A->>B: text`, `A>>B: text` are
drawn as a sequence diagram. Control flow (`if`, `for`, `try`, `par`),
`return`, and object creation fall back to the source: there is no honest
line drawing for them.

A sequence diagram gets its own layout: participants in columns with
lifelines (repeated at the bottom, like mermaid), messages as rows of arrows
`->>`, `-->>`, `->`, `-->`, `-x`, `<<->>` with a label above each, `+`/`-`
activation bars, `autonumber`, `Note left of/right of/over` boxes, and
`loop`, `alt` with `else`, `opt`, `par` with `and`, `critical` with
`option`, `break`, and `rect` as titled frames with section marks. The open
arrow `-)` is drawn as a plain arrow; `box` and `destroy` are skipped. If it
does not fit the width, the source is printed — there is nowhere to turn
columns.

Frames and lines are dimmed and edge labels are italic, so a diagram reads
even where there is no color.

### Source: `--mermaid=source`

The `--mermaid=source` flag prints every `mermaid` fence as an ordinary code
block — for when the source has to be carried from the document into
mermaid.

### Surfaces

What a diagram looks like depends on the terminal: the more it can do, the
closer the drawing is to a real diagram.

In a terminal with the graphics protocol (kitty and kin) a diagram is drawn
**in sub-pixels**: smooth shape outlines, curved edges, triangular arrows —
an image with a transparent background that the live text is laid over. It
turns on by itself (`--graphics auto` is the default). The image is bound to
text cells: it rides with the lines when you scroll and stays in the editor
history. In terminals with 256 colors and truecolor (`--color=256`,
`--color=truecolor`) a diagram is drawn **in sub-cell dots** — two by four
dots per cell (Braille), continuous lines, no underlays. On 16 colors and
without color at all it is **line characters**, like the samples above.
Anything that did not parse or did not fit prints as the source. The full
description of the mechanics is in `docs/graphics-protocol.md`.

| Terminal and profile | What the user sees |
|:--|:--|
| kitty, Ghostty, WezTerm | a sub-pixel image with text laid over it |
| 256 colors and truecolor | 2×4 sub-cell dots per cell, no underlays |
| 16 colors, `never`, `text` | line-drawing characters |
| a diagram that did not parse or fit | the source as a code block |

## Editor: `--tui`

The `--tui` flag opens an editor with a live preview: the text with line
numbers on the left, and on the right the render, which updates after every
edit. The preview follows the cursor, and the status line shows the file, the
position, an unsaved-changes flag, and the number of linter remarks.

```sh
md2ansi --tui            # empty buffer; the file is chosen with Ctrl+O
md2ansi --tui note.md    # right away with the file
```

The editor needs an interactive terminal on both ends. If standard input or
output is redirected (a script, a pipeline, `</dev/null`), it says so and exits
with code 1 — pipelines have the regular render modes.

| Keys | Action |
|---|---|
| `F3` | search: a field in the status line; matches are highlighted with reverse video, the one under the cursor in bold reverse. `Enter` and `F3` go to the next match after the cursor (wrapping around), the counter shows “k of m”; `Esc` closes the field and clears the query together with the highlighting, the cursor stays on the match. Case-insensitive |
| `F5` or `Ctrl+R` | switch between editing and viewing: in editing the window is split, in viewing the render takes the full width |
| typing | editing; the encoding is UTF-8, `Tab` inserts four spaces |
| arrows, `Home`, `End`, `PgUp`, `PgDn` while editing | navigation by screen lines: long lines are wrapped, and the cursor moves over what is visible |
| the same keys while viewing | scrolling the render independently of the cursor |
| `Ctrl+S` | save the file; in an unnamed buffer the editor asks for a name in the status line (an empty Enter cancels) |
| `Ctrl+Q` | quit; with unsaved changes it warns and quits on the second press |
| `Ctrl+O` | file tree from the directory of the open file, filtered by `.md`; type to narrow the filter — the first typed character replaces the suggested `.md`; `Enter` opens or expands, the left and right arrows collapse and expand, `..` goes one level up |
| `Ctrl+L` | re-read the terminal size |
| left click | in the editing pane: the cursor goes to the clicked cell; to the right of the text — to the end of the screen line, below the text — to the end of the text; on a line number — to the start of that screen line |
| wheel | scrolls the pane under the pointer, three lines per notch: the text or the render; in viewing, the render |

The editor takes the mouse for itself, so dragging no longer selects text
for the terminal. To select as before, hold the key under which the terminal
keeps the mouse to itself: `Shift` in most terminals (xterm, kitty), `Fn` in
Terminal.app, `Option` in iTerm2. The `--no-mouse` flag leaves the mouse to
the terminal altogether: clicks and the wheel do nothing in the editor.

The wheel scrolls what is under the pointer. Over the text, the window moves
and the cursor stays where it was; as soon as the cursor moves or a character
is typed, the window returns to it. Over the render, the render moves and
stops following the cursor until the cursor leaves its line.

A window resize is caught on its own: the redraw happens without a key press.
The minimum size is 6 rows by 20 columns; in a smaller window the launch is
refused, but an editor that is already open does not lose the buffer and keeps
working at the minimum size. `Esc` has no action of its own (quit is
`Ctrl+Q`), it only closes the search field, and inserts nothing into the
text. Files with CRLF line endings are opened and
saved with the same endings.

Lines longer than the editing pane are wrapped at word boundaries, with no
horizontal scrolling; a word longer than the pane is cut by cells, and the line
number stands only on the first screen line. The cursor is counted in cells, so
tabs, Cyrillic, CJK ideographs, and emoji do not throw off its position, and
control characters are shown as notations. The status line is never wider than
the terminal: otherwise the terminal would wrap it and scroll the screen, and
the top line of the document would be lost.

The `--math`, `--mermaid`, and `--ascii-indices` flags apply to the preview
too, so the editor can be tuned to your font and habits.

The preview is recomputed once per input batch: while a key is held down,
several characters arrive in one read, and the frame is drawn after they have
been applied. A one-megabyte document is rebuilt in about a tenth of a second,
an ordinary note in a few milliseconds, so editing feels like editing and not
like waiting. The measurements and the budget are in `tests/bench_big.rs`.

## Midnight Commander

The built-in mc viewer does not understand ANSI: it prints an escape sequence
as text, so instead of a heading the screen shows junk:

```
.[1;38;2;96;175;255mHeading.[0m
```

That is why md2ansi recognizes this viewer by itself and produces clean text
for it: headings are underlined, lists and tables are aligned, and there is not
a single escape byte in the output.

The recognition goes by the environment: for a `%view` command mc sets the
variable `MC_EXT_FILENAME`, and all of its streams are pipes. An explicitly
given palette is stronger than autodetection, so `--color=256` in a viewer
recipe shows the codes as text (and `--mc` together with such a palette is an
error). mc does not pass the viewer's width, so it is taken from the real
terminal, and `--width N` works as an upper bound.

Installing the binary is described above, in the "Installation" section. The
section for mc is added to the user file `~/.config/mc/mc.ext.ini` — or to
`$XDG_CONFIG_HOME/mc/mc.ext.ini` when `XDG_CONFIG_HOME` is set; `mc -F` shows
the real path. The easiest way is to copy the system file as a whole and paste
the section right after `[mc.ext.ini]`, but before the system's `[markdown]`:
if the section ends up lower, the file will open with the system one, without
the render. It is the same path that mc itself offers in the menu F9 →
Command → Edit extension file.

```sh
cp /opt/homebrew/etc/mc/mc.ext.ini ~/.config/mc/mc.ext.ini   # macOS, Homebrew
cp /etc/mc/mc.ext.ini ~/.config/mc/mc.ext.ini                # Debian, Ubuntu
```

The path to the system file depends on the system and the build: in other
distributions and systems it is different. mc looks for the file in its system
configuration directory and then in its data directory; `mc -F` shows both
(the System data block, the Config directory and Data directory lines). You can
do without copying: as long as there is no user file, the command mc F9 →
Command → Edit extension file creates it from the system one by itself.

```ini
# paste right after the [mc.ext.ini] section with Version=
[md]
Regex=\\.mk?d$          # backslashes are doubled in ini (a glib requirement)
RegexIgnoreCase=true
View=%view{ascii} /Users/YOUR_USER/.local/bin/md2ansi %f
```

The path to the program is given in full: mc has no obligation to know about
`~/.cargo/bin`, where `cargo install` puts the binary, or about `~/.local/bin`.
The home directory in the examples is written as in macOS; in Linux it is
`/home/…`. After editing the file, mc needs to be restarted.

Color in mc is possible only outside the built-in viewer — through an external
pager. The `Open=` line in the same section opens the render in `less` on
Enter, and `q` returns to mc; F3 remains the built-in viewer.

```ini
Open=/Users/YOUR_USER/.local/bin/md2ansi --color=always --width $(stty size | cut -d' ' -f2) %f | less -R
```

Editing by F4 deserves a separate word. The built-in mcedit does not wrap long
lines: it cuts them at the window edge and offers horizontal scrolling, and its
"Wrap mode" is tied to a fixed line length, not to the window width. That is
why `Edit=` leads to the md2ansi editor, which wraps lines to the pane width
and shows a live preview; `Ctrl+Q` returns to mc.

```ini
Edit=/Users/YOUR_USER/.local/bin/md2ansi --tui %f
```

`Edit=` takes precedence over the internal editor and works even with
`use_internal_edit=true`. Without this line F4 opens mcedit.

## Checking and fixing markup

The `--lint` flag checks the markup and prints a report with line numbers.
Lines inside code fences, formula blocks, and inline formulas are not checked:
their content is verbatim, and remarks there would be false. The parser knows
which lines are verbatim, so the linter does not run a second parse.

Errors are: no space after the hash marks of a heading, an unsafe or broken
link (for example, `javascript:`), an unclosed code block, and an unclosed
formula block. Warnings are: trailing whitespace (except exactly two spaces:
that is a hard line break), an odd number of backticks, a mismatch in the
number of columns in a table row, and an unpaired dollar. The backticks of a
code span that crosses lines are not counted as odd: it is legitimate code, not
a typo. Line numbers in the report are counted by the same rules by which the
text is split into lines during parsing: CRLF and a lone CR count as a line
ending.

About formulas the linter speaks separately and to the point. An unpaired
opening `$` gives a warning, and if a formula looks closed but was not
recognized — the reason: a space before the closing dollar or a digit after
it. A line in which every such dollar stands before a digit is taken to be
prices and does not get into the report. An unclosed `$$` or `\[` block is an
error with the line number of the opener.

The `--fix` flag prints the corrected markup instead of the render, and
together with `--write` writes it back to the files and reports what exactly
changed. Little is fixed: the space after the hash marks of a heading, the
missing backtick when the count is odd, trailing whitespace (exactly two stay
as a hard line break), the closer of an unclosed fence with the same prefix and
length, and the closing line for an unclosed formula block. The content of
fences, blocks, and formulas is not touched, nor are code spans that cross
lines: their backticks are legitimate code, not an odd count. Line endings are
preserved: the edits are made inside the line content, so CRLF stays CRLF.

## Flag reference

| Flag | What it does |
|---|---|
| `--width N` | terminal width; `$COLUMNS` or 80 by default |
| `--no-wrap` | do not wrap lines; hard `<br>` breaks work |
| `--color MODE` | `auto`, `always`, `never`, `text`, `truecolor`, `256`, `16` |
| `--math MODE` | `render` (default) draws formulas, `source` prints LaTeX as is |
| `--mermaid MODE` | `render` (default) draws diagrams in `mermaid` fences, `source` prints them as code |
| `--graphics MODE` | `auto` (default) turns on images where the terminal speaks the graphics protocol (kitty, Ghostty, WezTerm and kin); `image` forces images on; `none` — dots and lines. The terminal must support placeholders and answer with its cell size, otherwise there are no images |
| `--ascii-indices` | superscripts and subscripts always as `x^2`, `y_1` |
| `--osc8` | OSC 8 hyperlinks instead of the address hint; has no effect with `--color=text` |
| `--mc` | output for the built-in mc viewer: same as `--color=text`, width no greater than the terminal |
| `--html` | the parser's HTML instead of ANSI; a debug mode |
| `--lint` | report on markup problems; exit code 1 on errors |
| `--fix` | corrected markup to standard output |
| `--write` | together with `--fix`: write the fixes to the files |
| `--tui [FILE]` | editor with live preview |
| `--no-mouse` | with `--tui`: do not take the mouse; clicks and the wheel do nothing in the editor, and dragging selects text as usual |
| `-h`, `--help` | brief help |
| `-V`, `--version` | version |

Flags can also be written with an equals sign: `--color=256`, `--width=100`,
`--math=source`, `--mermaid=source`. An unknown flag — or an unknown value of
`--color`, `--math`, or `--mermaid` — is a usage error, single-dash ones
included: a file whose name starts with a dash is given as `./-file`. A dash instead of a
file name means standard input. `--write` without `--fix`, `--no-mouse`
without `--tui`, `--fix` together with `--lint`, and `--tui` together with
`--fix`, `--write`, `--lint`, or `--html` are incompatible combinations, and
they are reported at once.

## Environment

| Variable | Meaning |
|---|---|
| `NO_COLOR` | a non-empty value disables color in `auto` mode |
| `CLICOLOR_FORCE` | a non-empty value other than `0` enables color even in a pipeline |
| `COLORTERM` | `truecolor` or `24bit` selects 24-bit color |
| `TERM` | `dumb` disables color, `256color` selects 256 colors |
| `COLUMNS` | default terminal width when `--width` is not given |
| `MC_EXT_FILENAME` | by this variable md2ansi learns that it was started by the mc viewer |

## Exit codes

Zero means success, and for `--lint` — that no errors were found (warnings do
not change the code). One means an I/O error, a usage error, or error-level
findings in the linter report.

## How it works

The markup is parsed by a faithful port of the parser of the mdreader web
editor: two passes (link definitions are collected first, then the output is
built), line-by-line block processing, a delimiter stack for emphasis, and
flanking by Unicode categories. The rendering of formulas lives in a separate
module: its input is the formula text, its output is terminal lines, and the
parser knows nothing about the picture. Diagrams are arranged the same way:
the `mermaid` module gets the text of the fence and returns lines or nothing,
and for the parser the fence is an ordinary code block.

There are no external dependencies at all, and that is not an end in itself:
the built binary is carried over with a single copy and needs neither an
interpreter nor any libraries beyond the system ones — you can drop it onto a
server with `scp` and run it there right away. The static build for this is
described in [install.md](install.md).

### The port and the fidelity checklist

The port repeats the JS reference in architecture, not only in results: the
same order of block recognition, the same lazy paragraph continuations, the
same emphasis stack at the fix-point, the same multiples-of-three rule on the
source lengths of runs, the same depth ceilings. The arbiter of conformance is
the official CommonMark 0.31.2 example suite: of 652 cases, 573 are compared
byte for byte, and all of them pass. The rest are excluded by the same policy
as in the reference: they contain raw HTML, which here is escaped and shown as
text — there are no other deviations from the specification. Everything added
on top of the reference comes down to formulas: a separate branch in inline
parsing and a block branch modeled on the code fence.

## Tests

`cargo test` checks the parser against the official example suite, the render
against golden ANSI snapshots in five color profiles, and the formulas against
a corpus from LaTeX reference books: 392 commands and 117 examples must come
out verbatim in source mode and leave no traces of LaTeX in the drawn form.
Separately, it is checked that all 652 examples of the specification are parsed
and drawn without panics, and that the drawn formulas fit the width.

Diagrams are checked by golden pictures: every node shape, every direction,
a merge, a loop, and a subgraph frame have a picture pinned line by line. On
random sources the layout must not panic; a drawn picture must fit the width
and have no dangling line ends; whatever is not drawn must come out as the
source.

End-to-end checks live in `dev/`: the editor and the mc integration are run in
a real pseudo-terminal, and the screen is compared line by line, not by
substrings of the stream. The mouse is fed with the reports a terminal sends,
in both formats. A fresh build that is not installed can be checked like this:

```sh
MD2ANSI_BIN=target/release/md2ansi python3 -I dev/tui-e2e.py
MD2ANSI_BIN=target/release/md2ansi python3 -I dev/non-tty-e2e.py
```

Performance is checked by a benchmark that keeps an eye on its own budget;
among its documents is a megabyte with seven thousand diagrams:

```sh
cargo test --release --test bench_big -- --ignored --nocapture --test-threads=1
```

## License

MIT. The related project is the [mdreader](https://github.com/bkisonka/mdreader)
web editor: the parser here is its faithful port, and they share the arbiter —
the official CommonMark example suite.
