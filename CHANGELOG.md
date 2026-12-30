# Changelog

All notable changes to Corral. The version number lives in `Cargo.toml`.

## 2.4.0

**Recycle Bin deletion & full right-click file handling, 4-thread priority icon loading, and folder portal protection.**

- **Right-click file handling & deletion.** Right-clicking one or more items in any Corral module (regular or portal)
  now offers **Open with…**, **Cut**, **Copy**, **Copy path(s)**, **Rename…** (safely preserving `.lnk`/`.url`/`.appref-ms`
  extensions), **Move to folder…**, **Copy to folder…**, **Move to Corral module ▸**, and **Delete (Recycle Bin)…**
  (recoverable, never bare-deleted). Right-clicking a module also offers **Paste** whenever files are on the
  clipboard.
- **Fast, reliable icon loading.** Upgraded `IconService` to a 4-thread STA worker pool with a priority queue
  (visible/hovered items jump to the front; rolled-up modules preload in the background), coalesced `WM_APP_ICON`
  wakeups, and targeted redraws. Fixed `WM_DEVICECHANGE` so routine device broadcasts no longer wipe cached icons
  (only `DBT_DEVICEARRIVAL` retries previously failed items), improved `.url` icon loading, rejected all-zero
  bitmaps, and added dual-background alpha recovery for legacy masked icons.
- **Portal folder protection & auto-retargeting.** **Organize desktop** and `corral-cli auto-sort` now skip desktop
  folders already mirrored by a portal module. If a portal folder is explicitly moved into Corral or back to the
  desktop, matching portal modules automatically retarget to follow it. Missing portal folders now show
  `"Folder not found — right-click to change folder"` instead of `"This folder is empty"`.
- **Tests:** 74 unit & integration tests.

## 2.3.0

**"Fences" are now "Corral modules".**

- **New name everywhere you can see it.** Menus, dialogs, the tray, the CLI help and messages, and the README and guides now say *Corral module* instead of *fence*, and the default title for a new one is "New Corral module". The Stardock Fences comparison was removed from the README.
- **Nothing breaks.** Your saved layout and settings are read exactly as before (the `Fences` and `DoubleClickAction` entries in config.json keep their names), and `corral-cli` keeps its commands and JSON field names, so existing scripts and agents keep working. Only the placeholder in usage text changed, from `<fence>` to `<module>`. Existing modules keep whatever titles you gave them.

## 2.2.2

**Bug fix: Refresh icons clears out entries whose file is gone.**

- **Refresh icons now syncs with Corral's folders.** If a file, folder or shortcut that Corral stores (in its Files or Links folder) is moved or deleted outside Corral, for example cut and pasted elsewhere in Explorer, **Refresh icons** (fence menu or tray) now removes its leftover entry instead of leaving a ghost icon that cannot be opened or deleted. Items that only point to somewhere else are never removed.

## 2.2.1

**Bug fix: fences no longer swap with your desktop icons.**

- **Hide / show fences leaves the real icons alone.** Previously, with "Hide desktop icons" on, showing the fences hid your desktop icons (and hiding them brought the icons back), so you could not drag icons into a fence. Showing or hiding fences now never changes icon visibility. Shift + double-click and the icons-only and both modes work as before, and the icons toggle always saves the setting.

## 2.2.0

**Monitor memory, per-fence styling, marquee box selection, `corral-cli` for agent auto-sorting, and reliability fixes.**

- **Monitor-aware fence positioning.** Fences now remember their physical monitor (hardware PnP device ID) and
  work-area-relative position (`MonitorId`, `MonitorName`, `MonitorX`, `MonitorY`). When a display sleeps or
  disconnects, its fences park temporarily on the primary monitor without overwriting their saved home position
  and automatically move back when the display reconnects—even if its virtual origin changed or went negative.
  New fences spawn on the monitor under the cursor.
- **Per-fence background & color menus.** Each fence's right-click menu now has its own **Background** (Blur
  mode + Opacity), **Color**, and **Title bar color** submenus with Default fallbacks to the app-wide settings.
- **Mouse marquee / box selection.** Click and drag on empty space inside a fence body to draw a translucent
  selection box and select groups of items (supports Shift-add, Ctrl-toggle, reverse dragging, and auto-scroll).
- **`corral-cli` + live GUI reload.** New standalone `corral-cli.exe` bundled alongside `Corral.exe` with
  `--json` output on every command (`status`, `monitors`, `desktop`, `list`, `show`, `create`, `update`, `delete`,
  `add`, `remove`, `move-item`, `sort`, `auto-sort`, `apply-plan`, `arrange`, `reload`, `quit`). Changes trigger a
  live reload in the running Corral GUI via the `Corral.Reload` event—no restart needed.
- **Rolled-up fence interaction fixes.** Fixed rolled-up fences getting stuck peeking open or becoming hard to
  interact with: suppresses immediate re-peek until the cursor leaves, checks `WindowFromPoint` with a
  self-rearming unpeek watchdog, disables resize grips while rolled up, raises active/peeking fences above
  overlapping sibling fences (still below normal windows), peeks open during OLE drag-over, handles
  `WM_CANCELMODE`, never disables a fence window during rename, and retries `UpdateLayeredWindow` on error.
- **Drag-and-drop safety fixes.** Prevents dropped shortcuts from being lost or orphaned: never reports
  `DROPEFFECT_MOVE` back to external drag sources, saves `config.json` immediately after intake/removal/transfer,
  skips re-adopting `Files/` items into `Links/`, and selects and scrolls newly dropped items into view.
- **Shortcut icon fixes.** Resolves UWP / Microsoft Store `.lnk` icons via `shell:AppsFolder\<AUMID>`, falls back
  to the target when a `.lnk` has a broken `IconLocation`, reads `.url` `IconFile`/`IconIndex` directly when
  present, adds multi-stage shell icon fallbacks and premultiplied-alpha normalization, stops permanently caching
  icon failures, refreshes icons on `WM_DEVICECHANGE`, and adds **Refresh icons** to fence and tray menus.
- **Tests:** 69 unit & integration tests (covering monitor unplug/reconnect, marquee geometry, per-fence
  appearance, shortcut icons, and full `corral-cli` workflows).

## 2.1.0

**Files dragged in from the desktop are moved into Corral, and can be moved back out.**

- **Move in.** Dragging something off the desktop (your own or the shared desktop) into a fence now *moves* it
  into Corral's own folder, `%LOCALAPPDATA%\Corral\Files`, so the desktop ends up clean. On the same drive this
  is an instant rename; across drives Corral copies and sends the original to the Recycle Bin. Hold Ctrl to copy
  instead and leave the original where it is. Files and folders work, not only shortcuts. If a move is not
  possible (file in use, shared-desktop item without administrator rights) the old behavior applies and the
  original stays put.
- **Move out.** Files Corral holds can be dragged out onto the desktop, into an Explorer folder or onto the
  Recycle Bin and are *moved* there; dragging to another fence just reassigns them. New item-menu command
  **Move back to desktop**, and **Remove this fence** puts its files back on the desktop. A file that cannot be
  put back stays safe in the folder and Corral says where it is.
- **Organize desktop** now moves the desktop's contents into the store as well (the confirmation says so).
- Things dragged in from anywhere *other* than the desktop behave as before: shortcuts are copied, other files
  and folders are only pointed at and never moved.
- New tray command **Open folder of moved files**; the folder can be changed with `FilesFolder` in `config.json`.
- The uninstaller now tells you that moved files are kept.
- Tests: 9 new unit tests (53 in all) and `tools\files-test.ps1`, a live test with real Explorer drags.

## 2.0.0

**A complete rewrite in Rust.** Corral 2.0 does everything the .NET 1.x series did, with the same look, the same
menus and the same settings and shortcut store, so it installs straight over 1.x and keeps your fences.

What changes for you:
- **Tiny and self-contained.** One native executable of about half a megabyte, and an installer of about 2 MB.
  The .NET Desktop Runtime is no longer required.
- **Same behavior.** Fences with acrylic blur and per-fence colors, drag and drop in and out (OLE, copy/link only),
  shortcuts copied into Corral's own store, folder portals that follow their folder live, snapping, roll-up with
  peek, scrolling, rename, icon sizes, Organize desktop, hiding the desktop icons, the desktop double-click and
  Shift + double-click gestures, tray menu, start with Windows.
- **Blur choice (new).** Tray menu -> Background has a *Blur behind the icons* setting: None (clear glass), Soft blur
  or Frosted (acrylic, the previous look and still the default). The tint-strength presets are unchanged. Stored as
  `Blur` in `config.json`; older files and the .NET version are unaffected.
- **Compatible.** Reads and writes the same `%APPDATA%\Corral\config.json` (including upgrading the old
  double-click booleans) and `Links` folder, and uses the same single-instance and `--quit` handshake, so the
  installer closes a running 1.x cleanly.

What changes for developers:
- Native Win32 through the `windows` crate. Each fence is a layered, no-activate, bottom-of-z-order window drawn
  with Direct2D and DirectWrite and shown with `UpdateLayeredWindow`; see the developer guide for why that
  combination (it was chosen by experiment, not assumption).
- Pure logic (grid and hit-testing, snapping, resizing, reordering, the organize plan, the fence/icon visibility
  state machine, settings migration, the shortcut store) is separate from the Windows code and has 43 unit tests.
- Live test scripts drive the real desktop with synthetic input: the 18-step desktop gesture test, a 17-check
  interaction test (roll-up, move, resize, menu, rename, drag and drop between fences), a portal test, and the
  shortcut-copy end-to-end test.
