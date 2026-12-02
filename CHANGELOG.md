# Changelog

All notable changes to Corral. The version number lives in `Cargo.toml`.

## Unreleased

- **Blur choice.** Tray menu -> Background now has a *Blur behind the icons* setting: None (clear glass), Soft blur
  or Frosted (acrylic, the previous look and still the default). The tint-strength presets are unchanged. Stored as
  `Blur` in `config.json`; older files and the .NET version are unaffected.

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
