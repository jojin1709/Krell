# Installing Kestrel (v0.4.0) on Windows

You do **not** need Rust, Visual Studio, MinGW, or any extra installer to use Kestrel.

## 1. Unzip

Extract `kestrel-windows-x86_64.zip` anywhere you like, for example:

```text
C:\kestrel\
```

Keep all folders together (`kestrel.exe`, `tools\`, `lib\`, `LICENSES\`, `examples\`).

## 2. Check the version

Open PowerShell or Command Prompt in that folder and run:

```powershell
.\kestrel.exe --version
```

You should see:

```text
kestrel 0.4.0
```

## 3. Run your first program

```powershell
.\kestrel.exe run examples\hello.ks
```

To compile a standalone `.exe`:

```powershell
.\kestrel.exe build examples\hello.ks -o my_app.exe
.\my_app.exe
```

`kestrel build` automatically copies `kestrel_runtime.dll` next to `my_app.exe`. Keep that `.dll` in the same folder as your `.exe` when sharing it.

## 4. (Optional) Add Kestrel to your PATH

If you want to run `kestrel` from any folder:

1. Press **Win + R**, type `sysdm.cpl`, press **Enter**.
2. Open **Advanced** → **Environment Variables**.
3. Under **User variables**, select **Path** → **Edit** → **New**.
4. Add `C:\kestrel` (the folder where `kestrel.exe` is).
5. Restart PowerShell and run `kestrel version`.

## Known Limits in v0.4.0

- **Windows `x86_64` only** (Linux and macOS are not built yet).
- **`@allow` and `@limit` are safety limits, not a secure sandbox:** they guard against accidental runaway memory/steps and unintended file/network calls, not adversarial code or OS-level TOCTOU races.
- **HTTPS/TLS uses Windows SChannel (`native-tls`)** in MSVC / release builds; `windows-gnu` source builds fall back to plain `http://` only.
- **`sqrt()` on negative floats returns `NaN`** (standard IEEE 754).
- **Recursion depth is capped at `100,000` calls** on a 128 MB user stack (exits cleanly with code `1` and a friendly message).
- **Reference cycles** are not collected automatically, but `collect_cycles() -> int` frees unreachable cycles on demand.
- **No package manager or debugger yet.** (A minimal stdio LSP server is available via `kestrel lsp`.)
