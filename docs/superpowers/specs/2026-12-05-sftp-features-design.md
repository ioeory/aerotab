# SFTP Workflow & File Browser Enhancement Design

**Date:** 2026-12-05  
**Scope:** AeroTab Files workspace, SFTP dock/modal (`SftpBrowser`, `SftpLocalPane`), Transfer Queue (`SftpTransferQueue`), Tauri desktop local commands, and SSH/SFTP backend helpers.

---

## 1. Goals

Implement six SFTP usability and parity features while keeping components modular:

1. **Full Local & Remote Context Menu Parity**: Match modern SFTP/XPipe expectations—external open/open-with, detected/custom external editor with auto-upload sync on save for remote files, copy/paste file clipboard, compress/extract archives, run scripts in terminal, and remote `chown`/`chgrp`/batch `chmod`.
2. **Configurable Double-Click Actions**: Default double-click on files to **transfer** (local → remote upload, remote → local download), with settings to change behavior (`transfer`, `openDefault`, `openEditor`, `builtinEdit`, `none`). Directories always navigate on double-click.
3. **Transfer History Timestamps**: Record and render creation/start/finish timestamps alongside duration and average speed.
4. **Interactive Queue Context Menu & Batch Control**: Add mouse multi-select (`Click`, `Ctrl/Cmd+Click`, `Shift+Click`) and right-click context menu on queue rows (Pause, Resume, Cancel, Retry/Continue, Remove, Copy Paths, Open Local Folder, Clear Finished).
5. **Contextual First Menu Item on Remote Files**: Remove blind built-in "Edit" as the first context-menu item for every remote file (including videos/binaries). Put `Download (Ctrl+D)` first, followed by external open/editor items, and show built-in text editor only as a secondary action for text/code files `<= 512 KiB`.
6. **Mouse Multi-Selection & Marquee Box**: Support left-drag rectangular marquee selection from non-name columns / empty table areas while keeping name+icon drag-to-transfer (upgraded to carry multi-file payloads) and multi-select batch context actions.

---

## 2. Backend Design (Rust / Tauri)

### 2.1 Local Desktop Commands (`src-tauri/src/bin/aerotab-app.rs`)
Add desktop-only Tauri commands (all validated against existing path/main-window guards):
- `local_open_path(path)`: Open file/dir with OS default application (`cmd /C start ""` / `xdg-open` / `open`).
- `local_open_with(path)`: Windows invokes `rundll32.exe shell32.dll,OpenAs_RunDLL <path>`; non-Windows falls back to OS chooser or error if unsupported.
- `local_detect_editors()`: Discover installed IDEs/editors (VS Code `code`, Trae `trae`, Cursor `cursor`, Windsurf `windsurf`, Zed `zed`, Notepad++ `notepad++`, Sublime `subl`) from `PATH` and standard OS install directories, returning `{ id, name, command }[]`.
- `local_launch_editor(command, path)`: Spawn the selected or custom editor binary with `path`.
- `local_compress(sources: Vec<String>, dest_archive: String, format: "tar.gz" | "zip")`: Compress one or more local files/dirs safely using native commands (`tar -czf` / Windows PowerShell `Compress-Archive` or `tar.exe -a -cf`).
- `local_extract(archive_path: String, dest_dir: String)`: Extract `.zip` / `.tar.gz` / `.tgz` / `.tar` into `dest_dir`.
- `local_copy_recursive(sources: Vec<String>, dest_dir: String)`: Copy local files and directories recursively (for Ctrl+C / Ctrl+V paste in local panes).

### 2.2 Remote SFTP Extensions (`src-tauri/src/ssh/sftp.rs`, `src-tauri/src/commands/sftp.rs`)
- **Isolated Exec Channel**: Add `Sftp::exec_command(&self, command: &str)` using `_owned_handle` (standalone SFTP) or storing an optional lightweight session/exec handle; fallback to SSH shell/profile handle lookup in `commands/sftp.rs` if `_owned_handle` is `None`. Never write commands to terminal PTY scrollback. Strictly quote every argument with POSIX single-quote escaping (`quote_posix_arg`).
- **New JSON-RPC Methods** (desktop + capability-checked in `web/rpc_policy.rs` if safe):
  - `sftp.chown`: `{ id, paths: Vec<String>, owner: String }` — supports usernames, `user:group`, or numeric UID via `chown` (or `setstat` fallback when numeric and exec unavailable).
  - `sftp.chgrp`: `{ id, paths: Vec<String>, group: String }` — supports group names or numeric GID.
  - `sftp.chmodBatch`: or allow `sftp.chmod` across multiple selected paths cleanly.
  - `sftp.compress`: `{ id, base_dir, names: Vec<String>, archive_name, format: "tar.gz" | "zip" }` — runs `tar -czf` or `zip -r` in `base_dir`.
  - `sftp.extract`: `{ id, archive_path, dest_dir }` — extracts `.tar.gz`/`.tgz`/`.tar`/`.zip`.
  - `sftp.copyPaths`: `{ id, sources: Vec<String>, dest_dir }` — runs `cp -a -- <sources> <dest_dir>` for fast same-host copy/paste.
- **External Remote Edit Watch & Auto-Sync** (`src-tauri/src/commands/sftp.rs` / `aerotab-app.rs`):
  - `sftp.openRemoteEdit`: `{ id, remote_path, editor_command, auto_sync }`:
    1. Downloads `remote_path` into `%TEMP%/aerotab-sftp-edit/<session_short>/<safe_name>` via `Sftp::download_to_local`.
    2. Launches OS default app / selected editor on the temp file.
    3. If `auto_sync` is true, spawns a cancellable Tokio watcher task stored under `AppState` (keyed by session + transfer edit ID, cleaned up on `sftp.close` or app exit) that polls modified time + length every 500ms with a 350ms debounce, then uploads back to `remote_path` via `Sftp::upload_from_local` and emits `"transfer:sftp-edit-synced"` `{ session_id, remote_path, status, message? }`.

---

## 3. Frontend Architecture Design (`apps/ui/src/`)

Keep additions split into focused modules rather than expanding monoliths:

1. **`apps/ui/src/lib/sftpSettings.svelte.ts`**
   - Reactive store backed by `settings.get` / `settings.set` (`key: 'sftp'`):
     - `localDoubleClick`: `'transfer' | 'openDefault' | 'openEditor' | 'none'` (default `'transfer'`)
     - `remoteDoubleClick`: `'transfer' | 'openDefault' | 'openEditor' | 'builtinEdit' | 'none'` (default `'transfer'`)
     - `preferredEditor`: `string` (`'auto'` or detected id or custom path)
     - `externalEditAutoSync`: `boolean` (default `true`)
   - Exposed in **Settings → SSH** (`SshSection.svelte`) under a dedicated SFTP Interaction section.

2. **`apps/ui/src/lib/sftpClipboard.svelte.ts`**
   - Shared reactive clipboard state across all SFTP panes (local and remote):
     `{ endpoint: 'local' | 'remote', sessionId?, profileId?, baseDir, items: { path, name, kind, size }[], copiedAt }`.
   - Helpers for `copySelection(...)` and `pasteInto(destEndpoint, onLocalRefresh, onRemoteRefresh, enqueueTransfer)`.

3. **`apps/ui/src/lib/sftpSelection.ts` + Marquee Overlay**
   - Pure helper `computeMarqueeSelection(...)` computing intersecting row indices and applying `replace` / `toggle` (`Ctrl`) / `range` (`Shift`) modes cleanly.
   - Multi-item drag payload helpers in `apps/ui/src/lib/sftpLocal.ts`:
     - Keep top-level fields for single-item backwards compatibility plus optional `items?: [...]`.
     - Parse helpers return normalized item arrays cleanly so dragging 5 selected items transfers all 5.
   - Gesture separation on both `SftpLocalPane.svelte` and `SftpBrowser.svelte`:
     - Name column button/span keeps `draggable="true"` for instant drag-to-transfer.
     - Mousedown+drag on non-name columns (`Modified`, `Attributes`, `Owner`, `Size`) or empty table body whitespace draws a CSS selection rectangle and updates selected rows live.

4. **`apps/ui/src/lib/sftpMenuBuilder.ts` + Context Menu Updates**
   - Shared file-type heuristics (`isTextEditableName(name, size)`, `isScriptLikeName(name)`, `isArchiveName(name)`).
   - Builds menus aligned with the user's reference screenshot for both single and multi-selected items:
     - Remote file #1 item: **Download (`Ctrl+D`)** (or `Open` for Dir).
     - Local file #1 item: **Upload** (when opposite remote target exists) + **Open with default application (`Enter`)**.
     - Editor / IDE items: `Open with...`, `Edit with <Detected/Custom Editor> (Ctrl+Enter)`, `Open in VS Code... >` (Open file / Open folder / Configure).
     - `Copy (Ctrl+C)`, `Copy location... >`, `Paste (Ctrl+V)`, `Compress... >` (`tar.gz`, `zip`), `Extract...` (when archive), `New... >`, `Run script... >`, `Rename (F2)` (single), `Chmod... >`, `Chown... >`, `Chgrp... >`, `Delete (Delete)`.

5. **`apps/ui/src/lib/transferQueue.ts` & `apps/ui/src/components/SftpTransferQueue.svelte`**
   - Add `createdAt: number`, `startedAt?: number`, `finishedAt?: number` to `TransferTask` (persisted/restored safely; legacy rows omit missing times rather than fabricating timestamps).
   - Format timestamps concisely in queue/history rows (`HH:MM:SS` same day, `MM-DD HH:MM:SS` older).
   - Add `Ctrl/Cmd+Click` toggle and `Shift+Click` range selection on queue rows.
   - Add `SftpContextMenu` on queue rows supporting single & multi-selected batch actions: Pause, Resume, Cancel, Retry/Resume-continue, Delete/Remove, Copy Source Path, Copy Destination Path, Reveal/Open Local Folder, Clear Finished.
   - Update i18n strings (`en` + `zh-CN`) for all new controls.

---

## 4. Verification Strategy

- **Rust Unit Tests**: POSIX shell quoting, `chown`/`chgrp`/`compress`/`extract`/`copy` argument builders, `sftp.rs` duplex transfer tests, `rpc_policy` allow/deny assertions.
- **UI Unit Tests (`node --test`)**: `sftpSelection` marquee/range logic, `sftpClipboard` copy/paste routing, `transferQueue` timestamps & batch transitions, `sftpSettings` defaults & persistence, `sftpFormatting` text/archive/script classification.
- **Full Checks**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --features desktop -- -D warnings`, targeted Rust tests, `cd apps/ui && npm run check && npm run build`, UI `node --test`, and Windows NSIS build if needed.
