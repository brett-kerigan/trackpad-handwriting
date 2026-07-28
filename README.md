# Trackpad Handwriting

Turn an **Apple Magic Trackpad 2** into a system-wide Windows input method:
draw letters on the trackpad and they're typed into whatever application has
focus — or flip it into a WASD-style game controller. A themed settings
window trains the recognizer on **your own handwriting** (each symbol can
type text, press a key, or fire a chord), remaps the built-in gestures, and
tunes game-mode bindings and mouse handling, all while the app runs from the
tray.

![Dashboard — live trace and recognition feed](docs/screenshots/dashboard.png)

## Requirements

- Windows 11 (Raw Input HID + low-level `WH_MOUSE_LL`/`WH_KEYBOARD_LL` hooks;
  not tested on Windows 10).
- An **Apple Magic Trackpad 2 (Lightning)**, paired over Bluetooth, running the
  [imbushuo/mac-precision-touchpad](https://github.com/imbushuo/mac-precision-touchpad)
  driver — install it from that repo before running this app. It's currently
  the only supported device (see [Known limitations](#known-limitations)).

## Build

Requires a Rust toolchain ([rustup.rs](https://rustup.rs)).

```sh
cargo build --release --bins
```

This produces four binaries under `target/release/`:

| Binary | What it is |
|---|---|
| `trackpad-handwriting.exe` | The product: tray app, settings UI, always-on runtime. |
| `handwrite.exe` | Console dev runner — same capture/mode/inject runtime, no UI/tray, just a stdout status line. |
| `spike.exe` | Raw capture printout, for debugging the trackpad's own contact stream. |
| `measure_hand.exe` | Read-only accuracy harness: sweeps the recognizer's direction-blend weight against your recorded templates and prints per-symbol confusions. Never writes. |

A running `trackpad-handwriting.exe` or `handwrite.exe` locks its own binary —
close it before rebuilding, or the link step fails with "Access is denied."

## Quickstart

1. Run `trackpad-handwriting.exe`. A tray icon appears; closing the window
   later hides it to the tray rather than quitting (re-open from the tray
   icon's "Open Settings", quit from the tray menu or Settings → About).
2. **First launch drops you straight into the guided training wizard**: draw
   each symbol on the trackpad about three times — a short pause accepts what
   you drew and moves to the next symbol, so you never touch the mouse.
   Navigation is keyboard-only while training: **Esc** quits, **Backspace**
   goes back, **Space** skips a symbol. Train at least the letters you'll
   use; you can re-run the wizard any time from **Settings → Run training
   wizard**, top up weak symbols from the **Characters** page's training
   health panel, or add brand-new symbols (with custom actions) there too.

   ![Guided training wizard](docs/screenshots/training-wizard.png)

3. Anywhere on the desktop, with a text field focused: **5-finger tap** the
   trackpad to enter Handwriting mode (the cursor freezes, an overlay badge
   appears in a corner of the screen), then draw your trained letters — each
   is recognized and typed as you go. **2-finger tap** = space,
   **2-finger swipe left** = backspace, **2-finger swipe up** = send (Enter);
   all three are remappable on the **Gestures** page.
4. **5-finger swipe up** toggles Game Mode instead — the trackpad drives held
   movement keys (WASD by default). Pick Joystick (analog, dead-zone + 8-way
   direction from where you first pressed down) or D-pad (absolute quadrants,
   chords across multiple fingers) on the **Game Mode** page, and watch the
   **live pad** visualization react as you tune.

   ![Game Mode — live pad visualization](docs/screenshots/game-mode.png)

5. **Esc** always exits back to normal passthrough, from either mode.

The tray menu and the Dashboard page also expose direct toggles for
Handwriting/Game mode, independent of the gestures above; the tray adds a
Pause / Resume switch.

## Recognition

The recognizer grew out of the **$1 Unistroke Recognizer** (Wobbrock, Wilson
& Li, UIST 2007) and is built on the **$P Point-Cloud Recognizer** (Vatavu,
Anthony & Wobbrock, ICMI 2012), extended with a stroke
**order/direction-aware blend**:
$P alone treats a `d` drawn bowl-first and stem-first as identical; the
direction term separates symbols that differ only in how they're drawn. The
blend weight ships at a default calibrated by sweeping real recorded
templates (`measure_hand`), and is tunable live — every recognition control
(**Settings → Recognition**) carries a plain-language caption, with the last
recognition scores shown beside the sliders as you draw.

Because a symbol is whatever you record — multi-stroke shapes included —
non-Latin symbols (kana, digits, punctuation, arbitrary glyphs) are trainable
the same way.

## Windows trackpad gesture settings

Windows' own 3-/4-finger gesture recognizer (Task View, virtual-desktop
switch) sits *below* this app's hooks, so it can't be intercepted — those
gestures firing mid-handwriting will interrupt you. Turn them off: **Settings
→ Bluetooth & devices → Touchpad → Three-/four-finger gestures → set to
"Nothing."** The Dashboard page repeats this reminder whenever a Precision
Touchpad is detected.

## Known limitations

- **Kernel-level anti-cheat may ignore injected input.** Game mode holds
  movement keys via `SendInput`, which works in most titles but is invisible
  to some anti-cheat systems by design — there's no user-mode way around
  this. A ViGEm virtual-gamepad path is a possible future option, not
  implemented here.
- **Absolute-pointing devices are not re-injected.** The default game-mode
  mouse strategy (**BlockReinject**) re-injects a real mouse's *relative*
  movement deltas so it keeps working while the trackpad's own cursor input
  is suppressed; a device that reports absolute position instead (e.g. a
  drawing tablet, or a remote-desktop virtual pointer) won't move the cursor
  while it's active. The **ContactGated** fallback strategy (Game Mode page)
  doesn't re-inject anything, so it has no such gap, at the cost of blocking
  every mouse whenever a trackpad finger is down.
- **Single device, single instance.** Only one Apple Magic Trackpad 2
  (Lightning) via mac-precision-touchpad is supported at a time; other
  Precision Touchpads are detected (shown on the Dashboard) but untested, and
  there's no multi-device handling. Launching a second copy of
  `trackpad-handwriting.exe` while one is already running detects the
  existing instance and exits silently — it does **not** focus or show the
  first instance's window. Open that window from the tray icon instead.

## Config files

`config.ron` (autostart/overlay/recognition/game/gesture settings) and
`user_templates.ron` (your recorded symbol samples) live under
`%APPDATA%\TrackpadHandwriting\`, independent of wherever the exe itself is
run from — so they survive a `cargo clean`, a fresh clone, or moving/
reinstalling the exe. The exact resolved path is shown on the **Settings**
page's About card. Both are plain RON text; deleting either resets it to
defaults on next launch. A corrupt or unreadable `user_templates.ron` is
backed up to `user_templates.ron.corrupt.bak` (never silently discarded)
before falling back to an empty template set.

If a `config.ron`/`user_templates.ron` from an older build is sitting next to
the exe (the pre-`%APPDATA%` location), the app copies it into
`%APPDATA%\TrackpadHandwriting\` the first time it doesn't find a copy there
already — the original next to the exe is left in place, never moved or
deleted.

A log file, `%APPDATA%\TrackpadHandwriting\handwriting.log`, records startup
and hardware-hook diagnostics (hook/tray/autostart failures, corrupt-template
recovery, ...) that a release build has no console to print to; it's
truncated automatically once it grows past ~1 MB.

**To fully remove the app:** turn off the autostart toggle first (or delete
the `TrackpadHandwriting` value under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`), then delete the exe
and the `%APPDATA%\TrackpadHandwriting\` folder.

## License

[MIT](LICENSE)
