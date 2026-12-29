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
| `memchr` | `2.8.4` | `Unlicense OR MIT` | `LICENSES/MEMCHR-UNLICENSE.txt`, `LICENSES/MEMCHR-LICENSE-MIT.txt`, `LICENSES/MEMCHR-COPYING.txt` |
| `ureq` | `2.12.1` | `MIT OR Apache-2.0` | `LICENSES/UREQ-LICENSE-MIT.txt`, `LICENSES/UREQ-LICENSE-APACHE.txt` |
| `native-tls` | `0.2.18` | `MIT OR Apache-2.0` | `LICENSES/NATIVE_TLS-LICENSE-MIT.txt`, `LICENSES/NATIVE_TLS-LICENSE-APACHE.txt` |
| `schannel` | `0.1.31` | `MIT` | `LICENSES/SCHANNEL-LICENSE.md.txt` |
| `base64` | `0.22.1` | `MIT OR Apache-2.0` | `LICENSES/BASE64-LICENSE-MIT.txt`, `LICENSES/BASE64-LICENSE-APACHE.txt` |
| `log` | `0.4.35` | `MIT OR Apache-2.0` | `LICENSES/LOG-LICENSE-MIT.txt`, `LICENSES/LOG-LICENSE-APACHE.txt` |
| `once_cell` | `1.21.4` | `MIT OR Apache-2.0` | `LICENSES/ONCE_CELL-LICENSE-MIT.txt`, `LICENSES/ONCE_CELL-LICENSE-APACHE.txt` |
| `smallvec` | `1.16.7` | `MIT OR Apache-2.0` | `LICENSES/SMALLVEC-LICENSE-MIT.txt`, `LICENSES/SMALLVEC-LICENSE-APACHE.txt` |
| `stable_deref_trait` | `1.2.1` | `MIT OR Apache-2.0` | `LICENSES/STABLE_DEREF_TRAIT-LICENSE-MIT.txt`, `LICENSES/STABLE_DEREF_TRAIT-LICENSE-APACHE.txt` |
| `url` | `2.5.9` | `MIT OR Apache-2.0` | `LICENSES/URL-LICENSE-MIT.txt`, `LICENSES/URL-LICENSE-APACHE.txt` |
| `form_urlencoded` | `1.2.3` | `MIT OR Apache-2.0` | Same `url` workspace license (`LICENSES/URL-LICENSE-*.txt`) |
| `percent-encoding` | `2.3.2` | `MIT OR Apache-2.0` | Same `url` workspace license (`LICENSES/URL-LICENSE-*.txt`) |
| `idna` | `1.1.0` | `MIT OR Apache-2.0` | `LICENSES/IDNA-LICENSE-MIT.txt`, `LICENSES/IDNA-LICENSE-APACHE.txt` |
| `idna_adapter` | `1.2.2` | `Apache-2.0 OR MIT` | Same `idna` license (`LICENSES/IDNA-LICENSE-*.txt`) |
| `utf_types` / `utf8_iter` | `1.0.0` / `1.1.0` | `Apache-2.0 OR MIT` | `LICENSES/IDNA-LICENSE-*.txt` (standard Apache-2.0 / MIT text) |
| ICU4X (`icu_*`, `litemap`, `potential_utf`, `tinystr`, `writeable`, `yoke`, `zerofrom`, `zerotrie`, `zerovec`) | `0.1–2.4` | `Unicode-3.0` | `LICENSES/ICU4X-LICENSE.txt` |

## Why user executables need no C runtime or SDK

Kestrel emits an exported entry point (`kestrel_main_crt`) that calls `kestrel_entry()` followed by `kestrel_rt_finish()` inside `kestrel_runtime.dll`.
`lld-link.exe` links the generated COFF object directly against `lib/kestrel_runtime.dll.lib` with `/entry:kestrel_main_crt /subsystem:console`.
`kestrel build` copies `kestrel_runtime.dll` next to the output `.exe` and prints its path.
