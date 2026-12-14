# Установка md2ansi

[English version](install.md)

md2ansi — один исполняемый файл. Внешних зависимостей нет: ни библиотек,
ни интерпретатора, ни шрифтов. Компилятор нужен только для сборки, а при
сборе cargo не скачивает ничего, кроме самого пакета: в проекте нет ни
одного стороннего крейта.

Есть три пути — готовый бинарник, из crates.io одной командой или из
исходников; все дают один и тот же бинарник. Для сборки — из crates.io или
из исходников — нужен инструментарий, и он зависит от системы:

| Система | Инструментарий |
|:--|:--|
| macOS | Xcode Command Line Tools и Rust |
| Linux | `gcc` и Rust; без компилятора — готовый бинарник |
| FreeBSD | Rust из пакетов системы |
| OpenBSD | Rust из пакетов системы |
| NetBSD | Rust из пакетов системы |
| DragonFly BSD | Rust из пакетов системы |
| Windows | WSL: нативной сборки нет |

Везде нужен Rust 1.70 или новее — после установки инструментария
проверьте `rustc --version`.

## Готовый бинарник

На странице [Releases](https://github.com/bkisonka/md2ansi/releases) лежат
статические бинарники для Linux — они работают в любом дистрибутиве — и
сборки для macOS:

| Файл | Где работает |
|:--|:--|
| `md2ansi-x86_64-unknown-linux-musl` | Linux x86_64 |
| `md2ansi-aarch64-unknown-linux-musl` | Linux arm64 |
| `md2ansi-aarch64-apple-darwin` | macOS 11 и новее, Apple Silicon |
| `md2ansi-x86_64-apple-darwin` | macOS 10.12 и новее, Intel |

Linux:

```sh
curl -L -o md2ansi https://github.com/bkisonka/md2ansi/releases/latest/download/md2ansi-x86_64-unknown-linux-musl
chmod +x md2ansi
sudo install -m 755 md2ansi /usr/local/bin/md2ansi
md2ansi --version
```

macOS — то же с именем `md2ansi-aarch64-apple-darwin` (Apple Silicon) или
`md2ansi-x86_64-apple-darwin` (Intel), но в `~/.local/bin` и без `sudo`:

```sh
curl -L -o md2ansi https://github.com/bkisonka/md2ansi/releases/latest/download/md2ansi-aarch64-apple-darwin
chmod +x md2ansi
mkdir -p ~/.local/bin
install -m 755 md2ansi ~/.local/bin/md2ansi
md2ansi --version
```

`latest/download` отдаёт файл из последнего релиза. Скачанный через `curl`
файл запускается сразу; файл из браузера macOS помечает карантинной меткой
и не даёт запустить неподписанный бинарник — снимите метку командой
`xattr -d com.apple.quarantine md2ansi`.

## Из crates.io

cargo скачает пакет из реестра, соберёт его и положит бинарник в
`~/.cargo/bin`.

```sh
cargo install md2ansi
md2ansi --version
```

Когда выйдет новая версия, та же команда поставит её поверх старой; поставить
заново ту же версию можно с `--force`. Удаление:

```sh
cargo uninstall md2ansi
```

## Инструментарий по системам

### macOS

```sh
xcode-select --install    # линкер и git
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh    # Rust
```

Вторая команда ставит rustup; новые открытые оболочки уже видят `cargo`.
Rust можно поставить и через Homebrew — `brew install rust`.

### Linux

Компилятор C для линковки и `curl`:

```sh
sudo apt install build-essential curl    # Debian, Ubuntu
sudo dnf install gcc curl                # Fedora, RHEL
sudo zypper install gcc curl             # openSUSE
sudo pacman -S --needed gcc              # Arch
sudo apk add build-base curl             # Alpine
```

Rust — через rustup, а не из пакета дистрибутива: в системах с долгой
поддержкой пакет часто старее 1.70 (в Debian 12 — 1.63, в Ubuntu 22.04 —
1.58), и сборка останавливается с ошибкой версии.

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Свежий `rustc` из дистрибутива — Arch, Fedora, Alpine — тоже годится.

### FreeBSD, OpenBSD, NetBSD, DragonFly BSD

Rust берите из пакетов системы; команды — от имени root:

```sh
pkg install rust git    # FreeBSD, DragonFly BSD
pkg_add rust git        # OpenBSD, NetBSD
```

Компилятор в BSD обычно есть в базовой системе; если его нет, поставьте
`gcc` тем же пакетным менеджером. Если пакет Rust оказался старше 1.70,
во FreeBSD и NetBSD есть rustup — команда та же, что для Linux.

### Windows

Нативной сборки нет: редактору `--tui` и интеграции с Midnight Commander
нужен unix-терминал — `stty`, `/dev/tty`, `poll()`. Ставьте в WSL, подсистему
Windows для Linux: внутри неё действует инструкция для Linux.

```powershell
wsl --install -d Ubuntu
```

Команда выполняется в PowerShell от имени администратора. После перезагрузки
откройте приложение Ubuntu и продолжайте с раздела «Linux». Запускать md2ansi
и `cargo install` нужно внутри сессии WSL — например, в Windows Terminal.

## Из исходников

Исходники — через `git` или архивом:

```sh
git clone https://github.com/bkisonka/md2ansi.git
cd md2ansi
```

```sh
curl -L https://github.com/bkisonka/md2ansi/archive/refs/heads/main.tar.gz | tar xz
cd md2ansi-main
```

Сборка и установка:

```sh
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/md2ansi ~/.local/bin/md2ansi
md2ansi --version
```

`install` задаёт права явно — `cp` применил бы к копии текущую маску доступа.
Каталог `~/.local/bin` должен быть в `PATH`; если его там нет, добавьте
в `~/.zshrc` или `~/.bashrc`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Для всех пользователей системы бинарник кладётся в `/usr/local/bin`:

```sh
sudo install -m 755 target/release/md2ansi /usr/local/bin/md2ansi
```

## Статическая сборка

Готовые статические бинарники — в разделе «Готовый бинарник»; ниже — как
собрать такой же самому. md2ansi ничего не хранит, поэтому собранный файл
можно перенести на сервер по `scp` — и там он запустится без компилятора.
Обычная сборка пользуется системной библиотекой C и может не запуститься
на сервере со старой её версией; статическая снимает эту привязку:

```sh
sudo apt install musl-tools    # Debian, Ubuntu
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
scp target/x86_64-unknown-linux-musl/release/md2ansi сервер:/usr/local/bin/
```

Статический бинарник получается для той же архитектуры, что и машина сборки:
`x86_64` собирается на `x86_64`, для `aarch64` цель — `aarch64-unknown-linux-musl`
и машина сборки — `aarch64`. В Alpine обычная сборка уже статическая.

То же самое из crates.io, без клонирования, — параметром `--root`:

```sh
cargo install md2ansi --target x86_64-unknown-linux-musl --root /tmp/md2ansi
```

Бинарник окажется в `/tmp/md2ansi/bin/md2ansi`.

## Midnight Commander

Для просмотра по F3 и правки по F4 нужен сам Midnight Commander:

```sh
brew install mc       # macOS
sudo apt install mc   # Debian, Ubuntu
sudo dnf install mc   # Fedora
sudo pacman -S mc     # Arch
sudo apk add mc       # Alpine
pkg install mc        # FreeBSD, DragonFly BSD, от root
pkg_add mc            # OpenBSD, NetBSD, от root
```

Секция в `mc.ext.ini` описана в [README.ru.md](README.ru.md), в разделе
«Midnight Commander». Пользовательский файл лежит в `~/.config/mc/mc.ext.ini`;
если задана переменная `XDG_CONFIG_HOME` — в `$XDG_CONFIG_HOME/mc/`: реальный
путь показывает `mc -F`, блок User data.
Путь к бинарнику в ней — тот, что получился при установке:
`~/.cargo/bin/md2ansi` из crates.io, `~/.local/bin/md2ansi` из исходников
или `/usr/local/bin/md2ansi` из готового бинарника.

## Обновление и удаление

md2ansi — один файл, конфигурации у него нет.

| Откуда поставлен | Обновление | Удаление |
|:--|:--|:--|
| из GitHub Releases | скачать заново и `install` | `rm /usr/local/bin/md2ansi` |
| из crates.io | `cargo install md2ansi` | `cargo uninstall md2ansi` |
| из исходников | `git pull && cargo build --release`, затем `install` | `rm ~/.local/bin/md2ansi` |

`cargo install` при уже установленной той же версии откажется — для
переустановки добавьте `--force`.
