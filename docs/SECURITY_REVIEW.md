# Kestrel Security & Hardening Review

Date: 2026-12-29

## CI Run `52462916598` Status
- Commit `bc1bd7a` failed **only** in `e2e_m7_http_get_post_and_net_permission` because the test's mock `TcpListener` performed a single `read()` and closed the socket before reading `ureq`'s full POST body (`os error 10053`).
- `package-windows` and `test-release-zip` (`dumpbin /dependents`) both **passed** on `bc1bd7a`.
- Fixed in commit `72e2795` — CI run `52463694238` passed **3/3 green**.

## Findings & Fixes Applied

### 1. Thread Permission & Resource-Limit Inheritance (`@allow` and `@limit`)
- **Vulnerabilities found:**
  - `Store::perms` lived inside the shared `GLOBAL_STORE` `Mutex`, so concurrent threads shared a single permission stack.
  - `Store::contracts` lived inside the shared `GLOBAL_STORE` `Mutex`, so unrelated threads affected each other and spawned threads did not have an isolated contract tree.
- **Fixes:**
  - Moved active permission frames to `thread_local!` `THREAD_PERMS: RefCell<Vec<PermFrame>>` with an unpoppable `THREAD_PERM_FLOOR`.
  - Moved active `@limit` frames to `thread_local!` `THREAD_CONTRACTS: RefCell<Vec<Arc<Mutex<ContractFrame>>>>` with an unpoppable `THREAD_CONTRACT_FLOOR`.
  - `kestrel_rt_spawn()` snapshots and installs the caller's active `THREAD_PERMS` and **clones the `Arc` pointers** of `THREAD_CONTRACTS` (sharing the **exact same** remaining memory & step budgets across parent, child, and grandchild — spawning 1 or 100 threads cannot multiply budget!).
  - Verified by `sec_thread_inherits_allow_and_cannot_escape` and `sec_limit_per_thread_tree_1_100_nested_and_isolation` (1-thread escape, 100-thread escape, nested spawns, parent returning before child finishes, and unrelated-thread isolation).

### 2. Path Permission Hardening (`@allow(fs.read / fs.write)`)
- **Vulnerabilities addressed:**
  - **UNC & extended-length device paths:** `\\server\share\...`, `//server/share/...`, and `\\?\...` are now explicitly rejected unless the allowed prefix itself uses UNC/device syntax.
  - **Symlinks, junctions, and Windows 8.3 short names:** Added `canonicalize_best_effort()`, which calls `std::fs::canonicalize()` on the deepest existing ancestor directory and appends normalized non-existent trailing segments, stripping Windows `\\?\` verbatim prefixes before component-by-component comparison.
  - **Case sensitivity & sibling prefixes:** Component-wise comparison with ASCII lowercase normalization on Windows ensures `DATA/file.txt` matches `data/` while `data2/file.txt` never matches `data`.
  - Verified by `sec_allow_attacks_traversal_abs_unc_case_and_symlink`.

### 3. Shared Memory, Threads & `collect_cycles()`
- `GLOBAL_STORE` (`OnceLock<Mutex<Store>>`) serializes all heap allocation, refcount updates, and `collect_cycles()` across threads.
- `CALL_DEPTH` and `CALL_STACK` remain `thread_local!` so each thread maintains its own independent call depth guard and stack trace.
- Verified by `sec_collect_cycles_concurrent_with_threads` (4 concurrent worker threads allocating/releasing while the main thread repeatedly calls `kestrel_rt_collect_cycles()`, ending at `live_count == 0`).

### 4. HTTPS / TLS Certificate Validation
- On `windows-msvc`, Linux, and macOS, `ureq v2.12.1` uses `native-tls` (Windows SChannel) with strict certificate verification enabled by default.
- Added `sec_https_bad_cert_rejected` (runs on non-`windows-gnu` targets) confirming invalid/untrusted TLS endpoints are rejected.

### 5. Supply Chain, Licenses & DLL Audit
- Added 23 verified upstream license files in `LICENSES/` covering `ureq`, `native-tls`, `schannel`, `memchr`, `url`, `idna`, `base64`, `log`, `once_cell`, `smallvec`, `stable_deref_trait`, and ICU4X (`Unicode-3.0`).
- Updated `packaging/windows/MANIFEST.md` with the complete `cargo tree` inventory of crates linked into `kestrel_runtime.dll`.
- `.github/workflows/ci.yml` fails CI if any file in `LICENSES/` is missing from the release zip, and audits `dumpbin /dependents` against the Windows system DLL allowlist.

## Known Limits (Honest Disclosures)
- **Not a secure sandbox:** `@allow` and `@limit` are **safety limits / guardrails**, not a security boundary or OS sandbox for untrusted hostile code.
- **TOCTOU on filesystem checks:** path canonicalization happens immediately before `std::fs` calls; an external process racing to swap a symlink between check and open (file check-then-open race) is not eliminated without OS handle-relative APIs (`openat` / Windows file handles).
- **`windows-gnu` TLS:** local `windows-gnu` builds without `dlltool.exe` fall back to plain HTTP/1.1 (`https://` returns an explicit error). All official `windows-msvc` builds include `native-tls` HTTPS/TLS.
- **Hard OS memory limits:** `@limit(memory: ...)` tracks estimated `Store` heap bytes, not OS RSS, call stack pages, or transient allocator buffers inside third-party crates.
- **No static sandbox proof:** `@limit` and `@allow` are runtime guardrails, not formal proofs.
