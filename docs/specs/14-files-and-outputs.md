# 14. Files and outputs

Status: Built (branch `agent/files-outputs`) · Phase 3 · Size M · Depends on: —

## Problem

The agent has no notion of files:

- **Uploading.** A file input shows up in `read_page` as a button (`ui/agent-page.js` maps
  `type=file` to role `button`). Clicking it opens the system's file picker, which the agent
  can't see or use; the task stalls behind a dialog on the user's screen.
- **Downloading.** Downloads go through WebView2's own download popup on Windows and straight
  into `~/Downloads` on macOS (`with_download_started_handler` in `src/mac/mod.rs`). The agent
  isn't told a download started, finished, or where the file is.
- **Producing results.** "Make me a spreadsheet of these 40 listings" can only end as a long
  message. There's nowhere to put a CSV, and nothing in the panel to open one.
- **Using the user's files.** "Fill this form from my CV" has no way in.

## What others do

- **Aside** has an **Outputs** panel where research and tasks leave cited tables and files, and
  **Projects**: a local working folder with reference files the agent may use (company docs).
  Its agent also has bash and a JS REPL, so it can read and write files freely, behind an OS
  sandbox and permission modes (company docs).
- **Comet**: in 2025 reviewers found it couldn't upload files from the computer (only in-page
  attachments) and pasted a link where an attachment was asked for; `file://` addresses are now
  hard-blocked after the "PleaseFix" local-file exfiltration report (TestingCatalog, Zenity,
  The Register; independent). No current official page covers agent file handling.

## Goal

- The agent can put a file into a page's file input, from a short list of places the user
  controls.
- It knows when a download it caused starts and finishes, and where the file is.
- It can save what it made (tables, lists, text) as files, which show up in the panel.
- It can read files only from folders the user explicitly shared.

## Non-goals

- General filesystem access, shell commands, or running files.
- Opening `file://` addresses in tabs: still denied (`policy::check_navigate`).
- Editing the user's existing files in place.
- Office formats (XLSX, DOCX) in the first version; CSV opens in any spreadsheet app.

## What the user sees

- **Outputs.** A strip above the composer when a chat has files: "2 files · listings.csv ·
  summary.md". Each opens with the system's default app, or **Show in folder**. Files live in
  `Downloads/Agent/` (see Design).
- **Shared folders.** Chat menu (the panel's title) → **Files the agent can use** → **Add a
  folder…** (system folder picker). Listed with **Remove**. Empty by default.
- **Opening.** **Open** is offered only for documents, pictures and media (`opens_safely`): a
  download could be a program. Anything can be shown in its folder.
- **Upload.** A step reads "Attaching cv.pdf to “Upload résumé”", and asks first the first time
  in a chat: "**Upload cv.pdf to jobs.example.com?**" [Allow] [No].
- **Download.** "Downloading report.pdf… → Saved to Downloads/report.pdf".

## Design

### Places

| Place | Path | Agent can |
|---|---|---|
| Outputs | `<Downloads>/Agent/` (created on first use; on Windows the Downloads known folder, `FOLDERID_Downloads`) | write new files, read, upload |
| Downloads it caused | wherever the download landed | read, upload |
| Shared folders | chosen by the user | read, upload (never write) |

A path the model gives is resolved (`std::fs::canonicalize`) and must sit inside one of these;
symlinks and `..` that lead out are refused. Kept in `Settings` (`agent.json`): `sharedFolders:
[path]`. Downloads the agent caused are remembered per chat (`Chat.files`).

### Tools the model sees

| Tool | Parameters | Returns | Rule |
|---|---|---|---|
| `save_file` | `name`, `format` (`csv`, `md`, `txt`, `html`, `json`), `content` (string; for `csv`, `rows: [[…]]` instead) | `{path: "Agent/listings.csv", bytes}` | Runs (new file only; a name that exists gets " (2)"). Undo deletes it if it's unchanged |
| `list_files` | `place` (`outputs`, `downloads`, or a shared folder's name, optionally with a folder inside it: `Docs/Jobs`) | names, sizes, dates (max 200, newest first) | Read |
| `read_file` | `path` (`Agent/…`, `Downloads/…` for its downloads, `<shared name>/…`, or a bare name from its outputs or downloads) | text (UTF-8, UTF-16 with a BOM, else Windows-1252; first 20,000 characters); for PDF and binary files, a line saying so | Read; content fenced like page text |
| `upload_file` | `ref` (a file input from `read_page`, or a label or drop zone holding one), `paths` (1–10), `tab_id` | `{ok, names}` | Page rule (site permission) + ask once per chat per site |
| `wait_for_download` | `ms` (≤ 60000, default 30000) | `{path, name, bytes, state}` of the newest download in the agent's tab not yet reported | Read |

`save_file` writes CSV with proper quoting (RFC 4180, CRLF) and a UTF-8 BOM (so spreadsheet
apps read accents right), and puts `'` before cells a spreadsheet would run as a formula (`=`,
`+`, `-`, `@`, tab, CR; plain numbers like `-5` stay numbers). `md`, `txt` and `html` as given;
`json` must parse. Size cap 10 MB per file. The name is cleaned to one valid file name on both
systems (no path, no `<>:"|?*` or control characters, no leading dots, no trailing dots or
spaces, `CON`/`NUL`/`COM1`… get a `_`, at most 120 bytes before the extension).

### Upload

`read_page` lists file inputs with `accept`, `multiple` and `(hidden)`: most sites hide the
input behind a styled button, so hidden file inputs are listed too (in document order).

The paths are checked first (`files::resolve`), then the page script's `fileTarget(ref)` finds
the input (the ref itself, a label for one, or an element holding exactly one) and says whether
it takes several files and which types; the files must fit (`files::accepts`). Then the rules:
site permission, and "Upload cv.pdf to jobs.example.com?" once per chat per site
(`policy::check_upload`, `Grants::uploads`).

Windows: `Runtime.evaluate` of `fileInputNode(ref)` (with `returnByValue: false`) gives the
input as a remote object, and `DOM.setFileInputFiles` takes its `objectId` and the files'
paths, through `View::cdp`; the object group is released after. The page gets real `input`
and `change` events, and `fileState` checks it has the files. No attribute is written into the
page (the proposal's `markFileInput` + `DOM.querySelector` isn't needed).

macOS (and on Windows if the protocol route fails): the page script builds `File`s from the
bytes (base64) and assigns them with a `DataTransfer` (`input.files = dt.files`), then fires
`input` and `change`. WebKit and Chromium both allow this assignment (the proposal assumed
browsers forbid it), so no drop events are needed. Up to 25 MB in all; above that, or if a page
refuses, `upload_file` says "Ask the user to attach <name> themselves".

The page script also stops pickers: a click on a file input (or a label for one) through
`click` fails with "That opens a file picker, which the agent can't use. Use upload_file with
ref eN.", and so does `type_text` into one or Enter/Space on a focused one. While the agent
clicks or presses a key (from `locate`/`focusEditable` until `pickerCheck`, at most 4 s), a
click that would open a picker some other way (a button calling `input.click()` or
`showPicker()`, an invisible input laid over a drop zone) is stopped too, and the step's result
says to use `upload_file` with that input's ref. This matters on macOS, where wry answers a
picker with a modal open panel.

### Downloads

Windows (`src/win/files.rs`): `add_DownloadStarting` (`ICoreWebView2_4`) per tab in
`configure_tab`, keeping WebView2's own download UI. Every download posts
`Event::Download { id, tab, path, state, bytes }` when it starts (`ResultFilePath`) and when its
`DownloadOperation`'s `StateChanged` says completed or interrupted (with the reason in words).

macOS (`src/mac/files.rs`): wry 0.57's `with_download_started_handler(FnMut(String, &mut
PathBuf) -> bool)` gives the destination (`~/Downloads`, " (n)" for a name in use);
`with_download_completed_handler(Fn(String, Option<PathBuf>, bool))` gives no path on macOS,
so downloads under way are matched by tab and address.

The browser keeps only downloads in the tab the agent works in, started while it works
(`Chat.files`); the user's own are ignored. The panel shows "Downloading report.pdf…", then
"Saved to Downloads/report.pdf" and a file chip, or the failure. `wait_for_download` waits
for the newest one not yet reported and says where it is; a finished download can then be
read and uploaded (as `Downloads/<name>`). It can't be listed in the Downloads folder at large.

### Panel

`Row` gains a kind `File { file }` (an id into `Chat.files`, which holds the path and name;
the row's text is the name, its detail where it is) shown as a file chip with the steps that
made it (they stay in sight when the steps fold); the outputs strip lists a chat's files. The
panel gets `files: [{id, name, path, kind, open}]` and `folders: [{name, path}]` and sends
`openFile`/`showFile {id}`, `addFolder` and `removeFolder {path}`. Opening goes through the
shell (`ShellExecuteW` "open", and `SHOpenFolderAndSelectItems` to show it, on Windows;
`NSWorkspace openURL:` and `activateFileViewerSelectingURLs:` on macOS), never through a tab.
The folder picker is `IFileOpenDialog` (`FOS_PICKFOLDERS`) or `NSOpenPanel`, run as a
`WindowAction` outside the browser's borrow; `Event::FolderPicked` follows.

## Safety

- Reading and uploading only inside the places above; the check is on the canonical path, in
  Rust, before any file is touched.
- Upload is a page action: needs the site permission and asks once per chat per site, naming the
  files ("Upload cv.pdf to jobs.example.com?"). A page can't pick the file; the model names it
  and the user sees it.
- File content goes to the model as untrusted data (fenced; 11).
- `save_file` never overwrites and never writes outside `Agent/`. It can't create executable
  types: the format list is fixed.
- `file://` stays denied; local files are never opened in a tab, so a page can't read them.

## Testing

- Unit (`src/agent/files.rs`, temp folders only, never the real Downloads): path containment
  (`..`, absolute, UNC, drive-relative `C:x`, `~`, symlinks and junctions that lead out, case),
  file names (reserved Windows names, illegal characters, long and unicode names), " (2)"
  de-duplication, CSV quoting and formula cells, size caps, text encodings vs binary, `accept`.
  `policy.rs`: uploads need the site, then ask once per chat per site.
- `tests/agent-page.mjs` (Chromium and WebKit) on `tests/fixtures/agent/upload.html`: hidden
  file inputs are listed; clicking a file input or its label refuses with the upload hint; a
  button that opens a hidden input's picker, and a real click on an invisible overlay input, are
  stopped; `fileTarget`; `setFiles` fires `input`/`change` with the right names, sizes and
  types; and in Chromium, `DOM.setFileInputFiles` on the object from `fileInputNode`.
- `tests/ui.mjs`: file chips with their steps, the outputs strip, Files the agent can use.
- Live window tests can't run here (no visible windows); the DownloadStarting path, the folder
  picker and Open/Show in folder are only built (Windows) and type-checked (macOS).

## Open questions

- PDF text extraction for `read_file`: skipped at first (it says it's a PDF and can still be
  uploaded); a small Rust crate later?
- Should outputs live per chat (`Agent/<chat title>/`) to keep the folder tidy?
- Allow the agent to write into a shared folder when the user ticks "Agent may save here"?
