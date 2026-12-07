# 14. Files and outputs

Status: Proposed · Phase 3 · Size M · Depends on: —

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
- **Shared folders.** Panel menu → **Files the agent can use** → **Add a folder…** (system
  folder picker). Listed with **Remove**. Empty by default.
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
| `save_file` | `name`, `format` (`csv`, `md`, `txt`, `html`, `json`), `content` (string; for `csv`, `rows: [[…]]` instead) | `{path: "Agent/listings.csv", bytes}` | Run (new file only; a name that exists gets " (2)") |
| `list_files` | `place` (`outputs`, `downloads`, or a shared folder's name) | names, sizes, dates (max 200) | Read |
| `read_file` | `path` | text for text formats; for PDF, extracted text (later); otherwise "binary, N bytes" | Read; content fenced like page text |
| `upload_file` | `ref` (a file input from `read_page`), `paths` (1–10) | `{ok, names}` | Page rule (site permission) + ask once per chat per site |
| `wait_for_download` | `ms` (≤ 60000) | `{path, name, bytes, state}` of the newest download in the agent's tab | Read |

`save_file` writes CSV with proper quoting and a UTF-8 BOM (so spreadsheet apps read accents
right); `md` and `html` as given. Size cap 10 MB per file.

### Upload

Windows: the target element is located as for `click` (`Act::Touch`); then the DevTools call
`DOM.setFileInputFiles` with the absolute paths, through the existing `View::cdp`
(`CallDevToolsProtocolMethod` in `src/win/mod.rs`). It needs the input's node, so the page
script marks it first: `DOM.getDocument` + `DOM.querySelector` on a temporary attribute set by
a new page-script function `markFileInput(ref)` and removed right after (the page script
otherwise writes no attributes). The page gets real `input` and `change` events.

The page script also stops `click` from opening a picker: clicking an `input[type=file]` (or a
label for one) fails with "That opens a file picker. Use upload_file with this ref." so the
dialog never appears.

macOS: WebKit here has no DevTools protocol, and a page script can't set a file input's files
(browsers forbid it). Fallback that works on some sites: build a `File` from bytes passed in
and dispatch a `drop` event on the input's drop zone. Many sites won't accept it, so on macOS
`upload_file` says "Uploading isn't available here yet. Ask the user to attach <name>." unless
the drop works. *Later:* wry's file-dialog hook (`WKUIDelegate`
`runOpenPanelWithParameters`) can answer the picker with our file instead of showing it; to
verify in wry 0.57.

### Downloads

Windows: register `add_DownloadStarting` (`ICoreWebView2_4`) per tab in `configure_tab`.
Today we keep WebView2's default UI; the handler doesn't change that for the user's own
downloads. For downloads in the agent's tab while it works it records `ResultFilePath`, follows
the `DownloadOperation`'s `StateChanged` (`completed` / `interrupted`) and posts
`Event::Download { tab, path, state, bytes }`. `wait_for_download` waits on that.

macOS: `with_download_started_handler` already sees the destination; add
`with_download_completed_handler` to report completion (both exist in wry; to verify the
completion signature in 0.57).

### Panel

`Row` gains a kind `File { path, name }` shown as a file chip under the step that made it; the
outputs strip lists a chat's files (`Chat.files`). Opening goes through the shell
(`ShellExecuteW` "open" on Windows, `NSWorkspace openURL:` on macOS), never through a tab.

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

- Unit: path containment (`..`, symlinks, case and UNC paths on Windows), CSV quoting,
  name de-duplication.
- `tests/agent-page.mjs`: clicking a file input refuses with the upload hint; `markFileInput`
  sets and clears its attribute.
- Headless (Playwright Chromium, DevTools protocol): `DOM.setFileInputFiles` on a fixture form
  fires `change` and the form sees the file.
- Live window tests can't run here (no visible windows); the DownloadStarting path is covered
  by a check in `tests/e2e.mjs` that the user runs.

## Open questions

- PDF text extraction for `read_file`: a small Rust crate, or skip PDFs at first?
- Should outputs live per chat (`Agent/<chat title>/`) to keep the folder tidy?
- Allow the agent to write into a shared folder when the user ticks "Agent may save here"?
