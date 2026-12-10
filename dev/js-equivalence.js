#!/usr/bin/env node
/*
 * Эквивалентность Rust-порта и JS-парсера: оба рендерят один файл, выводы
 * сравниваются байт-в-байт. Продуктовые атрибуты md-reader (target/rel,
 * loading), которых у CLI нет по политике, нормализуются — как в
 * test/md-editor.test.js.
 *
 * Нужен соседний клон mdreader (JS-референс парсера) — путь берётся из
 * MDREADER_DIR либо ../mdreader относительно этого репозитория.
 *
 * Запуск из корня этого репозитория (рядом лежит ../mdreader);
 * jsdom берётся из node_modules mdreader:
 *   cargo build
 *   ./target/debug/md2ansi --html ФАЙЛ > /tmp/rust.html
 *   NODE_PATH=../mdreader/node_modules node dev/js-equivalence.js ФАЙЛ /tmp/js.html
 *   diff /tmp/rust.html /tmp/js.html
 */
const fs = require('fs');
const path = require('path');
const { JSDOM } = require('jsdom');

const ROOT = process.env.MDREADER_DIR || path.join(__dirname, '..', '..', 'mdreader');
const SRC = fs.readFileSync(path.join(ROOT, 'md-editor.js'), 'utf8');
const dom = new JSDOM('<!DOCTYPE html><html><body></body></html>', {
  url: 'http://localhost/',
  runScripts: 'outside-only',
});
dom.window.eval(SRC);

const [, , inFile, outFile] = process.argv;
const src = fs.readFileSync(inFile, 'utf8');
const norm = (h) =>
  h.replace(/ target="_blank" rel="noopener"/g, '').replace(/ loading="lazy"/g, '');
fs.writeFileSync(outFile, norm(dom.window.MdEditor.parseMarkdown(src)));
console.log('JS: ok');
