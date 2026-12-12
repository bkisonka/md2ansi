# Formulas in md2ansi — a test sheet

md2ansi **draws** formulas with Unicode characters: in a fraction the numerator stands above the bar, a root gets an overline, superscripts and subscripts become superscript and subscript characters. This file was put together to check that by eye: `md2ansi formulas.md | less -R`, F3 in mc, `md2ansi --tui formulas.md`, `md2ansi --lint formulas.md`. The LaTeX source instead of the picture is the `--math=source` flag; a font without superscript characters is `--ascii-indices`. The last section of the file is broken on purpose — for `--lint` and `--fix`.

## Display formulas

The roots of a quadratic equation:

$$
x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
$$

A formula in double dollars inside a paragraph with text is drawn in the line, like an inline formula: $$e^{i\pi} + 1 = 0$$ — it does not break the paragraph. Spaces inside the pair are allowed.

But a pair that stands alone in a paragraph is a display one: it takes a line of its own, centered.

$$ e^{i\pi} + 1 = 0 $$

A pair that spans several lines of the source is always a display one, and the paragraph is broken around it: the text before and after becomes separate paragraphs. This is how almost all models write:

Text before the pair.
$$\frac{a + b}{c}
$$
Text after the pair.

A block of several lines, with a matrix and a blank line inside:

$$
A = \begin{pmatrix} a_{11} & a_{12} \\ a_{21} & a_{22} \end{pmatrix},
\qquad
\det A = a_{11} a_{22} - a_{12} a_{21}

\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}
$$

A root with a degree, a nested fraction, and a binomial:

$$
\sqrt[3]{x^2 + 1} + \frac{1}{1 + \frac{1}{x}}
\qquad
\binom{n}{k} = \frac{n!}{k!(n-k)!}
$$

A piecewise function and a system of equations:

$$
|x| = \begin{cases} x & x \ge 0 \\ -x & x < 0 \end{cases}
\qquad
\begin{cases} a_1 x + b_1 y = c_1 \\ a_2 x + b_2 y = c_2 \end{cases}
$$

Aligned on the equals sign:

$$
\begin{aligned}
(a + b)^2 &= a^2 + 2ab + b^2 \\
&= (a + b)(a + b)
\end{aligned}
$$

A fence with the language `math` is the same formula block, without highlighting:

```math
x' = f(x'') + 42
```

## Inline formulas

The quadratic equation $ax^2 + bx + c = 0$ has the roots $x_{1,2} = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$, and the hypotenuse is found from $a^2 + b^2 = c^2$. An inline formula is part of the paragraph line: it wraps at its own spaces, like ordinary text.

A formula written on two lines of the source: $a +
b$ — is drawn as one formula.

Letters, subscripts, and superscripts: $\lambda\,\mu\,\pi\,\varphi\,\omega$, $x_i^2 + y_j^2$, $e^{x_i}$, $x^{10}_{20}$, $\sum_{k=0}^{n} \binom{n}{k} = 2^n$.

Roots and fractions in the line: $\sqrt{2}$, $\sqrt{2 + \sqrt{3}}$, $\frac{p}{q}$, $\frac{1}{2a}$ — a denominator that is a product goes in parentheses.

Spacing follows the rules of TeX, not the spaces in the source: $a+b$ and $a  +  b$ look the same. One space around $+$ and $=$, a space after the comma, the unary minus clings: $-x$ against $a - b$.

Plain text inside a formula: $\text{if } A > 0 \text{, then } B$ — the text comes out as written, with the spaces around it.

What cannot be expressed with characters stays as written: the unknown command $\textcolor{red}{x}$ comes out as its source.

A spacing command before the closing dollar makes a formula too: the empty formula $\ $ and the formula $a\ $ are both recognized.

## Superscripts and subscripts

Every character of the index has a Unicode replacement — it comes out as characters: $b_1$, $y_i$, $X_2$, $a_{11}$, $x^{n+1}$. One character without a replacement — and the whole index goes into the `^` and `_` notation: $w^{q}$, $x^{2q}$, $X_{AB}$. A nested index cannot be expressed with characters: $e^{x^2}$ comes out as `e^(x²)`, not as `eˣ²`.

A display formula puts such a superscript above the base and the subscript below it:

$$
w^{q} + x_{i}^{2}
$$

A font without superscript characters — the `--ascii-indices` flag: always `x^2` and `y_1`, and the picture stays a picture.

## LaTeX notation

Formulas in brackets with a backslash play the same role as dollars: `\(...\)` is inline, `\[…\]` is display. This is how chat exports and LaTeX documentation write. The area of a circle \(\pi r^2\), and a block:

\[
\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
\]

In a paragraph with text the `\[…\]` pair is drawn in the line, like dollars: \[ E = mc^2 \] and $$ x^2 $$ — spaces inside are allowed. On its own line and on several lines it becomes a block, as with dollars; the formula may start on the opener's line:

\[\frac{a + b}{c}
\]

How the brackets differ from dollars — so as not to touch escaped brackets in the text:

- no space after the opening `\(`: `\(...\)` is a formula, `\( x\)` is text; with `\[…\]` spaces inside are allowed;
- the content is not empty: `\(\)` is just brackets, and so is `\[ \]`;
- there is no `(` after the closing `\]`: `\[x\](y)` and `\[ x \](y)` are literal brackets around a link, not a formula and a link.

This is what text looks like: \( x\) — with a space; \[x\](y) and \[ x \](y) — link brackets. An unclosed `\(` is just an escaped bracket, the linter is silent; an unclosed `\[` block is an error, and `--fix` appends `\]`.

Anything goes inside dollars and brackets, including the align environment with ampersands and double backslashes:

$$
\begin{align}
a_1 &= b_1 + c_1 \\
a_2 &= b_2 + c_2
\end{align}
$$

## Prices are not formulas

Coffee $3 and tea $5, delivery $7. Currencies: US$5 and CA$10. A whole phrase: I have $5 and $10 in my pocket. All of this is ordinary text: it wraps by words, and the linter is silent.

A price and a formula on one line: for $5 we solve $x + y$ — there is exactly one formula here. A long introduction before the price $5 we solve $a + b$ at the end of the line: the formula $a + b$ is one, and “for $5 we solve” wraps as ordinary words.

## Formulas in markup

### A heading with a formula $\frac{p}{q}$

> A quote with an inline formula $\nabla \cdot \vec{E} = \frac{\rho}{\varepsilon_0}$.

> And a formula block in the quote:
>
> $$
> \lim_{n \to \infty} \left(1 + \frac{1}{n}\right)^n = e
> $$

- a list item with a formula $\hbar \omega = E$
- an item with a formula block inside:

  $$
  \vec{F} = m\vec{a}
  $$

- the last line of the list

1. A numbered item with $PV = nRT$
2. And one more, without a formula

| Quantity    | Formula                  | Meaning                 |
|:------------|:------------------------:|-----------------------:|
| Circle area | $S = \pi r^2$            |      through the radius |
| Ball volume | $V = \frac{4}{3}\pi r^3$ | also through the radius |
| Speed       | $v = \frac{s}{t}$        |     distance over time   |

[A link with a formula in its text: $x^2$](https://example.com "a hint"). Bold **formula $\Gamma(n) = (n-1)!$** and italic *formula $\Omega$*.

## What does not count as a formula

An escaped dollar: \$5 is a price, not a formula. A code span: `$x$`. A code fence:

```
$not a formula$ and $$neither$$
```

A run of three dollars: $$$a$$$ is ordinary text. A dollar followed by a space (`$ x$`) and a dollar preceded by a space (`$x $`) do not make a formula, nor does a digit right after the closing one (`$x$2`). LaTeX allows all of these; here they are not formulas — otherwise almost every dollar in the text would turn out to be a price. The linter explains what did not add up: for `$x $` — a space before the closing `$`; for `$x$2` — a digit after the closing `$`.

A backtick inside a formula is its content: the derivative $f`(x)$ is written this way to test the linter, the linter is silent, and `--fix` adds nothing. A formula carried over to another line of the source, with a space at the end of the first line: $a + 
b$ — the linter is silent here too.

## Long lines

This paragraph is written as one long line of the source — that is how Markdown is usually written. In the terminal it wraps by words; in the `--tui` editor the same line wraps to the width of the editing pane, without horizontal scrolling. There is a formula in the middle of the paragraph, $\frac{\partial^2 u}{\partial t^2} = c^2 \nabla^2 u$: as an inline formula it wraps at its own spaces, like ordinary text.

A long address without spaces is cut by cells, not by words: https://example.com/a/very/long/address/without/spaces/that/does/not/fit/in/one/line

And here is a long inline formula: $f(x) = a_0 + a_1 x + a_2 x^2 + a_3 x^3 + a_4 x^4 + a_5 x^5 + a_6 x^6 + a_7 x^7 + a_8 x^8 + a_9 x^9$ — it wraps at the spaces around the signs, like text, and is not cut by cells.

A display formula wider than the terminal comes out on a single line; if that does not fit either — as its source, as written, without wrapping:

$$
\text{a very long formula text that does not fit into an eighty-column terminal and comes out as its source}
$$

## Broken formulas — for the linter

A truncated formula $x + y — in `--lint` this is a warn.

$$
And this is an unclosed block: it extends to the end of the document. In `--lint` it is an error, and `--fix` appends the closing line.
