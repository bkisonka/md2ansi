# Installing md2ansi

[Русская версия](install.ru.md)

md2ansi is a single executable. It has no external dependencies: no
libraries, no interpreter, no fonts. The compiler is only needed for
building, and cargo downloads nothing but the package itself: the project
does not use a single third-party crate.

There are three ways — a ready-made binary, a one-command install from
crates.io, or building from source; all three produce the same binary.
Building — from crates.io or from source — needs a toolchain, and the
toolchain depends on the system:

| System | Toolchain |
|:--|:--|
| macOS | Xcode Command Line Tools and Rust |
| Linux | `gcc` and Rust; without a compiler — a ready-made binary |
| FreeBSD | Rust from the system packages |
| OpenBSD | Rust from the system packages |
| NetBSD | Rust from the system packages |
| DragonFly BSD | Rust from the system packages |
| Windows | WSL: there is no native build |

Everywhere you need Rust 1.70 or newer — after installing the toolchain,
check with `rustc --version`.

## Ready-made binary

The [Releases](https://github.com/bkisonka/md2ansi/releases) page carries
static binaries for Linux — they work on any distribution — and builds for
macOS:

| File | Where it runs |
|:--|:--|
| `md2ansi-x86_64-unknown-linux-musl` | Linux x86_64 |
| `md2ansi-aarch64-unknown-linux-musl` | Linux arm64 |
| `md2ansi-aarch64-apple-darwin` | macOS 11 and newer, Apple Silicon |
| `md2ansi-x86_64-apple-darwin` | macOS 10.12 and newer, Intel |

Linux:

```sh
curl -L -o md2ansi https://github.com/bkisonka/md2ansi/releases/latest/download/md2ansi-x86_64-unknown-linux-musl
chmod +x md2ansi
sudo install -m 755 md2ansi /usr/local/bin/md2ansi
md2ansi --version
```

macOS — the same with the name `md2ansi-aarch64-apple-darwin` (Apple
Silicon) or `md2ansi-x86_64-apple-darwin` (Intel), but into `~/.local/bin`
and without `sudo`:

```sh
curl -L -o md2ansi https://github.com/bkisonka/md2ansi/releases/latest/download/md2ansi-aarch64-apple-darwin
chmod +x md2ansi
mkdir -p ~/.local/bin
install -m 755 md2ansi ~/.local/bin/md2ansi
md2ansi --version
```

`latest/download` serves the file from the latest release. A file
downloaded with `curl` runs right away; a file downloaded with a browser
gets a quarantine mark on macOS and the unsigned binary refuses to start —
remove the mark with `xattr -d com.apple.quarantine md2ansi`.

## From crates.io

cargo will download the package from the registry, build it, and put the
binary into `~/.cargo/bin`.

```sh
cargo install md2ansi
md2ansi --version
```

When a new version comes out, the same command installs it over the old
one; installing the same version again needs `--force`. Uninstall:

```sh
cargo uninstall md2ansi
```

## Toolchains by system

### macOS

```sh
xcode-select --install    # linker and git
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh    # Rust
```

The second command installs rustup; newly opened shells already see
`cargo`. Rust can also be installed through Homebrew — `brew install rust`.

### Linux

A C compiler for linking and `curl`:

```sh
sudo apt install build-essential curl    # Debian, Ubuntu
sudo dnf install gcc curl                # Fedora, RHEL
sudo zypper install gcc curl             # openSUSE
sudo pacman -S --needed gcc              # Arch
sudo apk add build-base curl             # Alpine
```

Rust — through rustup, not from the distribution's package: on long-support
systems the package is often older than 1.70 (Debian 12 has 1.63, Ubuntu
22.04 has 1.58), and the build stops with a version error.

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

A fresh `rustc` from the distribution — Arch, Fedora, Alpine — is fine too.

### FreeBSD, OpenBSD, NetBSD, DragonFly BSD

Take Rust from the system packages; the commands run as root:

```sh
pkg install rust git    # FreeBSD, DragonFly BSD
pkg_add rust git        # OpenBSD, NetBSD
```

A compiler is usually present in the BSD base system; if it is not, install
`gcc` with the same package manager. If the Rust package turned out older
than 1.70, FreeBSD and NetBSD have rustup — the command is the same as for
Linux.

### Windows

There is no native build: the `--tui` editor and the Midnight Commander
integration need a unix terminal — `stty`, `/dev/tty`, `poll()`. Install
into WSL, the Windows Subsystem for Linux: inside it, the Linux
instructions apply.

```powershell
wsl --install -d Ubuntu
```

The command runs in PowerShell as administrator. After the reboot, open
the Ubuntu app and continue from the Linux section. Running md2ansi and
`cargo install` must happen inside a WSL session — for example, in Windows
Terminal.

## From source

The sources — via `git` or as an archive:

```sh
git clone https://github.com/bkisonka/md2ansi.git
cd md2ansi
```

```sh
curl -L https://github.com/bkisonka/md2ansi/archive/refs/heads/main.tar.gz | tar xz
cd md2ansi-main
```

Build and install:

```sh
cargo build --release
mkdir -p ~/.local/bin
install -m 755 target/release/md2ansi ~/.local/bin/md2ansi
md2ansi --version
```

`install` sets the permissions explicitly — `cp` would apply the current
umask to the copy. The `~/.local/bin` directory must be in `PATH`; if it is
not, add it to `~/.zshrc` or `~/.bashrc`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

For all users of the system the binary goes into `/usr/local/bin`:

```sh
sudo install -m 755 target/release/md2ansi /usr/local/bin/md2ansi
```

## Static build

Ready-made static binaries are in the "Ready-made binary" section; below is
how to build the same thing yourself. md2ansi stores nothing, so the built
file can be moved to a server over `scp` — and there it runs without a
compiler. A regular build uses the system C library and may fail to start
on a server with an older one; the static build removes that coupling:

```sh
sudo apt install musl-tools    # Debian, Ubuntu
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
scp target/x86_64-unknown-linux-musl/release/md2ansi server:/usr/local/bin/
```

The static binary comes out for the same architecture as the build machine:
`x86_64` builds on `x86_64`; for `aarch64` the target is
`aarch64-unknown-linux-musl` and the build machine is `aarch64`. On Alpine,
a regular build is already static.

The same from crates.io, without cloning, — with the `--root` parameter:

```sh
cargo install md2ansi --target x86_64-unknown-linux-musl --root /tmp/md2ansi
```

The binary ends up in `/tmp/md2ansi/bin/md2ansi`.

## Midnight Commander

For viewing with F3 and editing with F4 you need Midnight Commander itself:

```sh
brew install mc       # macOS
sudo apt install mc   # Debian, Ubuntu
sudo dnf install mc   # Fedora
sudo pacman -S mc     # Arch
sudo apk add mc       # Alpine
pkg install mc        # FreeBSD, DragonFly BSD, as root
pkg_add mc            # OpenBSD, NetBSD, as root
```

The section in `mc.ext.ini` is described in [README.md](README.md), in the
"Midnight Commander" part. The user file lives in `~/.config/mc/mc.ext.ini`;
if the `XDG_CONFIG_HOME` variable is set — in `$XDG_CONFIG_HOME/mc/`: the
real path is shown by `mc -F`, the User data block.
The binary path in it is the one your installation produced:
`~/.cargo/bin/md2ansi` from crates.io, `~/.local/bin/md2ansi` from source,
or `/usr/local/bin/md2ansi` from a ready-made binary.

## Update and uninstall

md2ansi is one file; it has no configuration.

| Installed from | Update | Uninstall |
|:--|:--|:--|
| GitHub Releases | download again and `install` | `rm /usr/local/bin/md2ansi` |
| crates.io | `cargo install md2ansi` | `cargo uninstall md2ansi` |
| from source | `git pull && cargo build --release`, then `install` | `rm ~/.local/bin/md2ansi` |

`cargo install` refuses when the same version is already installed — add
`--force` to reinstall.
