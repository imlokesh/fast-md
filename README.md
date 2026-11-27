<p align="center"><img src="assets/icon.png" width="96" alt="fast-md icon"></p>

<h1 align="center">fast-md</h1>

<p align="center">A simple, fast Markdown viewer and editor for Windows, written in Rust.</p>

<p align="center"><img src="docs/screenshot.png" width="800" alt="fast-md in split view"></p>

Double-click a `.md` file and it opens straight into a clean preview. Switch to edit mode to change it, or use split view to edit with a live preview. There are no tabs, no file explorer and no project panes: one window per file.

## Features

- **Preview, Edit and Split modes.** Opens in preview; switch with the toolbar at the top right or with the keyboard.
- **Fast startup.** The first screen is rendered in Rust with [pulldown-cmark] and sent with the page. The editor, syntax highlighter, math and diagram code load only when they're needed.
- **GitHub-flavored Markdown:** tables, task lists, strikethrough, footnotes and autolinks.
- **Syntax highlighting** in code blocks ([highlight.js]).
- **Math** with `$inline$` and `$$display$$` ([KaTeX]), loaded only if the document has math.
- **Mermaid diagrams** in ` ```mermaid ` blocks, loaded only if the document has a diagram.
- **CodeMirror 6 editor** with Markdown highlighting, highlighting inside fenced code, undo/redo, and search (<kbd>Ctrl</kbd>+<kbd>F</kbd>).
- **Light and dark themes** that follow the Windows setting.
- **Relative images and links work.** Clicking a link to another `.md` file opens it in the same window; web links open in your browser.
- **Drag and drop** a file onto the window to open it.
- Asks before closing or switching files when there are unsaved changes.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>1</kbd> | Preview |
| <kbd>Ctrl</kbd>+<kbd>2</kbd> | Edit |
| <kbd>Ctrl</kbd>+<kbd>3</kbd> | Split view |
| <kbd>Ctrl</kbd>+<kbd>E</kbd> | Switch between preview and edit |
| <kbd>Ctrl</kbd>+<kbd>\\</kbd> | Turn split view on or off |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> | Save |
| <kbd>Ctrl</kbd>+<kbd>O</kbd> | Open a file |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Find (in the editor) |
| <kbd>Ctrl</kbd>+mouse wheel | Zoom |

## Install

Download `fast-md-setup-x.y.z.exe` from [Releases](https://github.com/imlokesh/fast-md/releases) and run it.

- Installs for the current user only, to `%LocalAppData%\Programs\fast-md`. No admin rights needed.
- Registers fast-md for `.md` and `.markdown` files. The **"Make fast-md the default app"** option is checked by default.
- If Windows already has a default app chosen for `.md`, it may still ask once which app to use. Pick **fast-md** and tick **Always use this app**. You can also do this in *Settings → Apps → Default apps*.
- Requires the Microsoft Edge **WebView2 Runtime**, which comes with Windows 11 and current Windows 10.

Uninstall from *Settings → Apps*. This removes the file associations and fast-md's WebView data in `%LocalAppData%\fast-md`.

## Build from source

Requirements: [Rust](https://rustup.rs) (stable), and optionally [Node.js](https://nodejs.org) and [Inno Setup 6](https://jrsoftware.org/isinfo.php).

```powershell
# The built frontend is committed in assets/dist, so this is all you need for the exe:
cargo build --release            # -> target\release\fast-md.exe

# Only needed if you change anything under web/:
cd web; npm install; npm run build; cd ..

# Installer (ISCC.exe is in your Inno Setup 6 install folder):
ISCC.exe installer\fast-md.iss
# -> installer\Output\fast-md-setup-0.1.0.exe
```

## How it works

- A [tao] window with a [wry] WebView2. All UI files are built into the exe and served from a custom `app://` protocol. Files in the document's folder are served under `/doc/`, so relative images work.
- Markdown is rendered in Rust ([pulldown-cmark]). In split view the editor sends each change to Rust over IPC (at most once per animation frame), and Rust sends back the new HTML.
- A strict Content-Security-Policy blocks scripts embedded in Markdown files, navigation is limited to the app's own origin, and the browser's own keyboard shortcuts (reload, print, etc.) are turned off.

## License

[MIT](LICENSE)

[pulldown-cmark]: https://github.com/pulldown-cmark/pulldown-cmark
[highlight.js]: https://highlightjs.org
[KaTeX]: https://katex.org
[tao]: https://github.com/tauri-apps/tao
[wry]: https://github.com/tauri-apps/wry
