# Corral Developer Guide (Rust)

For people who want to build, understand, change or release Corral. If you just want to use it, read the
[User guide](USER-GUIDE.md).

Corral 2.0 is a rewrite in Rust of the earlier .NET/WPF version. It is a native Win32 application using the
[`windows`](https://crates.io/crates/windows) crate directly: no GUI framework.

Contents

1. [Build, run, test, release](#1-build-run-test-release)
2. [Source map](#2-source-map)
3. [Architecture](#3-architecture)
4. [How the tricky parts work](#4-how-the-tricky-parts-work)
5. [Configuration file reference](#5-configuration-file-reference)
6. [Compatibility with the .NET version](#6-compatibility-with-the-net-version)
7. [Testing](#7-testing)
8. [Installer and releases](#8-installer-and-releases)
9. [Gotchas and lessons learned](#9-gotchas-and-lessons-learned)
10. [Known limits and ideas](#10-known-limits-and-ideas)

---

## 1. Build, run, test, release

**You need:** a Rust toolchain (stable, MSVC target `x86_64-pc-windows-msvc`), the Visual Studio Build Tools
(C++ workload) with a Windows 10/11 SDK (the build compiles a resource file with `rc.exe`), and, only for the
installer, [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`).

```
cargo build                    # debug build -> target\debug\corral.exe
cargo run -- --config C:\temp\test.json    # run against a throwaway settings file
cargo test                     # 43 unit tests, no desktop needed
cargo build --release          # ~0.5 MB exe; LTO, size-optimised, panic=abort, stripped
pwsh installer\build.ps1       # release build + installer\Output\Corral-Setup-<version>.exe
```

Dependencies are deliberately few: `windows` (the Win32 bindings, with an explicit feature list in `Cargo.toml`),
`windows-core` and `windows-numerics` (needed directly by the `#[implement]` macro and by Direct2D points),
`serde` + `serde_json` (settings), and `embed-resource` (build only, embeds the icon/version/manifest).

> Only one Corral can run per Windows session (a named mutex). Close the installed copy (tray -> Exit, or
> `Corral.exe --quit`) before running a debug build, or the new one starts and immediately exits.

The `.exe` is named `corral.exe` by Cargo; the installer installs it as `Corral.exe` (the name the .NET build
used) so upgrades replace it in place.

---

## 2. Source map

| File | Responsibility |
|---|---|
| `main.rs` | Entry point. Command line (`--config`, `--quit`), the single-instance mutex, the quit event and its listener thread, OLE initialisation, the panic hook that restores the desktop icons, the message loop. |
| `app.rs` | `App`: every `Fence`, the `AppConfig`, saving (debounced), creating/removing Corral modules, moving items between Corral modules, snapping, keeping Corral modules on screen, *Organize desktop*, and the Corral module/icon visibility rules (using `DesktopModel`). Held in a thread-local; reach it with `app()`. |
| `fence.rs` | `Fence`: one Corral module window. Window class and procedure, drawing (`paint`), mouse input, move/resize/roll-up/peek, scrolling, selection, the item and Corral module context menus, portal watching. |
| `render.rs` | Direct2D + DirectWrite (`Gfx`, `Painter`), the `Surface` (32-bit DIB), and `present` (`UpdateLayeredWindow`). |
| `icons.rs` | `IconService`: shell icons/thumbnails loaded on a dedicated STA thread, cached by (path, pixel size). |
| `dnd.rs` | OLE drag and drop: `IDropTarget` for Corral modules, `IDropSource` and a shell data object for dragging out. |
| `desktop.rs` | The real desktop: showing/hiding the icon list, the low-level mouse hook, UI Automation "is that an icon?" test. |
| `tray.rs` | The hidden message window (tray icon, save timer, messages posted from other threads) and the tray menu. |
| `layout.rs` | **Pure** geometry and list logic: item grid, hit-testing, drop index, zones, drag/resize maths, snapping, reordering, desktop categories and the organize plan. |
| `desktop_model.rs` | **Pure** state machine for which of {Corral modules, real icons} are visible. |
| `config.rs` | Settings model (`AppConfig`, `FenceData`), `ConfigStore` (load/save, upgrade, `.bad` backup), the log. |
| `link_store.rs` | Corral's private copies of shortcut files, recycling, shortcut-target resolution. |
| `shell.rs` | Display names, opening items, properties, folder and colour pickers, the Run registry key, special folders, monitor work areas, DPI. |
| `menu.rs` | Popup-menu builder (with colour swatches). |
| `dialogs.rs` | The rename prompt (a small modal window of native controls). |
| `native.rs` | The acrylic backdrop (an undocumented user32 export, loaded dynamically). |
| `util.rs` | Wide strings, `Rect`, mouse-parameter helpers, colour parsing. |
| `resources/` | `corral.ico`, `app.manifest` (per-monitor-v2 DPI, common controls 6), `corral.rc`. |
| `examples/spike.rs` | The rendering experiment, kept as documentation (see 4.1). |

---

## 3. Architecture

```
                       main.rs  (mutex, quit event, OLE, message loop)
                                   |
        +--------------------------+---------------------------+
        |                          |                           |
     tray.rs                    app.rs  <--- thread-local ---  desktop.rs
 (message window,            (App: modules, config,           (mouse hook,
  tray icon + menu)           links, gfx, icons,               UI Automation,
        |                     DesktopModel)                    icon-list show/hide)
        |                          |
        |            +-------------+--------------+
        |            |                            |
        |        fence.rs  x N              icons.rs (STA thread)
        |     (one window each)             render.rs (Direct2D/DirectWrite)
        |            |                      dnd.rs (OLE)
        +----> layout.rs / desktop_model.rs / config.rs / link_store.rs   (pure logic, unit-tested)
```

**One UI thread.** Everything that touches windows runs on the main thread. Other threads exist only to avoid
blocking it, and talk back by posting a window message to the hidden message window:

| Thread | Why | Reports back with |
|---|---|---|
| Icon loader (STA) | shell COM calls can be slow | `WM_APP_ICON` |
| Quit listener | waits on the named `Corral.Quit` event | `WM_APP_QUIT` |
| Desktop double-click check (short-lived) | UI Automation call is too slow for a hook callback | `WM_APP_DESKTOP_CLICK` |
| Portal watcher (one per portal) | `FindFirstChangeNotification` blocks | `WM_APP_PORTAL` to the Corral module |

**Shared state.** `App` lives in a thread-local (`app::app()`), and holds its parts in `RefCell`/`Cell`. Each
`Fence` owns its `FenceData` and UI state the same way and is reached from its window through the window's
`GWLP_USERDATA` (an `Rc<module>` leaked at creation and released at `WM_NCDESTROY`).

> **The one rule that keeps this safe:** never hold a `RefCell` borrow across a call that can re-enter the
> program (any Win32 call that sends messages: `SetWindowPos`, `DestroyWindow`, `DoDragDrop`, `TrackPopupMenu`,
> `MessageBox`...). Copy what you need out, drop the borrow, then call. Re-entrancy while a borrow is held would
> panic at runtime, so every handler is written as "short borrow, then act".

**State ownership.** The windows are authoritative for what is on screen; `FenceData` is plain data.
`Fence::capture_bounds` copies the window position into the data just before saving, and `App::save_now`
rebuilds `config.fences` from the live Corral modules and writes the file atomically.

---

## 4. How the tricky parts work

### 4.1 Rendering: why a layered window

A Corral module needs: per-pixel alpha (translucent highlights, icons with soft edges, antialiased text), the Windows
**acrylic** blur behind it, correct mouse input everywhere, and no taking focus. `examples/spike.rs` tried the two
plausible Win32 techniques side by side and captured the *real screen* (not `PrintWindow`, which lied):

| Technique | Real-screen result |
|---|---|
| Normal window + `DwmExtendFrameIntoClientArea` + `BeginBufferedPaint` (32-bit DIB) | **Broken.** No acrylic at all (the app behind showed through sharp), most of the drawing missing, and fully transparent areas were click-through. |
| `WS_EX_LAYERED` + `UpdateLayeredWindow(ULW_ALPHA)` of a 32-bit premultiplied DIB | **Works.** Acrylic blur and tint, rounded corners, correct alpha for everything, text and shadows. Clicks work provided no pixel is fully transparent. |

So each Corral module is a layered window. Per frame (`Fence::render`):

1. Make sure the Corral module's `Surface` (a top-down 32-bit DIB in a memory DC) matches the window size.
2. `Gfx::begin` binds the single shared `ID2D1DCRenderTarget` (premultiplied BGRA, 96 dpi, grayscale text AA) to
   that DC and **clears to alpha 1/255, not 0**. A layered window treats alpha 0 as click-through, so the whole
   surface carries an invisible-but-nonzero alpha; the acrylic underneath is unaffected.
3. `Fence::paint` draws the frame, title strip, visible items (only those in `ListLayout::visible_range`), the
   empty-state hint and the scroll thumb through `Painter`.
4. `present` calls `UpdateLayeredWindow` with the surface, position and size, which also moves/resizes the window.

Icons arrive as premultiplied BGRA and become `ID2D1Bitmap`s lazily on the shared render target, cached in the
`IconImage`. If Direct2D reports `D2DERR_RECREATE_TARGET` the target is rebuilt and a generation counter makes
stale bitmaps recreate themselves.

Labels use DirectWrite: wrapped, centred, at most two lines (`Painter::fit_lines` shortens with an ellipsis by
binary search), drawn twice (black offset by a pixel, then white) for the shadow.

### 4.2 The acrylic backdrop

`native::apply_glass`: `DwmSetWindowAttribute` for rounded corners (33) and no DWM border (34),
`DwmExtendFrameIntoClientArea(-1)`, and `SetWindowCompositionAttribute` with `ACCENT_ENABLE_ACRYLICBLURBEHIND`.
The last is an undocumented user32 export, so it is loaded with `GetProcAddress` and the function degrades to a
no-op if it is missing. Its gradient colour is `0xAABBGGRR`: the tint plus an alpha from the *Background* setting.

### 4.3 Desktop-layer behavior

A Corral module is a top-level `WS_POPUP` window with `WS_EX_TOOLWINDOW` (no Alt-Tab entry) and `WS_EX_NOACTIVATE`.
`WM_MOUSEACTIVATE` returns `MA_NOACTIVATE`, and `WM_WINDOWPOSCHANGING` rewrites any z-order change to
`HWND_BOTTOM`, so nothing (including `ShowWindow`) can raise a Corral module above normal windows. Corral modules are not
children of the desktop (that is fragile across Windows builds); the cost is that a maximized window covers them.

Being never-active, a Corral module never gets keyboard focus, which is why renaming uses a separate dialog.

### 4.4 Coordinates and DPI

The manifest declares per-monitor-v2 DPI awareness, so the process always works in **physical pixels**.
Saved geometry (`X`, `Y`, `Width`, `Height`) is physical pixels on the virtual desktop. Sizes written in
"design units" (title height 26, cell width `icon + 38`...) are multiplied by `scale = dpi / 96` through
`layout::px`. `WM_DPICHANGED` applies the suggested rectangle and reloads the icons at the new pixel size.

### 4.5 Mouse input, moving and resizing

There are no child controls: `fence.rs` hit-tests itself using the pure functions in `layout.rs`
(`zone_at`, `ListLayout::hit_item`, `drop_index`).

- **Move/resize.** Mouse-down on the title or an edge/corner grip captures the mouse and records the cursor
  (`GetCursorPos`) and the window rectangle. Each mouse move computes `layout::apply_drag` (clamped to minimum
  sizes), optionally `layout::snap` (screen edges and neighbours, 10px threshold and 8px gap, scaled), and calls
  `set_rect`. Grips are 5px on the sides and bottom, 3px on top, 10px at corners.
- **Roll-up and peek.** `FenceData.height` is always the *expanded* height; rolling up only changes the window
  height. Peek is a transient flag set on mouse-move over a rolled-up Corral module and cleared by a 350 ms timer after
  `WM_MOUSELEAVE` (unless the cursor is back, a menu is open or an item drag is running). `capture_bounds` does
  not overwrite the height while rolled up or peeking.
- **Selection.** Click selects, Ctrl toggles, Shift selects a range from the anchor. A plain press on an
  already-selected item keeps the selection (so you can drag several) and collapses it on mouse-up if no drag
  happened.
- **Double-click vs drag.** `CS_DBLCLKS` means a second press within the system double-click time arrives as
  `WM_LBUTTONDBLCLK` (open the item / toggle roll-up), not as a press that could start a drag. That is standard
  Windows behavior; it matters when scripting input (section 7).

### 4.6 Items, icons and thumbnails

`FenceData.items` is a list of paths. `Fence::reload_items` builds `ItemView`s (display name from
`SHGetFileInfoW`, so "hide file extensions" is respected). `IconService` loads icons on one background STA thread
(`IShellItemImageFactory::GetImage`, `SIIGBF_ICONONLY` except for picture/video extensions, which allow real
thumbnails), reads the `HBITMAP` into top-down BGRA with `GetDIBits`, treats an all-zero-alpha result as opaque,
and posts `WM_APP_ICON`. `IconService::stop` (called when the app is dropped) ends and joins that thread so the
process never exits mid-shell-call (this fixed a nondeterministic exit code, see section 9).

**Desktop items are moved in.** `file_store.rs` (`FileStore`) owns `%LOCALAPPDATA%\Corral\Files` (override:
`FilesFolder` in the config; with `--config` it defaults to `Files` beside that config so tests never share it).
`App::take(source, existing, Intake)` decides what a Corral module keeps for something that arrives: a path already in
either store is kept; a direct child of the user's or the shared desktop that no Corral module already holds
(`App::will_move_in`) is moved in (`Intake::Move`, a rename) or copied in (`Intake::Copy`, Ctrl held); on any error
it falls back to `LinkStore::adopt` below. `Intake::AsIs` (module-to-module transfers) skips all of it, so dragging
between Corral modules can never move files. A rename that crosses drives (`ERROR_NOT_SAME_DEVICE`) becomes
`copy_recursive` followed by the Recycle Bin for the original, never a bare delete; a failed copy removes the
partial result. Items leave the store through `App::release_if_unused` (called by "Remove from Corral module", "Move back to
desktop" and *Remove this Corral module*): a stored file is moved to the desktop under a free name (`give_back`), a
`Links` copy is recycled, a plain reference is left alone, and a file that cannot be put back stays in the Corral module
(or, for a removed Corral module, in the store) with a message saying where it is.

**Shortcuts are copied.** Everything that is *not* moved in (a drop from outside the desktop, the one-time
upgrade `App::adopt_existing_shortcuts`, and the fallback above) goes through `LinkStore::adopt`. For a `.lnk`, `.url` or
`.appref-ms` it returns a private copy in `%APPDATA%\Corral\Links` (reusing an identical copy already in the
Corral module, numbering name clashes `Name (2).lnk`, clearing a read-only flag); for anything else, or if copying fails,
the original path. `FenceData.items` stores the copy, so deleting the original cannot break the Corral module. Items
leaving for good go to the Recycle Bin (`SHFileOperationW`, `FOF_ALLOWUNDO`) via `App::release_if_unused`;
`App::transfer_items` removes from the source with `discard = false` so copies move with their items. Note that
two separately created `.lnk` files are never byte-identical (Windows stamps each), so duplicate detection is by
content of the *same* file, not by name or target.

### 4.7 Drag and drop (OLE)

`dnd.rs` uses the `#[implement]` macro for `IDropTarget` and `IDropSource`.

- **In.** Each Corral module registers a drop target. A drag is accepted if the Corral module is not a portal and either a drag
  started in one of our Corral modules (`App.current_drag`, kind `Internal`) or the data object has `CF_HDROP`, which is
  classified `Desktop` (at least one path will be moved in) or `Other`. The effect *shown* while dragging is
  Move (internal and desktop items; Copy with Ctrl) or Link; on drop it is always `DROPEFFECT_MOVE` for internal
  drags and `DROPEFFECT_LINK` for outside files, because **Corral does the moving itself**: reporting Move for a
  file we already moved would let the source delete it again, and Link gives it nothing to do. On drop, the insertion index comes from `ListLayout::drop_index` (left half of an item
  inserts before it, right half after, empty space appends). Same-module drops reorder (`layout::move_within`),
  cross-module drops transfer, outside files are added.
- **Out.** After the drag threshold, the selected paths become the shell's own data object
  (`SHParseDisplayName` -> `SHCreateShellItemArrayFromIDLists` -> `BindToHandler(BHID_DataObject)`), so Explorer
  and other apps understand it. `DoDragDrop` is offered `Move | Copy | Link` only when every dragged path is in the
  file store, otherwise **`Copy | Link` only**, so a stray drop can never move the user's own files. Afterwards
  `Fence::forget_moved_away` drops any stored file that no longer exists (Explorer moved it to the desktop or the
  Recycle Bin); we never delete anything ourselves, even when a target reports Move, so a target that merely
  copied leaves a harmless duplicate rather than losing data.

### 4.8 The desktop: hiding icons and detecting double-clicks

The desktop icons are a `SysListView32` inside `SHELLDLL_DefView`, a child of `Progman` (or, after the
wallpaper-slideshow reshuffle, of a `WorkerW`). `desktop.rs` finds it and uses `ShowWindow(SW_HIDE/SW_SHOW)`.

Which of {Corral modules, icons} are visible is the pure `DesktopModel` (`desktop_model.rs`):

```
icons hidden = fences_visible ? config.hide_desktop_icons : clean_desktop
```

`clean_desktop` only matters while the Corral modules are hidden. `toggle_icons_only` flips the saved setting when the
Corral modules are showing (so it persists, like the tray checkbox) and the temporary `clean_desktop` when they are not.
`on_double_click(shift, mode)` implements the modes (`Off`, `Fences`, `Icons`, `Both`); Shift always means icons
only. `App` applies the result with `show_fences` and `apply_desktop_icons`, and `shutdown` always shows the icons.

Detection is a `WH_MOUSE_LL` hook installed on the UI thread. For `WM_LBUTTONDOWN` it checks, cheaply, that the
point is over bare desktop (`WindowFromPoint` + class name), compares with the previous desktop click
(double-click time and half the double-click rectangle), and, on a double-click, **reads Shift immediately**
(`GetAsyncKeyState`, while it still reflects this click) and spawns a thread that asks UI Automation what is under
the point (`ElementFromPoint`): a `ListItem` is an icon. Any failure counts as "an icon", so it fails safe. The
result is posted to the message window.

### 4.9 Single instance, `--quit`, shutdown

`CreateMutexW("Corral.SingleInstance")` and `CreateEventW("Corral.Quit")` use the **same names as the .NET build**.
A second launch exits; with `--quit` it first signals the event. A listener thread turns the event into
`WM_APP_QUIT`, which runs `tray::quit` -> `App::shutdown` (save, restore the icons, remove the tray icon) ->
`DestroyWindow`. This is what lets the installer close either build, and lets a script quit it.

### 4.10 Persistence

`ConfigStore::save` writes `config.json.tmp` then renames, so a crash cannot leave a half-written file;
`load` copies an unreadable file to `config.json.bad` and starts from defaults, accepts a UTF-8 BOM, and runs
`AppConfig::normalize` to convert the legacy double-click booleans. Saves are debounced (500 ms timer on the
message window) and forced at shutdown. `App::keep_on_screen` (at start and on `WM_DISPLAYCHANGE`) moves any
Corral module that is on no monitor back onto the primary one.

### 4.11 Menus and dialogs

`menu::Menu` wraps `CreatePopupMenu`, with colour-swatch items (a 32-bit DIB per swatch, freed with the menu).
Menus are owned by the **hidden message window**, which is a normal top-level window: owning one by a
no-activate Corral module makes the menu fail to dismiss when you click elsewhere. `dialogs::input_dialog` is a modal
window made of native controls with its own message loop (using `IsDialogMessageW`), and deliberately never calls
`PostQuitMessage` unless it receives a real `WM_QUIT`.

---

## 5. Configuration file reference

Location: `%APPDATA%\Corral\config.json` (or the path given by `--config`). UTF-8 JSON, indented. Unknown properties
are ignored; missing ones take the defaults below. The shape is identical to the .NET version's.

### Top level (`AppConfig`)

| Property | Type | Default | Meaning |
|---|---|---|---|
| `Locked` | bool | `false` | Block moving and resizing Corral modules |
| `HideDesktopIcons` | bool | `false` | Hide the real desktop icons while Corral modules are visible |
| `SnapToEdges` | bool | `true` | Snap to work-area edges and other Corral modules |
| `PeekOnHover` | bool | `true` | Rolled-up Corral modules open while hovered |
| `DoubleClickAction` | string | `"Fences"` | What a plain double-click on empty desktop does: `"Off"`, `"Fences"`, `"Icons"` or `"Both"`. Shift + double-click always toggles the icons only, unless this is `"Off"` |
| `Blur` | string | `"Frosted"` | `"Off"` (the Corral module paints its own tint, no system backdrop), `"Soft"` (`ACCENT_ENABLE_BLURBEHIND`) or `"Frosted"` (acrylic). The blur radius is fixed by Windows |
| `FilesFolder` | string or absent | absent | Where files moved into Corral modules are kept. Default `%LOCALAPPDATA%\Corral\Files` (machine-local on purpose: a roaming profile should not carry big files) |
| `Opacity` | int 0-100 | `55` | Tint strength over the blur (menu presets: 25, 40, 55, 75, 95) |
| `Tint` | string `#RRGGBB` | `#12141A` | Default Corral module colour |
| `Fences` | array | `[]` | The Corral modules, in creation order |

Files from 1.0/1.1 used two booleans, `DoubleClickDesktop` and `DoubleClickHidesIcons`. They are still **read** and
converted on load by `AppConfig::normalize` (`DoubleClickDesktop: false` becomes `Off`, otherwise
`DoubleClickHidesIcons: true` becomes `Both`, otherwise `Fences`) and are never written back. An unknown mode name
makes the whole file unreadable: it is copied to `config.json.bad` and defaults are used.

### Each Corral module (`FenceData`)

| Property | Type | Default | Meaning |
|---|---|---|---|
| `Id` | string | new GUID | Unique id (32 hex digits; not currently used for lookups) |
| `Title` | string | `New Corral module` | Title bar text |
| `X`, `Y` | int | 0 | Top-left, **physical pixels**, virtual-desktop coordinates |
| `Width`, `Height` | int | 320, 240 | **Physical pixels**. `Height` is the *expanded* height |
| `RolledUp` | bool | `false` | Collapsed to the title bar |
| `IconSize` | int | `48` | 32, 48 or 64 |
| `Tint` | string or null | `null` | Per-module colour; `null` uses the top-level `Tint` |
| `PortalPath` | string or null | `null` | If set, the Corral module mirrors this folder and `Items` is ignored |
| `Items` | string[] | `[]` | Full paths of the items in display order. Shortcuts point into `Links\`; files and folders point at their real location |

Edit the file only while Corral is not running (it rewrites the file on changes and on exit).

### Other state

| What | Where |
|---|---|
| Shortcut copies | `Links\` next to `config.json`; `config.json` points into it, so back them up together |
| Moved files | `%LOCALAPPDATA%\Corral\Files\` (see `FilesFolder`). The only copy of those files: not touched by the uninstaller |
| Log | `corral.log` next to `config.json`: failed saves, icon and drag failures, panics |
| Start with Windows | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Corral` = the quoted exe path |

---

## 6. Compatibility with the .NET version

Nothing in the data formats or process protocol changed, so either build can replace the other:

| What | Shared |
|---|---|
| `%APPDATA%\Corral\config.json` | Same PascalCase keys, string enum `DoubleClickAction`, defaults, legacy-key upgrade. serde is configured to match (`rename_all = "PascalCase"`, `Option` for nulls). |
| `%APPDATA%\Corral\Links\` | Same shortcut store. |
| `Files\` store | New in 2.1 (`FilesFolder`). A 1.x build ignores the key and treats those items as ordinary references, so nothing breaks, but it will not know to move them back. |
| Named mutex `Corral.SingleInstance`, event `Corral.Quit`, `--quit`, `--config` | Identical, so each build can close the other. |
| Inno Setup `AppId` and `Corral.exe` name | Identical, so installing 2.0 upgrades a 1.x install in place. |
| Run key value `Corral` | Same. |

Geometry is physical pixels in both. A file written by 2.0 is readable by 1.x (unknown keys are ignored).

---

## 7. Testing

### 6.1 Unit tests: `cargo test` (53)

Pure logic is kept out of the Windows code precisely so it can be tested without a desktop:

| Module | What is checked |
|---|---|
| `config` | upgrading the old double-click booleans, new setting wins, a real 1.1 file, readable names and no legacy keys on save, every mode round-trips, unknown value -> `.bad` + defaults, UTF-8 BOM, unique ids |
| `file_store` | what counts as a desktop item (direct children of both desktops only) and as stored, move takes the file off the desktop, folders keep their contents, Ctrl-copy leaves the original, name clashes numbered, give-back under a free name and never overwriting, refusing non-stored items, cross-drive copy recycles the original, a failed copy leaves nothing |
| `link_store` | copy survives deleting the original, files/folders not copied, missing shortcut kept, stored paths unchanged, same file reused, name collisions numbered, read-only originals, `.url`, look-alike/`..` paths not "stored", discard only touches the store, copy failure falls back, target resolution |
| `layout` | grid size and wrapping, hit-testing, drop index, scrolling and thumb, DPI scaling, zones, resize minimums, snapping (edges, neighbours with gap, DPI threshold), reordering, de-duplicating inserts, categories, organize plan |
| `desktop_model` | the exact gesture sequences for every mode (the same tables the live test uses), when the saved setting changes, clean-desktop clearing |
| `util` | wide strings, signed mouse coordinates, colours, rect maths |

### 6.2 Live scripts (`tools\`, PowerShell 7)

These drive the real app, mostly with synthetic mouse and key input, and verify from window rectangles, window
visibility and the saved config rather than by eye. All of them quit your running Corral first (gracefully,
retrying, because a copy that started a moment ago may not be listening yet) and start it again afterwards.

| Script | What it verifies | Side effects |
|---|---|---|
| `smoke.ps1 -Exe <exe> -OutDir <dir>` | Starts the app on a throwaway config (colored Corral modules, a rolled-up one, a portal) and saves a `PrintWindow` PNG per Corral module. | Briefly stops your Corral. |
| `interact-test.ps1 -Exe <exe> -WorkDir <dir>` | Roll-up/unroll, move, resize, the right-click menu opens/closes, the **keyboard rename flow**, and **dragging an item from one Corral module to another** (OLE). 17 checks. | Minimizes your windows, moves and clicks the mouse for about a minute. Keystrokes are sent only after the menu/dialog is confirmed on screen. |
| `desktop-toggle-test.ps1 -Exe <exe> -WorkDir <dir>` | The desktop double-click and Shift + double-click gestures in all four modes, checking the real icon list and Corral module windows after each of 18 steps. | Minimizes your windows, moves and clicks the mouse for about a minute. |
| `files-test.ps1 -Exe <exe> -WorkDir <dir>` | With real Explorer drags and throwaway `corral-livetest-*` files on your desktop: a file and a folder are moved into the Corral module (gone from the desktop, present in the store), Ctrl copies, moving between Corral modules leaves the store alone, dragging out onto the desktop moves the file back, and the item menu's "Move back to desktop" works; the saved config points at the store. | Minimizes your windows, uses the mouse for about a minute, briefly stops your Corral. Cleans up its desktop files. |
| `portal-test.ps1 -Exe <exe> -WorkDir <dir>` | A portal follows its folder live (add, delete) and Windows registered a tray icon. | Briefly stops your Corral. |
| `e2e-copy-test.ps1 -Exe <exe> -WorkDir <dir> [-RealConfig <file>]` | A shortcut in a Corral module is copied at startup and survives deleting the original and a restart; optional dry run of the upgrade on a *copy* of a real config. | Briefly stops your Corral. Never touches the real config. |
| `capture.ps1`, `screen-check.ps1` | Helpers: `PrintWindow` capture; photograph the real screen region and click-test a window. | None beyond running a program. |
| `make-icon.ps1` | Draws `resources\corral.ico` (nine sizes) in code. | Overwrites the icon in `-OutDir`. |

Tips for writing more: set DPI awareness at the top of any script that uses coordinates (a DPI-unaware host sees
scaled values and clips `PrintWindow`), derive click points from the primary screen size rather than hard-coding
them (the monitor setup can change), don't click a spot that was just clicked inside the double-click time unless
you mean a double-click, and never name a function `Move` (it shadows PowerShell's `Move-Item` alias).

---

## 8. Installer and releases

```
pwsh installer\build.ps1          # -> installer\Output\Corral-Setup-<version>.exe   (the real installer)
pwsh installer\build.ps1 -Test    # -> installer\Output\Corral-Setup-test.exe        (separate AppId/name/folder)
```

`build.ps1` reads the version from `Cargo.toml`, runs `cargo build --release`, and compiles `Corral.iss` with
`/DAppVersion=<version>` (and `/DTestBuild` for the test variant).

The version also appears in `resources\corral.rc` (the exe's file and product version); update it together with `Cargo.toml` when you bump the version.

The installer is per-user by default (no admin prompt; the wizard can switch to all users), 64-bit only, has an
optional "start when I sign in" task that writes the same Run value the app's own menu item writes, and closes a
running Corral with `Corral.exe --quit` (falling back to `taskkill /F` only if it is still running after ~5 s)
before replacing it. Uninstall removes the program, shortcuts and Run value, then asks whether to delete
`%APPDATA%\Corral` (default: keep). Silent switches: `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=... /TASKS=startup`.

**Never change the production `AppId`** in `Corral.iss`: it is how upgrades (including over the .NET build) and
uninstalls find the existing install. The `-Test` variant has its own ID, name (`Corral (test)`), folder and Run
value precisely so an installer test cannot disturb a real install.

Release checklist: bump `version` in `Cargo.toml` (and the matching `FILEVERSION`/`ProductVersion` in
`resources\corral.rc` and `app.manifest`), add a `CHANGELOG.md` entry, `cargo test`, run the live scripts, build the
installer, test it on a clean machine or with the `-Test` variant, publish `installer\Output\Corral-Setup-<version>.exe`.
The exe and installer are unsigned, so SmartScreen warns on first run; to sign, add a `SignTool=` to `Corral.iss`
and sign `target\release\corral.exe` first.

---

## 9. Gotchas and lessons learned

- **An un-imported constant in a `match` is a catch-all.** `WM_MOUSELEAVE` lives in `Win32::UI::Controls`, not
  `WindowsAndMessaging`. Not importing it made `WM_MOUSELEAVE => ...` a *binding pattern* that matched everything
  and silently swallowed every later arm (mouse wheel, right-click, timers). The compiler's
  "unreachable pattern" and "should have a snake case name" warnings were the only clue. **Treat those two warnings
  as errors** in message handlers.
- **`PrintWindow` can hide rendering bugs.** It looked right for the buffered-paint approach that was completely
  broken on the real screen (4.1). Verify visual work against `CopyFromScreen`.
- **`windows` 0.62 specifics:** the `#[implement]` macro needs `windows-core` as a *direct* dependency; Direct2D
  points are `windows_numerics::Vector2`; `STGM_READ` is in `System::Com`; `EM_*` edit messages are in
  `UI::Controls`; `BOOL`/`HRESULT` come from `windows::core`; `ITEMIDLIST` is in `UI::Shell::Common`.
- **Nondeterministic exit code.** After a clean shutdown the process sometimes reported exit code 2170 and
  sometimes 0, because the icon thread could still be inside a shell call when the process exited. Dropping
  `App` explicitly and joining that thread (`IconService::stop`) made it 0 every time (checked over repeated
  start/quit cycles).
- **Test-harness races.** A Corral that started a moment ago has not created its quit event yet, so a single
  `--quit` is ignored; scripts retry. A second instance started while the first is still exiting sees the mutex
  and quits; scripts wait for no Corral processes before starting one.
- **Double-click timing in tests.** A click followed within the double-click time by a press to start a drag is a
  double-click, which opens the item. (The first version of the interaction test launched Notepad this way.)
- **Raw strings.** A raw string containing `"#` (a JSON colour like `"#12141A"`) needs `r##"..."##`.
- **XML comments cannot contain `--`**, which broke a project file that quoted a command line (C# era, same trap
  in `.manifest` / `.rc` comments).

---

## 10. Known limits and ideas

**Limits**

- Corral modules are bottom-most top-level windows, not desktop children, so a maximized window covers them.
- Transparency strength is app-wide, not per Corral module.
- No multiple pages, search or keyboard navigation (Corral modules never take focus).
- The item context menu is a curated set, not the full Explorer menu with shell extensions.
- The acrylic API is undocumented; if a future Windows build removes it, Corral modules lose the blur but still work.
- Geometry is stored in physical pixels, so a different resolution or scale may need re-arranging.
- Hidden desktop icons cannot be restored if the process is force-killed; every normal exit path restores them.
- The exe and installer are unsigned.
- *Organize desktop*, the colour pickers and the folder picker use standard system dialogs and are covered by
  unit tests of their logic but not by a scripted live test.

**Ideas**

- Per-module transparency; pages or tabs; keyboard navigation via a "focus mode".
- A real shell context menu (`IContextMenu`) for items.
- Auto-organize rules for new desktop files.
- Per-monitor layouts that follow the display configuration.
- Dark-mode-aware menus and dialogs.
- Auto-update check.
