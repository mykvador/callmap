# callmap

callmap indexes a C project with libclang and shows it in your browser as a
map you can click through. Pick a function and you see who calls it, what it
calls and which structs it touches. Click any of those and it becomes the
center. The way you came stays at the top of the page, and the source sits
next to the map with every name in it clickable.

It is meant for the first week with a codebase you did not write: a kernel, a
database, a firmware tree someone handed over.

## Trying it on Redis

```sh
git clone https://github.com/redis/redis && cd redis
bear -- make -j8          # writes compile_commands.json
callmap open
```

The first run indexes 323 files, the server plus its bundled libraries and
test modules, in about nine seconds and opens `http://127.0.0.1:7461/`.
Type `/`, then `call`, and you land on the function every command goes
through. Its callers are `processCommand`, `execCommand`, `RM_Call` and
`scriptCall`. Among the things it calls is `c->cmd->proc`, a pointer, and
callmap lists what can end up behind it: 325 command handlers, found by
following where `proc` is assigned. 324 of them come from the command table
that `commands.def` expands into, the last one from `module.c`.

Clicking the count next to any edge shows the exact lines where it happens.

## What it understands

- Direct calls, and calls through function pointers. Pointers are tracked
  through struct fields, globals, parameters and locals, so `ops->read(...)`
  shows the functions that were ever stored in `read`, with the place each
  was stored.
- Structs, unions, enums and typedefs: who uses them, which fields each
  function reads or writes, and what a typedef stands for.
- Macros: where each one is expanded and what its body names, so a wrapper
  like `kmalloc` leads on to `kmalloc_noprof` instead of stopping.
- Includes, in both directions.

## Install

You need Rust 1.85 or newer and libclang 17 or newer at run time.

```sh
sudo apt install libclang-18-dev       # Debian, Ubuntu
winget install LLVM.LLVM               # Windows
cargo install --git https://github.com/mykvador/callmap
```

If libclang lives somewhere unusual, point `LIBCLANG_PATH` at the directory
that holds it: `libclang.so` on Linux, `libclang.dll` on Windows, usually
`C:\Program Files\LLVM\bin`. CI builds and tests on Linux and Windows;
macOS with Homebrew's `llvm` should work the same way but has not been
tried yet.

## Compile commands

callmap reads `compile_commands.json` from the project root or from `build/`,
or from wherever `--compdb` points. The usual ways to get one:

| Build system | Command |
| --- | --- |
| CMake | `cmake -B build -DCMAKE_EXPORT_COMPILE_COMMANDS=ON` |
| Meson | written to the build directory by default |
| Make | `bear -- make` |
| Linux kernel | `make compile_commands.json` after a build |

Without one, callmap compiles every `.c` file under the root with the
directories that hold headers on the include path. That is how xv6 indexes
with no setup at all, but anything with generated headers or `-D` flags needs
the real commands.

## Commands

```
callmap open [ROOT]     refresh the index, then serve the map and open a browser
callmap index [ROOT]    refresh the index only
```

Both take `-p FILE` for the compile commands, `-j N` for the number of
parsers and `-v` to list files as they are parsed. `open` also takes
`--port` (7461 by default), `--host` and `--no-browser`.

The index is a SQLite file at `ROOT/.callmap/index.db`. Running either
command again parses only the files that changed and the files that include
them, and ends up with the same index a run from scratch would build.

## Numbers

Measured on a 4-core Xeon at 2.3 GHz with libclang 18.

| Project | Files | From scratch | One file edited | Nothing changed | Symbols | Index |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| xv6-riscv | 47 | 0.2 s | 0.1 s | 0.1 s | 2,421 | 2.6 MB |
| Redis, with `deps/` | 323 | 8.6 s | 1.5 s | 0.3 s | 89,847 | 79 MB |
| Linux 7.4-rc7: `kernel/`, `mm/`, part of `fs/` | 354 | 54 s | 7.5 s | 1.3 s | 334,105 | 364 MB |

On that Linux index, opening `schedule` or `list_add` takes about 2 ms,
`mutex_lock` 5 ms, and `struct task_struct`, used by 3,398 other symbols,
34 ms. Lists that long are cut at 400 entries on the map, with a count of
the rest.

## How it works

Each translation unit is parsed by libclang on its own thread. A header with
an include guard or `#pragma once` is walked once, by the first unit in path
order that includes it, so a header that reads differently under different
flags is always read the same way; walking it once is what keeps the kernel
under a minute. Headers without a guard, like X-macro `.def` files, are
walked in every unit that includes them, because they can expand
differently each time.

Function pointers are resolved without running anything: every assignment,
initializer and argument that puts a function into a field, global,
parameter or local is recorded, and a call through that slot is connected to
everything that reaches it. This errs on the side of showing too much: a
call through `file->f_op->read` lists every function ever stored in the
`read` field of any `struct file_operations`, not only the one that file
has at run time.

The server is a small HTTP server inside the same binary, and the page is
plain JavaScript modules with no build step, embedded at compile time.

## Limits

- C only. C++ is the next big piece of work.
- Code inside `#if` branches that the compile commands switch off is not
  indexed, because it was never compiled.
- What a macro body names is matched by name, so two different functions
  with the same name are told apart only by which one lives nearer the macro.
- A pointer call shows at most 40 targets on the map; the rest are counted.

## Working on it

`cargo test` runs the indexer against the small projects in
`tests/fixtures`. The page under `web/` is checked by TypeScript without
being compiled: `npm install` once, then `npm run check`. Changes to the
page show up after `cargo build`, since it is embedded in the binary.

## License

MIT
