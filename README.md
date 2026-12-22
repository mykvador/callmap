# callmap

Follow a call through an unfamiliar C project, all the way to a callback
or the line that changes a struct field. Callmap keeps the route next to
the source as you explore. It runs locally and stores its index in SQLite.

**Download** · [Windows x64](https://github.com/mykvador/callmap/releases/latest/download/callmap-windows-x64.zip) · [Linux x64](https://github.com/mykvador/callmap/releases/latest/download/callmap-linux-x64.tar.gz) · [macOS Apple Silicon](https://github.com/mykvador/callmap/releases/latest/download/callmap-macos-arm64.tar.gz)

[Try the offline demo](https://github.com/mykvador/callmap/releases/latest/download/callmap-demo.html) · [Release notes and checksums](https://github.com/mykvador/callmap/releases/latest)

![Following ksys_write to the ext4 write callback and its assignment in Linux 6.12](docs/linux-call-path.gif)

In [Linux 6.12](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz),
choose `ksys_write` and `ext4_file_write_iter` and enable **Include possible
pointer calls**. Callmap finds `vfs_write` and `new_sync_write` in between.
Open **Why?** to see where ext4 assigns `file_operations.write_iter` in
`fs/ext4/file.c` at line 932. The actual callback depends on the open file.

## Try it

Download [`callmap-demo.html`](https://github.com/mykvador/callmap/releases/latest/download/callmap-demo.html)
and open it in a browser to explore the small
[devices example](tests/fixtures/devices) offline. Press **Play path** above
the source or step forward with **J**. At `dispatch` the viewer opens
**Why?** and visits the two assignments linking `handler` to `on_event`.
Try **K** to go back. Then search for `device.refs` and open **Impact**
to find its writers.

For your own code, unpack the entire archive for Windows x64, Linux x64 or
macOS arm64. On Windows, double-click `callmap\bin\callmap.exe` and choose
a folder. In a terminal, put the extracted `bin` directory on your path and run

```sh
callmap open /path/to/project --watch
```

The browser opens on loopback, normally `http://127.0.0.1:7461/`.
The portable packages include libclang and its builtin headers. Your project
still needs its dependencies and any generated headers. Keep the server
local when working with private code. It has no user authentication.

## Trace a call or a write

Press **P** and select a function in **From**. In **To**, select another
function, a field such as `task_struct.state` or a global. For a field,
choose **Writes** to see a path ending at the assignment. Select any step
to read its source. **Add stop** requires a function on the route. Add up
to eight stops in order, or use **Skip** to find paths around a function.
**Map** opens its neighbours and **Resume path** returns to the selected
step. On a phone, use **Edit** to change the endpoints and stops.

The shortest route comes first. Ties favour fewer pointer calls, then
repeated direct calls outside branches and fewer conditional calls.
Callmap opens one path immediately. **Compare paths** searches for up to
five routes, keeping the current step selected. Each tab names a function
that distinguishes its route where possible. **More paths** expands the
list to at most ten.
Enable **Include possible pointer calls** for callbacks.
Open **Why?** on a dashed step to inspect the assignments. When the same
function is called from several lines, choose a **Call site**. Bookmarks
and Markdown reports keep that choice. Callmap lists up to 64 additional
direct sites and 16 alternative pointer calls. When several callers pass
the same callback, **Callback argument** selects the assignment separately
from the line where the function pointer is invoked.

### Check a debugger stack

Press **P**, then **Paste stack**. Paste consecutive GDB or LLDB frames,
or enter a sequence such as `main → dispatch → on_event`. Press **Ctrl Enter**
or **Cmd Enter**. Numbered frames are ordered automatically. For ambiguous
names, add a path as in `main@src/app.c`.

Callmap checks 2 to 128 adjacent frames, including recursive calls. A
matching debugger line selects a call site when available. The view flags
lines that differ. **Fill gaps between frames** can search through up to
eight distinct intermediate functions. A static match still depends on
runtime branches and pointer values.

The browser resolves function names against the local index. Arguments
stay in the tab. A saved path contains symbol IDs and optional line numbers.

| Action | How |
| --- | --- |
| Find a symbol | Press **/** and enter a name, `device.refs` or `device->refs` |
| Open quick actions | **Ctrl K** or **Cmd K** |
| Follow the source | **J** for next, **K** for previous, **Esc** to pause playback |
| Save the current map or route | **B**, then open **Saved** to revisit it |
| Expand a branch | Click **+** on either side of a node |
| Move or resize the map | Drag the canvas or a node, scroll to zoom, press **F** to fit |
| Find text or go to a line | **Ctrl F** or **Ctrl G** with a source file open |
| Inspect individual calls | Open **Details** and select a count |
| Export | Download the map as SVG, PNG or DOT, or the route as Markdown or interactive HTML |

The menu includes the project overview, file browser, theme and motion
settings. Browser bookmarks are tied to the current index and browser origin.

## Share a path offline

Choose **Export interactive HTML** beside the bookmark. The downloaded
file keeps the selected calls and callback assignments, with relative paths
and line numbers. The recipient can use **Play**, **J** and **K** in a
browser, or print every step at once.

Source text is off by default. **Include source excerpts** embeds up to six
lines on each side of every location, with long lines clipped after 512
characters. Review the HTML before sharing it. Even without excerpts, the
report contains symbol names and filenames.

## Give Clang the right flags

Callmap reads `compile_commands.json` from the project root or `build/`.
Pass `-p FILE` for another location. Without a database it tries to find
C files and guess include paths. Check **Compiler diagnostics** or run
`callmap doctor` before relying on the result.

```sh
callmap compdb .
```

This prints the detected build commands without running them. Use `--run`
only in a project you trust. Build scripts can execute arbitrary commands.

| Project | Command |
| --- | --- |
| CMake | `callmap compdb . --run -- -G Ninja` |
| CMake with a separate build tree | `callmap compdb . --build-dir out --run` |
| Make with [Bear](https://github.com/rizsotto/Bear) | `callmap compdb . --system make --run -- -j4` |
| Linux kernel with [LLVM](https://docs.kernel.org/kbuild/llvm.html) | `callmap compdb . --system kernel --run -- LLVM=1 -j4` |

[CMake exports compilation commands](https://cmake.org/cmake/help/latest/variable/CMAKE_EXPORT_COMPILE_COMMANDS.html)
with Ninja and Makefile generators. Bear captures a rebuild with `make -B`.
For Linux, Callmap runs `make defconfig` only if the config is missing, builds
the selected configuration, then requests `compile_commands.json`. Use the
same `ARCH`, `O=` and compiler settings as your existing build.

### Keep two executables separate

When a CMake project builds several programs, choose one by its target
name. For example, in a project with a `cli` executable, run

```sh
callmap compdb . --run --target cli -- -G Ninja
callmap open . --target cli --watch
```

The first command requests the [CMake File API](https://cmake.org/cmake/help/latest/manual/cmake-file-api.7.html)
codemodel. Pass `--target` to `open` or `index` to select that target and
its build dependencies, including the matching flags for a source used
by multiple targets. Use a single-configuration Ninja or Makefiles build.
The index can include library objects the linker drops. Run `callmap index .`
to restore the full scope. The compilation database stays intact.

## Use the CLI

```sh
callmap index tests/fixtures/devices
callmap doctor tests/fixtures/devices
callmap search device.refs tests/fixtures/devices
callmap inspect dispatch tests/fixtures/devices
callmap path main on_event --indirect --via dispatch --exact tests/fixtures/devices
callmap path main device.refs --access write tests/fixtures/devices
callmap impact device.refs --access update --depth 3 tests/fixtures/devices
```

The query commands read an existing index. Add `--json` for machine-readable
output. For ambiguous names, use `main@src/tool.c` or an ID from search,
such as `'#42'`. IDs are local to an index. For example, in a Linux 6.12
tree with an index you can run

```sh
callmap path ksys_write@fs/read_write.c ext4_file_write_iter@fs/ext4/file.c --indirect --limit 1
callmap impact file.f_pos@include/linux/fs.h --access write --depth 1
```

- `path` accepts `--limit 1` through `--limit 10`. Repeat `--via NAME` to specify
  required stops in order or `--avoid NAME` to exclude functions. With
  `--exact`, list every intermediate function with `--via`. The JSON result
  includes a zero-based `mismatch.at` and the two names at a gap.
- `impact` walks back through callers up to `--depth 12`. Use `--filter TEXT`
  to narrow results by name or file.
- Both accept `--indirect` and filter data accesses with `--access`.
  `read` and `write` include updates such as `dev->refs++`. `update` selects
  those operations, `address` selects address taking, and `read-only` excludes
  functions that also write or take the address. The default is `any`.
- `index` and `open` accept `-j N` for parallel parsers and `-v` for file names.
  `open` also accepts `--port`, `--no-browser`, `--host` and `--watch`.

## Indexing and limits

The Rust indexer reads C translation units with libclang. The local server
serves the compiled TypeScript interface and reads `.callmap/index.db`.
On save, the watcher groups file events and refreshes affected units. It
retains unchanged references, updates affected edges in a transaction and
refreshes the map in place. Opening a C file in watch mode starts preparing
its headers in the background. Saving before they are ready still works.
Changes to compiler options or headers can invalidate the cache, and a
common header can affect many units.

- Coverage follows the active build. Disabled branches and drivers are
  absent. Callmap uses the first usable command for each `.c` file. Guarded
  headers share one indexed interpretation. Unguarded headers can contribute
  separate expansions per unit.
- File-local definitions are scoped by source path. If different programs
  define the same external name, a reference in a third file can stay on
  the declaration until there is a unique definition.
- Callmap tracks function pointers through fields, globals, parameters and
  locals. It narrows constant tables by receiver and index, follows
  callback and table arguments through forwarding functions and recognises
  simple reassignments immediately before a call. Unknown
  receivers, mutable aliases and runtime state can still produce extra or
  missing targets. Macro body mentions use name matching.
- The map shows up to 400 items per group and 40 pointer targets per
  entry. Impact results are paginated. Large trees may need a lower parser
  count or a higher OS file watch limit.

## Check a callback path

[dispatch.c](tests/fixtures/dispatch/dispatch.c) runs 15 deterministic entry
points with three possible destinations. The [comparison script](scripts/compare.py)
compiles the example, captures the calls and checks all 45 pairs. It also checks
that `path --indirect` and `impact --indirect` agree.

```sh
python scripts/compare.py target/release/callmap --cc cc --clangd clangd --output results.json
```

Use `--cc cl` from an MSVC developer shell on Windows. Callmap found
all 15 observed pairs with no extras. Following clangd 23.1.0
[incoming calls](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#callHierarchy_incomingCalls)
through functions **and variables** found the same 15 plus six others.
This small fixture includes cases used to develop Callmap.

### Compare paths with a running program

In [zlib 1.4](https://zlib.net/), `test/infcover.c` runs six groups of
tests. We recorded the stacks at eight functions, including the input,
output and allocation callbacks. Of 48 possible pairs, 24 occurred in
this run, in 54 distinct sequences of function names.

| Query | Observed pairs found | Additional pairs | Pairs with an exact stack match |
| --- | ---: | ---: | ---: |
| Callmap, first path with `--indirect` | 24 | 7 | 24 |
| Callmap, tied shortest paths among the first five | 24 | 7 | 24 |
| clangd 23.1.0, tied shortest paths through incoming calls | 24 | 7 | 11 |

A pair scores one match if a candidate has exactly the observed sequence
of functions from entry to target. For instance, `cover_back` reached
`mem_alloc` through `inflateBackInit_`. The incoming hierarchy led through
`mem_setup`, which stores the pointer. We used this test program to tune
the tie breaker. Additional pairs could occur with other inputs. This checks
one program and one clangd interface. Given each complete sequence,
`--exact` accepted all 54 recorded stacks.

The [Lua 5.4.8 check](tests/lua.py) indexes both executables, selects
each CMake target and verifies six writers of `lua_State.status`. With
explicit intermediate functions, the path to `luaY_parser` matched the
recorded sequence of 16 calls in `luac` and 17 in `lua`. Both unconstrained
shortest paths had 12 calls and differed from the recorded stacks.

The [Lua route check](tests/lua_routes.py) records stack segments of two
to six calls without repeated frames. A second workload covers coroutines,
sorting, string packing, binary chunks and error handling. Its results
exclude all endpoint pairs seen in the first workload.

| Workload | Pairs | First path | First five | First ten | Supplied stacks accepted |
| --- | ---: | ---: | ---: | ---: | ---: |
| Parser, tables and errors | 393 | 260 | 379 | 386 | 842 of 842 |
| Libraries, new pairs only | 237 | 135 | 216 | 226 | 376 of 376 |

The three path columns count pairs for which at least one returned path
matched an observed sequence. The final column gives `--exact` the entire
sequence up front. The first workload helped tune the ranking. Its results
were identical with one and eight workers. These samples contain only
observed calls, so they cannot estimate the rate of false positives.

To reproduce these runs, use Python 3.12, CMake and Ninja in an x64 MSVC
developer shell. Supply the official [Lua](https://www.lua.org/ftp/)
and [zlib](https://zlib.net/) tarballs. The scripts verify the archives
and instrument separate temporary copies for the debug builds. Callmap
reads the untouched C sources.

```powershell
python scripts/zlib_routes.py target/release/callmap.exe zlib-1.4.tar.gz --clangd path/to/clangd.exe --output zlib.json
python tests/lua.py target/release/callmap.exe lua-5.4.8.tar.gz --output lua.json
python tests/lua_routes.py target/release/callmap.exe lua-5.4.8.tar.gz --jobs 8 --output routes.json
python tests/lua_routes.py target/release/callmap.exe lua-5.4.8.tar.gz --libraries --output libraries.json
```

## Linux benchmark

A local run of `3b6860d` on Ubuntu 24.04 with Clang 18, three virtual CPUs
and 5 GiB of memory indexed all 2,822 C translation units in the Linux
6.12 x86-64 `defconfig` build. The index contains 1,086,677 symbols,
5,916,610 references and 2,162,711 edges. Clang reported no errors.

| Operation | Wall time |
| --- | ---: |
| Initial index | 768.93 s |
| Check without changes | 0.113 s |
| CLI edit, median of three | 1.016 s |
| Watch edit, median of five | 0.646 s |
| Watch edit after reading the file for two seconds, median of five | 0.638 s |

Watch timings end when a search in the local API sees the change to
`kernel/fork.c`. The first save without opening the file took 1.069 s.
Opening a source file starts building its header cache in the background.
To measure both cases, run `python scripts/kernel.py /path/to/callmap
/path/to/disposable/linux-6.12 results.json --preview` on a prepared build
without an existing index.

### Earlier CI runs

On Ubuntu 24.04 with Clang 18, the [Linux 6.12 check](https://github.com/mykvador/callmap/actions/runs/50501128380)
indexed all 638 C translation units in an expanded x86-64 `tinyconfig`
without compiler errors. This configuration enables networking, block
devices, a RAM disk, procfs and sysfs.

| Cold index | No changes | One file edited | Symbols | References | Edges |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 181.70 s | 0.105 s | 0.680 s | 279,257 | 1,242,037 | 408,603 |

Times include CLI startup. The edit time is the median of three changes
to a call appended to `kernel/fork.c`. The check verified the new path and
6,495 unchanged reference IDs after each edit. It restored the file and
checked the original counts. These timings exclude the kernel build and
browser rendering.

Three x86-64 `defconfig` runs indexed all 2,822 C translation units in the
build without compiler errors. All kept 6,955 reference IDs stable and
found 22 functions writing `file.f_pos`. The watch column measures the
time from saving `kernel/fork.c` to a search result in the local API.

| Build | Cold index | No changes | CLI edit | Watch edit |
| --- | ---: | ---: | ---: | ---: |
| [5df93ac](https://github.com/mykvador/callmap/actions/runs/50621720447) | 1,313.50 s | 0.066 s | 0.950 s | 1.014 s |
| [9ee4f18](https://github.com/mykvador/callmap/actions/runs/50624601340) | 1,840.94 s | 0.099 s | 1.390 s | 1.355 s |
| [30c6b6a](https://github.com/mykvador/callmap/actions/runs/50638981162) | 817.27 s | 0.084 s | 0.719 s | 0.527 s |

Each edit column reports a median. Hardware and builds vary between runs.
With `30c6b6a`, the first save took 1.361 s to appear in search, including
the initial header cache build. The next four took 0.514–0.532 s. Editing
a header or changing compiler options can invalidate the cache.

All three runs found the route from `ksys_write` through
`vfs_write` and `new_sync_write` to `ext4_file_write_iter`. The last hop
depends on the file's `write_iter` callback. See [the benchmark](scripts/kernel.py)
and [the build configuration](.github/workflows/kernel.yml).

## Build and test

Install Rust 1.85 or newer, Node.js 24 and libclang 17 or newer.
Point `LIBCLANG_PATH` at the directory containing the library if the loader
cannot find it. Node is used at build time.

```sh
cargo build --release --locked
cargo test --locked
cargo clippy --all-targets -- -D warnings
npm ci
npm run check
npm test
```

To test the browser and produce the standalone example, install Chrome
and the Python Playwright package, then run

```sh
python scripts/demo.py target/release/callmap callmap-demo.html
python tests/browser.py target/release/callmap callmap-demo.html
```

The [portable workflow](.github/workflows/portable.yml) runs the packaged
executable without `LIBCLANG_PATH`. A version tag prepares a draft release
with checksums for review.

[MIT license](LICENSE)
