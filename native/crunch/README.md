# Crunch

The build uses Unity Technologies' public [Crunch fork](https://github.com/Unity-Technologies/crunch/tree/8708900eca8ec609d279270e72936258f81ddfb7), revision `8708900eca8ec609d279270e72936258f81ddfb7`, library version 1.04. Its zlib license is copied in `LICENSE.txt`. The fork's ETC encoder is included; no ETCPACK implementation is used.

`source.py` downloads the exact source archive, checks SHA-256, and prepares it under `$XDG_CACHE_HOME/unbound/dependencies/crunch`. `UNBOUND_CRUNCH_ARCHIVE` can supply that same archive locally. `UNBOUND_OFFLINE` and Cargo's offline setting prohibit downloads. The source URL, revision and archive checksum are fixed in the script. An interprocess lock and atomic directory publication allow concurrent checkouts to share the source cache.

Prepared source carries modification notices for portability patches:

- `crn_vector.cpp` selects the wide integer overloads explicitly.
- `crn_platform.h` uses portable traps and the standard file API on Apple platforms.
- `crn_mem.cpp` uses Apple's allocation-size API there.
- `crn_console.h` includes the terminal headers at file scope, outside `namespace crnlib`; the macOS SDK otherwise leaves the global `uuid_t` undeclared.
- `crn_console.cpp` returns early in `console::vprintf` when console output is disabled with no output hooks or log stream, avoiding unsynchronized counter writes on the portable ANSI path during concurrent encodes.
- `crn_timer.cpp` includes the portable time declarations.
- `crn_jpge.cpp` and `inc/crn_decomp.h` use Apple's allocation declarations there.
- `crn_core.h` and `crn_threading.h` enable atomic builtins and include `../unbound_crunch_threading.h` (standard C++14 `std::thread` task pool and synchronization primitives) when `UNBOUND_CRUNCH_STD_THREADS` is defined.

The build disables fast-math and fused multiply-add contraction. Single-texture encodes may use Crunch helper threads through the portable C++14 task pool while keeping archives byte-for-byte identical to single-threaded encodes. Archive and transcoded-block comparisons are recorded by `tests/projects/texturecompression` against Unity 6000.0.71f1.
