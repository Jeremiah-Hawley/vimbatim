# Description
Vimbatim is a .docx editor (like Word, LibreOffice, or OpenOffice), designed specifically for collegiate policy debate. It's written in Rust and uses Zed Industries' GPUI crate for fast, GPU accelerated graphics and word processing. 

# Features
## Verbatim Editing
"Verbatim" style formatting, no need to switch to a new file organization pattern because vimbatim both uses the same formatting style as Verbatim, but is also completely backwards compatable with verbatim, so there's no need to refactor your backfiles or dropbox.

## Tab Menu
We've all had to have 10 different word docs open in 10 different word windows, that sucks. Vimbatim solves this issue by having a scrollable tabs system, just like your internet browser, code editor, or note taking app. 

## Vim Motions
Vimbatim has (limited) support for Vim motions, thus the name. This makes cutting cards and editing files faster and more efficient. 
While support is currently limited to core Vim functionality, rest assured more will be added in the future.

## File-based settings
All settings for vimbatim are stored in /settings.conf, this means that if you move devices the only thing you need to do to get all your preferred settings on your new machine is copy your old settings.conf menu into the new computer.

## File Explorer
Vimbatim also has a built in file explorer that's toggleable from the navigation bar we're all used to. This allows you to open new files in new tabs and search your folders directly from the word editor, no more alt-tabbing to file explorer to search the backfiles.

## PDF Reader
Open a `.pdf` from the file explorer, the open dialog, or `:e`, and it appears beside your document. Drag to select text, then press Enter to insert it at your cursor, or copy it. With Vim mode on, `j` and `k` scroll the PDF. Broken lines and words split across lines are repaired for you.

Scanned pages are read with OCR on your own computer; nothing is uploaded. OCR makes mistakes, so check that text against the page before you use it as evidence. Lines it was less sure of are underlined.

OCR uses [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR)'s PP-OCRv5 models (Apache-2.0). Parts of the viewer follow [gpui-pdf](https://crates.io/crates/gpui-pdf) (MIT).

Select text and choose **Highlight** or **Underline** (or use your usual shortcuts) to mark up the PDF. Marks are saved in the PDF itself, so other viewers show them, and they come along as real formatting when you paste or insert the text into your document. Ctrl+Z in the PDF takes the last mark back. Damaged, locked, signed and read-only PDFs can't be marked.

**Mark cut section** bookmarks the selected text. Jump between sections with `[` and `]` or from the Sections list. Right-click a section to copy, rename or remove it, or, with AI on, to have it explained or cut into a card.

## One Setting to Rule Them All
Because vimbatim is build from the ground up with debaters needs in mind, all your settings are in one place, no more having your word settings and verbatim settings in different places. All settings and keybinds can be changed from the same place - the settings menu.

# How to install Vimbatim


# How you can support Vimbatim
You can support Vimbatim buy donating at https://buymeacoffee.com/jeremiahhawley (my buy me a cofee page)
or
You can email me at uwyohawleyj@gmail.com with any ideas, suggestions, or to request to be a contributor.


# COMING SOON (V2.0)
More Compact File Format,
Knowledge Graph,
Dropbox integration, 
Slack integration, 
Extension support, 
AI powered card cutting
