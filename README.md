# Corral

Corral is a desktop organizer for Windows in the spirit of Stardock Fences. It puts translucent, blurred
**fences** on your desktop that hold shortcuts, files and folders, so a cluttered desktop becomes a few
tidy, labelled boxes.

This is **Corral 2.0, a complete rewrite in Rust** of the earlier .NET/WPF version. It does everything 1.x does,
reads the same settings and shortcut store, and answers to the same `Corral.exe --quit`, so it can be installed
straight over a 1.x install. The difference you will notice: it is a single native executable of about half a
megabyte that needs no runtime installed.

It runs in the system tray. Drag something off your desktop into a fence and Corral **moves** it into its own
folder, so the desktop ends up clean; drag it back out onto the desktop, into Explorer or into another fence
whenever you like. Things you drag in from anywhere else stay where they are and the fence points to them.

## Documentation

| Read this | If you want to |
|---|---|
| [User guide](docs/USER-GUIDE.md) | Install and use Corral, every menu and setting, troubleshooting |
| [Developer guide](docs/DEVELOPER-GUIDE.md) | Build it, understand how it works, change it, ship a release |
| [Changelog](CHANGELOG.md) | See what is in each version |

## Quick start

**Install it.** Run `installer\Output\Corral-Setup-2.2.0.exe` (build it first if it is missing, see below). The installer includes both `Corral.exe` and `corral-cli.exe` (a JSON-capable CLI for scripts and AI agents to inspect, organize, and auto-sort fences live).

**Or run from source** (needs the Rust toolchain and the MSVC build tools / Windows SDK):

```
cargo run --release
```

**Build the installer** (needs [Inno Setup 6](https://jrsoftware.org/isinfo.php): `winget install JRSoftware.InnoSetup`):

```
pwsh installer\build.ps1
```

**Run the tests:**

```
cargo test
```

## First minute

1. Corral starts in the notification area (tray) and creates one empty fence. On Windows 11 new tray icons
   start behind the `^` arrow; drag the Corral icon out if you want it always visible.
2. Drag files, folders or shortcuts from Explorer or your desktop onto the fence.
3. Double-click an item to open it. Right-click for more. Drag the title bar to move the fence.
4. Right-click the tray icon, choose **Organize desktop into fences**, and Corral sorts everything on your
   desktop into Programs, Folders, Documents, Pictures & Media and Other fences for you.
5. Double-click an empty patch of desktop to hide all the fences; double-click again to bring them back.
   Hold **Shift** while you double-click to toggle just the real desktop icons instead.

## Project layout

```
Corral-rs/
  Cargo.toml, build.rs      the package, and the build step that embeds the icon, version and manifest
  resources/                corral.ico, app.manifest (per-monitor DPI), corral.rc
  src/
    main.rs                 entry point, single instance, --quit / --config
    app.rs                  all fences, settings, saving, desktop import, visibility rules
    fence.rs                one fence window: drawing, mouse input, drag/resize, roll-up, menus
    render.rs               Direct2D / DirectWrite drawing and the layered-window surface
    icons.rs                shell icons and thumbnails on a background thread
    dnd.rs                  OLE drag and drop (in and out)
    desktop.rs              desktop icon visibility, mouse hook, UI Automation
    tray.rs                 hidden message window, tray icon and menu
    layout.rs               pure geometry: grid, hit-testing, snapping, reordering, organize plan
    desktop_model.rs        pure rules for fence/icon visibility
    config.rs, link_store.rs   settings file and the shortcut store
    shell.rs, menu.rs, dialogs.rs, native.rs, util.rs   Windows helpers
  examples/spike.rs         the rendering experiment (see the developer guide)
  installer/                Inno Setup script, build and test scripts
  tools/                    developer helper scripts (screenshots, live desktop tests)
  docs/                     user guide and developer guide
```

## Safety, in one paragraph

Items dragged from the **desktop** into a fence are **moved** into `%LOCALAPPDATA%\Corral\Files` (an instant
rename on the same drive; hold Ctrl to copy instead), and moved back out when you drag them to the desktop,
Explorer or another fence, or choose "Move back to desktop". Nothing is deleted: a cross-drive move recycles the
original, and removing a fence puts its files back on the desktop. Shortcuts dragged in from anywhere else are
copied into `%APPDATA%\Corral\Links`, and other files and folders from elsewhere are only pointed at and never
moved. Desktop icons that Corral hides are always shown again when it exits. If they are
ever stuck hidden, right-click the desktop and choose View -> Show desktop icons.
