# Krell for Visual Studio Code

Syntax highlighting, snippets, live LSP diagnostics, and **Run** / **Format** commands for Krell (`.krl`).

## Features

- Syntax highlighting and bracket/comment configuration for `.krl` files
- Code snippets (`main`, `main!`, `fun`, `pubfun`, `struct`, `let`, `var`, `if`, `ife`, `for`, `while`, `catch`, `limit`, `allow`, `import`, `say`)
- Live errors, hover, go-to-definition, completion, and Format Document via `krell lsp`
- **Krell: Run File** (`krell.runFile`)
- **Krell: Format File** (`krell.formatFile`)

## Install

Install from the **[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=jojin1709.krell-lang)**:

```powershell
code --install-extension jojin1709.krell-lang
```

Or install manually from `.vsix`:

1. Download the `krell-windows-x86_64.zip` release from GitHub Releases and unzip it (for example, to `C:\krell\`).
2. Install the extension from the packaged `.vsix`:
   ```powershell
   code --install-extension editors\vscode\krell-lang-0.12.0.vsix
   ```
   Or in VS Code: open **Extensions**, click `...`, choose **Install from VSIX...**, and select `krell-lang-0.12.0.vsix`.
3. Open **Settings** (`Ctrl+,`), search for **`krell.path`**, and set it to your `krell.exe` path (for example, `C:\krell\krell.exe`) if `krell` is not on your `PATH`.

## Commands

Open the Command Palette (`Ctrl+Shift+P`) with a `.krl` file open:

- **Krell: Run File** — saves and runs the active file in a Krell terminal
- **Krell: Format File** — saves and formats the active file with `krell fmt`

## Notes

- If `krell.path` cannot be found, the extension displays an error message with an **Open Settings** button.
- Dual-licensed under MIT OR Apache-2.0.
