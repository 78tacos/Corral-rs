# Corral User Guide

> Corral 2.0 is a complete rewrite in Rust. It looks and behaves like 1.x and reads the same settings,
> so everything below applies to both; the only visible difference is that it is much smaller and needs nothing
> else installed.

Corral keeps your desktop tidy with **fences**: translucent boxes on the desktop, each holding a group of
shortcuts, files or folders. This guide covers installing and using it. If you want to build or change
the program, see the [Developer guide](DEVELOPER-GUIDE.md).

Contents

1. [Install and start](#1-install-and-start)
2. [Fences at a glance](#2-fences-at-a-glance)
3. [Putting things in a fence](#3-putting-things-in-a-fence)
4. [Working with items](#4-working-with-items)
5. [Moving, resizing and rolling up fences](#5-moving-resizing-and-rolling-up-fences)
6. [Colors and transparency](#6-colors-and-transparency)
7. [Folder portals](#7-folder-portals)
8. [Organize my desktop automatically](#8-organize-my-desktop-automatically)
9. [Hiding the desktop icons and the double-click shortcut](#9-hiding-the-desktop-icons-and-the-double-click-shortcut)
10. [Menu reference](#10-menu-reference)
11. [Where Corral keeps things](#11-where-corral-keeps-things)
12. [Updating and uninstalling](#12-updating-and-uninstalling)
13. [Troubleshooting](#13-troubleshooting)
14. [Safety and privacy](#14-safety-and-privacy)

---

## 1. Install and start

**Requirements:** Windows 10 or 11 (64-bit). Nothing else needs to be installed: Corral is a single small
native program (about half a megabyte) with no runtime or framework to download.

1. Run `Corral-Setup-2.1.0.exe`.
2. Choose a folder (the default, `%LOCALAPPDATA%\Programs\Corral`, needs no administrator rights), then decide
   whether Corral should **start when you sign in to Windows**. This is on by default.
3. Click **Install**, and leave **Launch Corral now** ticked.

Because the installer is not code-signed, Windows SmartScreen may show "Windows protected your PC". Click
**More info**, then **Run anyway**.

### Finding Corral once it is running

Corral has no window and no taskbar button. It lives in the **notification area** next to the clock.
On Windows 11 new icons are tucked behind the `^` arrow. To keep it visible, drag the icon from the overflow
onto the taskbar, or switch it on under **Settings -> Personalization -> Taskbar -> Other system tray icons**.

The first time it runs, Corral creates one empty fence called "My Fence".

| On the tray icon | Does |
|---|---|
| Double-click | Hide or show all fences |
| Right-click | Opens the tray menu ([reference](#tray-menu)) |

---

## 2. Fences at a glance

```
 +--------------------------------+
 |           Programs             |   <- title bar: drag to move, double-click to roll up
 |                                |
 |  [icon]    [icon]    [icon]    |
 |  Notepad   Calc      Edge      |   <- items: double-click to open
 |                                |
 |  [icon]    [icon]              |
 |  Paint     Terminal            |
 +--------------------------------+
        ^ drag any edge or corner to resize
```

- A fence has a **title**, a size and position, a color, an icon size, and a list of items.
- Fences sit *behind* your normal windows, on the desktop layer, and never appear in Alt-Tab.
  A maximized window covers them, just as it covers the desktop. Use the double-click shortcut or
  Win+D to get to your desktop.
- Everything is remembered: positions, sizes, colors, titles and contents survive restarts.

---

## 3. Putting things in a fence

**Drag and drop** (the main way). Drag any file, folder or shortcut from Explorer, the desktop, or another
program onto a fence. A fence shows "Drop files, folders or shortcuts here" while it is empty.

- **Things from the desktop are moved in.** Anything you drag off your desktop (your own desktop or the shared
  one) is **moved** into Corral's own folder, `%LOCALAPPDATA%\Corral\Files`, and the fence uses it there. On the
  same drive that is an instant rename, so even a huge file or folder arrives immediately, and your desktop ends
  up clean. Hold **Ctrl** while dropping to *copy* it in instead and leave the original on the desktop. If the
  move is not possible (the file is open, or it is on the shared desktop and you are not an administrator),
  Corral falls back to the old behavior below and the original stays where it is. Across drives, Corral copies and
  then sends the original to the Recycle Bin, so nothing is ever lost.
- **Shortcuts from anywhere else are copied.** A shortcut (`.lnk`, `.url` or `.appref-ms`) dragged in from
  somewhere other than the desktop is copied into `%APPDATA%\Corral\Links` and the fence uses that copy, so
  deleting the original does not break the fence. The original is never moved or changed.
- **Other files and folders from elsewhere are referenced.** A file dragged in from, say, Downloads or
  Documents is not moved: the fence points at it where it lives. If you delete or move it, the fence entry goes
  blank, as it would for any shortcut to it.
- A desktop item that another fence already points at is not moved again (that would break the other fence); it
  is just added by reference.
- The same shortcut will not be added twice to one fence. (Two shortcuts that merely have the same name and
  target but were created separately count as different items.)
- You can drop several things at once.

**Position.** Drop onto the left half of an existing item to insert before it, or the right half to insert
after it. Drop on empty space to append.

**Automatically.** To sort your whole desktop into fences in one go, see
[section 8](#8-organize-my-desktop-automatically).

---

## 4. Working with items

| Action | Result |
|---|---|
| Double-click | Opens the item with its default program |
| Click | Selects it |
| Ctrl-click / Shift-click | Select several |
| Click empty space | Clears the selection |
| Drag within a fence | Reorders the selected items |
| Drag to another fence | Moves them there (they are removed from the first fence) |
| Drag onto the desktop, into an Explorer folder or onto the Recycle Bin | For files Corral moved in: **moves** the file there (Windows decides copy or move as usual, hold Shift to force a move, Ctrl to copy). For anything the fence only points at: copies or links, never moves |
| Hover | Shows the full path in a tooltip |

### Item right-click menu

| Command | Notes |
|---|---|
| **Open** | Opens every selected item |
| **Run as administrator** | One item at a time. Windows asks for confirmation (UAC). If you cancel, nothing happens |
| **Open file location** | Opens Explorer with the item highlighted. For a shortcut this is the folder of the program or file it points to, as in Explorer |
| **Properties** | The standard Windows properties dialog. One item at a time |
| **Move back to desktop** | Shown when every selected item is a file Corral moved in. Moves it back onto your desktop (under a free name if one with the same name is already there) and takes it out of the fence |
| **Remove from fence** | Shown otherwise. Takes it out of the fence. If it was a shortcut copy, Corral's private copy goes to the **Recycle Bin** (you can restore it from there); a file or folder it pointed to is never touched. Not shown in folder portals |

### Sorting and icon size

Right-click the fence background (or title bar):

- **Sort by name** sorts the fence's items alphabetically, using the names Windows shows (so it respects
  "hide file extensions").
- **Icon size** switches between Small (32 px), Medium (48 px) and Large (64 px). Images and videos show a
  small preview; everything else shows its normal icon.

Item names follow your Windows setting for file extensions (File Explorer -> View -> Show -> File name extensions).

---

## 5. Moving, resizing and rolling up fences

| Action | How |
|---|---|
| **Move** | Drag the title bar |
| **Resize** | Drag any edge or corner |
| **Roll up / unroll** | Double-click the title bar, or right-click -> **Roll up** / **Unroll** |
| **Rename** | Right-click -> **Rename...** |
| **Lock the layout** | Tray or fence menu -> **Lock layout** |

### Snapping

With **Snap to edges** on (the default), a fence being moved or resized pulls into line with the screen's usable
edges and with neighbouring fences. When it snaps against a neighbour it leaves a small gap, so fences line up
neatly instead of touching. Turn it off from the tray menu if you want fully free placement.

### Rolling up

A rolled-up fence shrinks to just its title bar to save space. With **Peek when rolled up** on (default), it
springs open while you hover over it and collapses again shortly after you move away. Turn that off in the
tray menu if you would rather rolled-up fences only open when you unroll them.

### Locking

**Lock layout** stops fences from being moved or resized, so you cannot nudge one by accident. You can still
add, remove, reorder and open items, rename fences, and change colors while it is on.

### Size limits

A fence cannot be made narrower than 110 units or, when open, shorter than 80 units (a unit is one pixel at
100% display scaling, so these grow with your scaling setting). When a fence holds more items than fit, a thin
scroll bar appears.

---

## 6. Colors and transparency

Each fence is tinted with a color over a blurred copy of whatever is behind it.

**Per fence.** Right-click a fence -> **Color**, then pick one of ten presets:
Graphite, Slate, Blue, Teal, Green, Gold, Orange, Red, Pink, Purple. Or choose **Custom...** for the full
Windows color picker. Choose **Default** to go back to the shared color.

**Shared default.** Tray menu -> **Default color** sets the color for every fence that does not have its own.
(New fences use the default. Graphite is the factory setting.)

**Blur.** Tray menu -> **Background** -> *Blur behind the icons* chooses how the desktop shows through, for *all* fences:

| Setting | Look |
|---|---|
| None (clear glass) | No blur at all: the desktop is visible, sharp, through the tinted glass |
| Soft blur | Windows' lighter blur-behind |
| Frosted (acrylic) | Windows acrylic, blurred with a little grain (default) |

Windows decides how wide the blur is, so there is no slider for the blur radius itself; the three modes plus the
tint strength below are the range it allows.

**Transparency.** The same menu's tint strength controls how strongly the color covers the blur (or, with blur off,
the desktop), for *all* fences:

| Setting | Tint strength |
|---|---|
| Glass | 25% (mostly see-through) |
| Light | 40% |
| Medium | 55% (default) |
| Heavy | 75% |
| Solid | 95% (nearly opaque) |

Dark colors work best, because item labels are white. If you choose a very light custom color the text may be
hard to read.

If Windows has **transparency effects** switched off (Settings -> Personalization -> Colors), the blur may be
replaced by a flat color.

---

## 7. Folder portals

A **portal** is a fence that mirrors a folder instead of holding a list you maintain. New files appear
automatically and deleted ones disappear.

**Create one:** tray menu or fence menu -> **New folder portal...**, then choose a folder (Downloads is a
popular choice). The fence takes the folder's name.

Good to know:

- Folders are listed first, then files, each alphabetically. Hidden and system files are not shown.
- You can open items, view properties, and drag them *out* (copy only).
- You **cannot** drop files *into* a portal, and **Remove from fence** is not offered. A portal never changes
  the folder.
- Right-click -> **Open folder** opens it in Explorer; **Change folder...** points the portal somewhere else.
- A portal still has its own title, color, size and icon size, and can be rolled up like any fence.
- If the folder is deleted or becomes unavailable the portal shows as empty.

---

## 8. Organize my desktop automatically

Tray menu -> **Organize desktop into fences...**

Corral reads everything on your desktop (both your own and the shared "Public" desktop), skips hidden and
system files and anything already in a fence, and creates one fence per category:

| Fence | What goes in |
|---|---|
| **Programs** | `.lnk` shortcuts, `.exe`, `.url`, `.appref-ms`, `.bat`, `.cmd`, `.msi`, `.ps1` |
| **Folders** | Folders |
| **Documents** | Word, Excel, PowerPoint, PDF, text, Markdown, CSV, OneNote, JSON, XML and similar |
| **Pictures & Media** | Common image, video and audio formats |
| **Other** | Everything else |

Fences are only created for categories that have something in them. Items inside each fence are sorted by
name, and the fences are laid out left to right in rows starting at the top-left of your main screen.

Before it does anything, Corral shows how many items it found and asks you to confirm. The items are then
**moved** off the desktop into Corral's own folder (see [section 3](#3-putting-things-in-a-fence)), so your
desktop ends up empty; anything that cannot be moved (for example an item on the shared desktop that needs
administrator rights) stays where it is and the fence points to it. You can drag any item back out onto the
desktop at any time. Corral then turns on **Hide desktop icons** (see below), which you can switch off again from
the tray menu, so you are not left looking at an empty desktop plus hidden icons.

---

## 9. Hiding the desktop icons and the double-click shortcut

### Hide desktop icons

Tray menu (or fence menu) -> **Hide desktop icons** hides the real desktop icon layer so only your fences show.
Your files are not touched; the icons are simply not drawn. Corral shows them again whenever it exits.

### Double-click the desktop

Double-click an **empty patch of desktop** and Corral toggles something. You choose what, and there is a second
gesture so the fences and the icons can each be toggled on their own.

| Gesture | What it does |
|---|---|
| **Double-click** empty desktop | Does whatever you set under tray menu -> **Double-click on the desktop** (below). Double-click again to undo |
| **Shift + double-click** empty desktop | Always toggles the **real desktop icons only**. The fences stay exactly as they are |

Tray menu -> **Double-click on the desktop** sets what the plain double-click does:

| Setting | Plain double-click |
|---|---|
| **Hide / show fences** (default) | Hides or shows every fence. Your real desktop icons come back while the fences are away (see below) |
| **Hide / show desktop icons** | Hides or shows the real desktop icons only. The fences stay put |
| **Hide / show both** | Hides or shows the fences *and* the real icons together, leaving only your wallpaper. The next double-click restores everything |
| **Do nothing** | Turns the feature off, including Shift + double-click |

Good to know:

- Double-clicking an *icon* is ignored, so opening things from the desktop still works normally.
- **Icons only** (plain double-click in that setting, or Shift + double-click anywhere) works exactly like the
  tray's **Hide desktop icons** checkbox while the fences are showing: it flips that setting and remembers it.
- **While the fences are hidden,** their desktop icons are handled separately. In the default setting hiding the
  fences gives you your real desktop back (icons you had hidden reappear, and are hidden again when the fences
  return). Press Shift + double-click while the fences are hidden to hide the icons too (a clean desktop),
  and again to bring them back. That choice lasts only until the fences return.
- The tray-icon double-click and the tray **Hide fences / Show fences** command also toggle the fences, in the
  default way. They never hide the real icons themselves.

Some examples. Say you normally keep the icons hidden and use fences:

- Double-click (default setting): fences disappear and your real icons appear, handy for a quick look at the
  actual desktop. Double-click again to go back.
- Shift + double-click: the fences stay, and the icons toggle on or off.

---

## 10. Menu reference

### Tray menu

| Item | What it does |
|---|---|
| New fence | Adds an empty fence |
| New folder portal... | Adds a fence that mirrors a folder |
| Organize desktop into fences... | Builds category fences from your desktop ([section 8](#8-organize-my-desktop-automatically)) |
| Hide fences / Show fences | Hides or shows every fence |
| Hide desktop icons | Hides the real desktop icons (checked = hidden) |
| Lock layout | Prevents moving and resizing |
| Snap to edges | Fences snap to screen edges and each other |
| Double-click on the desktop | What a plain double-click on empty desktop does: Do nothing / Hide-show fences / Hide-show desktop icons / Hide-show both. Shift + double-click always toggles the icons only |
| Peek when rolled up | Rolled-up fences open while hovered |
| Background | Blur (None / Soft / Frosted) and Glass / Light / Medium / Heavy / Solid tint strength |
| Default color | Color for fences without their own; ten presets or Custom... |
| Start with Windows | Run Corral when you sign in |
| Open settings folder | Opens the folder holding your settings and log |
| Exit | Quits Corral and shows the desktop icons again |

### Fence menu (right-click the title bar or the empty part of a fence)

| Item | What it does |
|---|---|
| Rename... | Change the title |
| Roll up / Unroll | Collapse to the title bar, or expand |
| Icon size | Small, Medium or Large |
| Color | Per-fence color, or Default |
| Sort by name | Alphabetize (normal fences only) |
| Open folder / Change folder... | Portal fences only |
| New fence, New folder portal... | Add another fence |
| Remove this fence | Deletes the fence (asks first). Your files are **not** deleted |
| Lock layout | Same as the tray setting |
| Hide desktop icons | Same as the tray setting |

---

## 11. Where Corral keeps things

| What | Where |
|---|---|
| Program | `%LOCALAPPDATA%\Programs\Corral` (or the folder you chose) |
| Fences and settings | `%APPDATA%\Corral\config.json` |
| Copies of shortcuts dragged in from outside the desktop | `%APPDATA%\Corral\Links\` |
| Files and folders moved into fences | `%LOCALAPPDATA%\Corral\Files\` (tray menu -> **Open folder of moved files**; change it with `FilesFolder` in `config.json`) |
| Error log | `%APPDATA%\Corral\corral.log` |
| Start-at-sign-in entry | Registry: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `Corral` |

Paste `%APPDATA%\Corral` into Explorer's address bar, or use tray menu -> **Open settings folder**.

**Back up or move your setup** by copying `config.json` **and the `Links` and `Files` folders** (see the table
above for where each lives) while Corral is not running. (The config points at the copies in them, so it needs all of them.)
**Your moved files are only in the `Files` folder**, so include it in your backups, and note that uninstalling
Corral does not delete it. Items that are
real files or folders will only show on the other PC if they exist at the same paths there. Fence positions are stored in screen pixels, so a different resolution may need a little rearranging.

**Start over** by closing Corral (tray -> Exit), renaming or deleting `config.json`, and starting Corral again.
If Corral ever finds a `config.json` it cannot read, it saves a copy as `config.json.bad` and starts fresh, so
nothing is silently lost.

The advanced reference for every setting in the file is in the
[Developer guide](DEVELOPER-GUIDE.md#5-configuration-file-reference).

---

## 12. Updating and uninstalling

**Update.** Run the newer `Corral-Setup-x.y.z.exe`. It closes the running Corral cleanly and installs over the
old version. Your fences and settings are kept.

**Upgrading from the .NET version (1.x).** Run the 2.0 installer over it. It closes the old Corral cleanly,
replaces it, and keeps your fences, colors and settings (the settings file and the `Links` folder are unchanged
in format). The .NET Desktop Runtime is no longer needed and can be removed if nothing else on the PC uses it.

**Upgrading from 1.0.** Version 1.0 only remembered where shortcuts were. The first time 1.1 or later starts, it
copies every shortcut your fences point at into the `Links` folder, as long as the original still exists. A
shortcut that was already deleted before you upgraded cannot be copied; if it is in your Recycle Bin, restore it
and drag it into the fence again, and it will be copied then.

**Uninstall.** Settings -> Apps -> Installed apps -> Corral -> Uninstall (or Control Panel -> Programs).
Corral is closed first, so desktop icons are restored. At the end you are asked whether to also delete your
fences and settings. The default, **No**, keeps them in case you reinstall.

**Scripted installs** (for IT): the installer accepts the standard Inno Setup switches.

```
Corral-Setup-2.1.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
Corral-Setup-2.1.0.exe /VERYSILENT /DIR="C:\Tools\Corral" /TASKS=startup
```

`/TASKS=startup` turns on start-at-sign-in; `/TASKS=""` turns it off. Silent installs do not launch Corral.
Silent uninstalls never delete user settings.

---

## 13. Troubleshooting

**I can't find Corral / there's no tray icon.**
Look behind the `^` arrow in the notification area. If it is not there, start Corral from the Start menu.
Corral only ever runs one copy, so starting it twice does nothing the second time.

**Nothing happens when I start it / it closes immediately.**
Corral only runs one copy at a time, so starting it while it is already running (or still shutting down) does
nothing. Look for it in the notification area. If it truly is not running, check `%APPDATA%\Corral\corral.log`
for details; if you reproduce the problem, that file is the first thing to send along.

**My fences disappeared.**
Something may be covering them (a maximized window), or they were hidden with the double-click shortcut or the
tray's **Hide fences**. Double-click an empty patch of desktop, or choose **Show fences** in the tray menu.

**My desktop icons are gone.**
Either **Hide desktop icons** is on (tray menu), or a desktop double-click hid them (a plain double-click set to
icons or both, or Shift + double-click). Turn the option off or repeat the gesture. Exiting Corral always shows them. If they are still missing, right-click the
desktop -> View -> Show desktop icons.

**A fence ended up off-screen after I changed monitors.**
Corral pulls any fence that is completely off every screen back onto your main display when it starts and
whenever the display setup changes. If one is still missing, restart Corral.

**An item shows a blank icon.**
For a real file or folder, it was probably moved, renamed or deleted, or sits on a drive that is not connected.
For a shortcut, the copy in Corral is fine but the program or file it points to is gone. Right-click ->
**Remove from fence**, and drag the item in again from its new location. A fence entry from before version 1.1
whose original shortcut was already deleted also looks like this; restore the shortcut from the Recycle Bin and
drag it in again.

**A portal is not updating.**
Corral watches the folder for changes. Network folders and some cloud-synced folders do not always report
changes. Right-click -> **Change folder...** and re-select the same folder to force a refresh, or restart Corral.

**The blur looks flat, not frosted.**
Windows transparency effects are off, or Battery Saver is on. Turn on Settings -> Personalization -> Colors ->
Transparency effects.

**"Run as administrator" does nothing.**
If you cancelled the Windows permission prompt, that is expected. Otherwise the target may be missing.

**The double-click on the desktop does nothing, or does the wrong thing.**
Check tray menu -> **Double-click on the desktop**: it must not be on *Do nothing*, and it decides what a plain
double-click controls (fences, icons or both). Shift + double-click always means "icons only". Click on bare
wallpaper, not on an icon, and not on a fence. The two clicks must be quick and close together, as for any double-click.
Some security or remote-control software that blocks system-wide mouse hooks can stop it working; if so, use the
tray icon double-click instead.

**Dragging out to Explorer only copies.**
That is deliberate for anything the fence merely *points at* (a file from Downloads, say), so a stray drop cannot
move your own files. Files Corral moved in can be moved back out: drop them on the desktop or an Explorer folder
on the same drive, or hold Shift to force a move to another drive.

---

## 14. Safety and privacy

- Corral moves only what you drag off the **desktop** into a fence (or let *Organize desktop* sort), and only
  into its own folder, `%LOCALAPPDATA%\Corral\Files`. It never deletes your files: a cross-drive move sends the
  original to the Recycle Bin, and it never renames anything. Anything dragged in from anywhere else is only
  **pointed at** (shortcuts are **copied** into `%APPDATA%\Corral\Links`).
- Dragging items out of a fence offers **Move**, **Copy** and **Link** only when every dragged item is a file
  Corral moved in; for anything else it offers **Copy** and **Link** only.
- **Remove from fence** and **Move back to desktop** put moved files back on your desktop. **Remove this fence**
  does the same for its files and sends Corral's own shortcut copies to the **Recycle Bin** (restorable); it never
  touches the files and folders your fences only point at. If a file cannot be put back, Corral tells you where
  it is and keeps it safe.
- Hidden desktop icons are restored on a normal exit, on an unhandled error, and by the installer or
  uninstaller. (If the process is force-killed from Task Manager it cannot clean up; see Troubleshooting.)
- Corral makes no network connections and sends nothing anywhere. It has no accounts and no telemetry.
- To react to a desktop double-click, Corral installs a system-wide mouse hook. It only looks at *where* you
  clicked and *when*; it does not record keystrokes or the content of anything.
- Everything it saves is in `%APPDATA%\Corral`, and the files it moved for you are in `%LOCALAPPDATA%\Corral\Files`.
