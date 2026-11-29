<p align="center"><img src="assets/scribble-logo.png" width="128" alt="Scribble logo"></p>

# Scribble: Hum Recorder for Windows

Press a hotkey, hum an idea, press it again. Scribble saves a cleaned-up WAV and puts the
file on your clipboard, so `Ctrl+V` pastes it into Explorer, a chat box, or a DAW project folder.
Small native Rust app (under 2 MB), no installer, no network, no telemetry. The window is a
compact frosted-glass panel (Windows acrylic) that follows your light or dark theme.

<p align="center">
  <img src="docs/window-recording.png" alt="Scribble recording, with live level meter">
  <img src="docs/window-done.png" alt="Scribble after a take, showing the result">
</p>

## Use it

1. Run `scribble.exe`. A window with a record button opens, plus a tray icon. Both can start recording.
2. Press **Ctrl+Alt+S** anywhere (high beep = recording). Press it again to stop (low beep).
3. Scribble cleans the take, saves it, and copies the file. Paste with `Ctrl+V`.
4. One beep means a good take. Three low beeps mean it was too quiet, too noisy, or no voice was heard.

Closing the window keeps Scribble running in the tray. Right-click the tray icon for Quit.

## What the automatic cleanup does

- Removes rumble below 80 Hz (fans, desk thumps) and any DC offset.
- Learns your room noise from the quietest part of the take and subtracts it (steady hum, fan whine, hiss).
- Trims silence from the start and end.
- Raises the volume so the loudest part sits just under clipping.
- Grades the take and tells you if it was too quiet or too noisy.

The original recording is kept in `raw\` for a while, so a bad filter never costs you a take.

## Settings

`scribble.toml` sits next to the exe (created on first run; restart Scribble after editing):

| Key | Default | Meaning |
|---|---|---|
| `hotkey` | `Ctrl+Alt+S` | Ctrl/Alt/Shift/Win plus a letter, digit or F1-F24 |
| `output_dir` | `Documents\Scribble` | Where WAV files go |
| `keep` | `last 50` | `forever`, `1d`, `7d`, `30d`, `last 10`, `last 20`, ... Older files are deleted automatically |
| `keep_raw` | `7d` | Same, for the untouched originals in `raw\` (`none` skips saving them) |
| `clean` | `true` | Turn automatic cleanup off |
| `show_window` / `always_on_top` | `true` | Window behavior |
| `theme` | `auto` | `auto` follows Windows, or `dark` / `light` |

Files are named `scribble_YYYYMMDD_HHMMSS.wav` (48 kHz, mono, 16-bit). `scribbles.txt` in the
output folder lists each take with its length and verdict. Recordings stop by themselves at 5 minutes.
Scribble only ever deletes files that match its own naming pattern.

## Build

```
cargo build --release
```

Needs Rust and the Windows SDK resource compiler (installed with Visual Studio Build Tools).
`scribble.exe --test 3` records 3 seconds without the hotkey, and
`scribble.exe --process in.wav out.wav` runs the cleanup on any WAV file.

## Credits

The glass window, palette and font setup follow the same approach as Snipping Tool UL.
Open Sans is bundled under the SIL Open Font License (`assets/OpenSans-OFL.txt`).

## License

MIT
