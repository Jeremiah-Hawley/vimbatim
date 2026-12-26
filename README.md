# Vimbatim

Vimbatim is a `.docx` editor built for collegiate policy debate. It does the job of [Verbatim](https://github.com/ashtarcommunications/verbatim), the Word add-in most debaters use, without needing Word: the same Pockets, Hats, Blocks and Tags, the same F-keys, and the same `.docx` files. Your backfiles and team Dropbox work as they are, and teammates on Verbatim can open what you save.

It also has tabs, a PDF reader with OCR, optional Vim keys, and an optional AI sidebar. It's written in Rust on [GPUI](https://www.gpui.rs/), the GPU-accelerated toolkit behind the Zed editor.

> **Vimbatim is in beta.** Keep backups of anything you can't lose, and check your speech doc before the round.

[Features](#features) · [Install](#install) · [Shortcuts](#shortcuts) · [AI setup](#ai-setup-optional) · [Support](#support)

## Features

### Cutting cards
- Card styles, condense, shrink, emphasis and highlighting on Verbatim's F-keys. Every shortcut can be changed.
- Auto Cite, Copy Previous Cite, acronym highlighting and Extract Card.
- Quick Cards, for text you insert again and again.
- **Insert Block:** search the files you list in settings by `group/file/block` and drop a block in without opening its file.

### Files and tabs
- Documents, PDFs and the AI chat all open in tabs, so there are no more ten Word windows. Drag a tab, or a file from the sidebar, to either side of the window to see two at once. Each side keeps its own tabs.
- A sidebar with your folders and an outline of the current document.
- Recovery of unsaved work after a crash, and previous versions of each file. Autosave is optional.

### PDFs
Open a `.pdf` in its own tab, or in the split beside your document, and cut straight from it.

- **Copy text cleanly.** Drag to select, then press Enter to insert it at your cursor. Broken lines and split words are repaired for you.
- **Read scans.** OCR runs on your own computer; nothing is uploaded. It makes mistakes, so check the text against the page before you use it as evidence. Lines it was less sure of are underlined.
- **Highlight and underline.** Marks come along as real formatting when you paste or insert the text.
- **Mark cut sections** and jump between them with `[` and `]`. Right-click one to copy, rename or remove it, or to send it to the AI.

> Marks are saved in the PDF itself, so other viewers show them. Ctrl+Z in the PDF takes the last one back. Damaged, locked, signed and read-only PDFs can't be marked.

### In the round
- Send cards to a speech doc with one key, and arrange it side by side with your files.
- Save send docs, read docs and marked cards, and drop a marker where you stopped reading.
- Speech and prep timers, word counts with read times at your own speed, and a distraction-free read mode.

### Vim mode
Off by default. It covers the core of Vim: Normal, Insert, Visual, Visual Line and Replace modes, motions, operators, text objects, registers, macros, search, `.` repeat, and commands such as `:w`, `:e` and `:%s`. You can also bind your own Normal-mode key sequences to Vimbatim's commands. It isn't all of Vim, and more is on the way.

### Make it yours
Eight color themes plus your own, custom fonts, sizes and highlight colors, all in one settings menu.

## Install

There are no public downloads yet, so for now you build Vimbatim from source. When builds are ready, they'll be on the [Releases page](https://github.com/Jeremiah-Hawley/vimbatim/releases).

1. Install [Rust](https://rustup.rs/) and [Git](https://git-scm.com/). On Windows, let the Rust installer add the Visual Studio C++ tools. On macOS, install Xcode.
2. On Linux, install the build libraries. For Ubuntu or Debian:
   ```sh
   sudo apt-get install build-essential clang cmake pkg-config libssl-dev \
     libwayland-dev libxkbcommon-x11-dev libxcb1-dev libx11-dev libvulkan-dev \
     libfontconfig1-dev libfreetype6-dev libasound2-dev libzstd-dev
   ```
3. Download and run it:
   ```sh
   git clone https://github.com/Jeremiah-Hawley/vimbatim.git
   cd vimbatim
   cargo run --release
   ```

The first build takes a while; later ones are much faster.

## Shortcuts

These are the defaults; on a Mac, use Cmd for Ctrl. Change any of them in **Settings → Keybindings**.

| Key | Does | Key | Does |
|---|---|---|---|
| F2 | Paste (smart) | F8 | Cite |
| F3 | Condense | F9 | Underline |
| F4 | Pocket | F10 | Emphasis |
| F5 | Hat | F11 | Highlight |
| F6 | Block | F12 | Clear formatting |
| F7 | Tag | `` ` `` | Send to speech doc |
| Ctrl+Shift+P | Insert Block | Ctrl+Shift+T | Timer |
| Ctrl+Shift+R | Read mode | Ctrl+, | Settings |
| Ctrl+\ | Split or join the panes | Alt+\ | Switch pane |
| Ctrl+Alt+\ | Move tab to the other pane | | |

## AI setup (optional)

AI is off until you turn it on. Vimbatim has no AI of its own: it runs a command-line agent you already have, either [Claude Code](https://code.claude.com/docs) or Pi.

1. Install one of them and sign in.
2. Turn on AI in **Settings → AI** and choose which one to use.

It can cut a card from an article or a PDF section, write a cite from a link, underline a card, repair text and formatting, translate, or answer questions about your open documents. By default it asks before it edits. What you send goes to the agent's provider, under your own account. Check every card and cite it makes against the source.

## Your settings

Settings and shortcuts are in one file, so moving to a new computer means copying it across:

- **Linux and macOS:** `~/.vimbatim/settings.conf`
- **Windows:** `%APPDATA%\vimbatim\settings.conf`

AI settings are in `ai.json` in the same folder.

## Development

```sh
./run.sh            # build and launch
cargo test          # run the tests
```

## Coming in 2.0

- A more compact file format
- Knowledge graph
- Dropbox and Slack integration
- Extensions

## Support

Two ways to help:

- [Buy me a coffee](https://buymeacoffee.com/jeremiahhawley).
- Email uwyohawleyj@gmail.com with ideas and bugs, or to ask about contributing. You can also [open an issue](https://github.com/Jeremiah-Hawley/vimbatim/issues).

## Credits

OCR uses the PP-OCRv5 models from [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) (Apache-2.0). Parts of the PDF viewer follow [gpui-pdf](https://crates.io/crates/gpui-pdf) (MIT). License files for bundled fonts, models and code are in [`assets/`](assets).
