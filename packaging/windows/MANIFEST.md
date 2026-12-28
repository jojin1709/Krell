# Kestrel Windows x86_64 Distribution Manifest

Every file included in `kestrel-windows-x86_64.zip` is pinned to a specific source and verified against its upstream license file in `LICENSES/`.

No Microsoft Visual Studio Build Tools, Windows SDK `.lib` files, or MinGW-w64 runtime files are redistributed.

| Bundled Path | Version | Source | License (verified from source) |
| --- | --- | --- | --- |
| `kestrel.exe` | `0.1.0` | Built from this repository (`cargo build --release -p cli`) | `MIT OR Apache-2.0` (`LICENSE`, `LICENSE-MIT`, `LICENSE-APACHE`) |
| `lib/kestrel_runtime.dll` | `0.1.0` | Built from this repository (`cargo build --release -p runtime`) | `MIT OR Apache-2.0` (contains Rust `std`, `serde_json`, `serde_core`, `itoa`, `zmij` — see below) |
| `lib/kestrel_runtime.dll.lib` | `0.1.0` | Import library emitted by `cargo build --release -p runtime` | `MIT OR Apache-2.0` |
| `tools/lld-link.exe` | LLVM `19.1.7` (`llvmorg-19.1.7`) | `https://github.com/llvm/llvm-project/releases/download/llvmorg-19.1.7/clang+llvm-19.1.7-x86_64-pc-windows-msvc.tar.xz` (`bin/lld-link.exe`) | `Apache-2.0 WITH LLVM-exception` (`LICENSES/LLVM-LLD-LICENSE.txt`) |

## Third-party crates linked into `kestrel_runtime.dll`

| Crate | Version | Upstream License (verified) | License file(s) |
| --- | --- | --- | --- |
| Rust `std` | `stable` (CI runner version) | `MIT OR Apache-2.0` | `LICENSES/RUST-LICENSE-MIT.txt`, `LICENSES/RUST-LICENSE-APACHE.txt` |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` | `LICENSES/SERDE_JSON-LICENSE-MIT.txt`, `LICENSES/SERDE_JSON-LICENSE-APACHE.txt` |
| `serde_core` | `1.0.230` | `MIT OR Apache-2.0` | `LICENSES/SERDE_CORE-LICENSE-MIT.txt`, `LICENSES/SERDE_CORE-LICENSE-APACHE.txt` |
| `itoa` | `1.0.19` | `MIT OR Apache-2.0` | `LICENSES/ITOA-LICENSE-MIT.txt`, `LICENSES/ITOA-LICENSE-APACHE.txt` |
| `zmij` | `1.0.23` | `MIT` (verified from upstream `Cargo.toml`) | `LICENSES/ZMIJ-LICENSE-MIT.txt` |

## Why user executables need no C runtime or SDK

Kestrel emits an exported entry point (`kestrel_main_crt`) that calls `kestrel_entry()` followed by `kestrel_rt_finish()` inside `kestrel_runtime.dll`.
`lld-link.exe` links the generated COFF object directly against `lib/kestrel_runtime.dll.lib` with `/entry:kestrel_main_crt /subsystem:console`.
`kestrel build` copies `kestrel_runtime.dll` next to the output `.exe` and prints its path.
