# Installing Krell (v0.12.0) on Windows

You do **not** need Rust, Visual Studio, MinGW, or any extra installer to use Krell.

## 1. Unzip

Extract `krell-windows-x86_64.zip` anywhere you like, for example:

```text
C:\krell\
```

Keep all folders together (`krell.exe`, `tools\`, `lib\`, `LICENSES\`, `examples\`).

## 2. Check the version

Open PowerShell or Command Prompt in that folder and run:

```powershell
.\krell.exe --version
```

You should see:

```text
krell 0.12.0
```

## 3. Run your first program

```powershell
.\krell.exe run examples\hello.krl
```

To compile a standalone `.exe`:

```powershell
.\krell.exe build examples\hello.krl -o my_app.exe
.\my_app.exe
```

`krell build` automatically copies `krell_runtime.dll` next to `my_app.exe`. Keep that `.dll` in the same folder as your `.exe` when sharing it.

## 4. (Optional) Add Krell to your PATH

If you want to run `krell` from any folder:

1. Press **Win + R**, type `sysdm.cpl`, press **Enter**.
2. Open **Advanced** → **Environment Variables**.
3. Under **User variables**, select **Path** → **Edit** → **New**.
4. Add `C:\krell` (the folder where `krell.exe` is).
5. Restart PowerShell and run `krell version`.

## Known Limits in v0.12.0

- **Pre-built binaries available for Windows `x86_64`, Linux `x86_64`, and macOS `arm64`** via GitHub Releases (`.zip` / `.tar.gz` + `.sha256` checksums).
- **`@allow` and `@limit` are safety limits, not a secure sandbox:** they guard against accidental runaway memory/steps and unintended file/network calls, not adversarial code or OS-level TOCTOU races.
- **HTTPS/TLS uses Windows SChannel (`native-tls`)** in MSVC / release builds; `windows-gnu` source builds fall back to plain `http://` only.
- **`sqrt()` on negative floats returns `NaN`** (standard IEEE 754).
- **Recursion depth is capped at `100,000` calls** on a 128 MB user stack (exits cleanly with code `1` and a friendly message).
- **Reference cycles** are not collected automatically, but `collect_cycles() -> int` frees unreachable cycles on demand.
- **No package manager or debugger yet.** (A minimal stdio LSP server is available via `krell lsp`.)
