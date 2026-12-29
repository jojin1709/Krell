# Kestrel for Visual Studio Code

Syntax highlighting, snippets, live LSP diagnostics, and **Run** / **Format** commands for Kestrel (`.ks`).

## Features

- Syntax highlighting and bracket/comment configuration for `.ks` files
- Code snippets (`main`, `main!`, `fun`, `pubfun`, `struct`, `let`, `var`, `if`, `ife`, `for`, `while`, `catch`, `limit`, `allow`, `import`, `say`)
- Live errors via `kestrel lsp`
- **Kestrel: Run File** (`kestrel.runFile`)
- **Kestrel: Format File** (`kestrel.formatFile`)

## Install from `.vsix`

1. Download the `kestrel-windows-x86_64.zip` release from GitHub Releases and unzip it (for example, to `C:\kestrel\`).
2. Install the extension from the packaged `.vsix`:
   ```powershell
   code --install-extension editors\vscode\kestrel-lang-0.4.0.vsix
   ```
   Or in VS Code: open **Extensions**, click `...`, choose **Install from VSIX...**, and select `kestrel-lang-0.4.0.vsix`.
3. Open **Settings** (`Ctrl+,`), search for **`kestrel.path`**, and set it to your `kestrel.exe` path (for example, `C:\kestrel\kestrel.exe`) if `kestrel` is not on your `PATH`.

## Commands

Open the Command Palette (`Ctrl+Shift+P`) with a `.ks` file open:

- **Kestrel: Run File** — saves and runs the active file in a Kestrel terminal
- **Kestrel: Format File** — saves and formats the active file with `kestrel fmt`

## Notes

- If `kestrel.path` cannot be found, the extension displays an error message with an **Open Settings** button.
- Dual-licensed under MIT OR Apache-2.0.
