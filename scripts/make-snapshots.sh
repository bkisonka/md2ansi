#!/bin/sh
# Перегенерация золотых ANSI-снапшотов после осознанного изменения стилей.
# Запуск из каталога md2ansi: sh scripts/make-snapshots.sh
set -e
cargo build
for f in demo edge math; do
  ./target/debug/md2ansi --color=text      --width 60 "tests/fixtures/$f.md" > "tests/fixtures/$f.text.ansi"
  ./target/debug/md2ansi --color=never     --width 60 "tests/fixtures/$f.md" > "tests/fixtures/$f.plain.ansi"
  ./target/debug/md2ansi --color=16        --width 60 "tests/fixtures/$f.md" > "tests/fixtures/$f.c16.ansi"
  ./target/debug/md2ansi --color=256       --width 60 "tests/fixtures/$f.md" > "tests/fixtures/$f.c256.ansi"
  ./target/debug/md2ansi --color=truecolor --width 60 "tests/fixtures/$f.md" > "tests/fixtures/$f.truecolor.ansi"
done
echo "снапшоты перегенерированы"
