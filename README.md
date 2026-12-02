<p align="center"><img src="assets/scribble-logo.png" width="128" alt="Scribble logo"></p>

# Scribble: Hum Recorder for Windows

Press a hotkey, hum an idea, press it again. Scribble saves a cleaned-up WAV, writes down the
notes you hummed as a MIDI file, and puts the WAV on your clipboard, so `Ctrl+V` pastes it into
Explorer, a chat box, or a DAW project folder. Small native Rust app (about 1.3 MB), no installer,
no network port, no telemetry. The window is a
compact frosted-glass panel (Windows acrylic) that follows your light or dark theme, with a
drag-and-drop list of your recent takes on the right. The logo is a faceted, low-poly music note:
a gem-cut head, a beveled stem, and a flag folded like a zigzag sound wave (the hum turning into
the note).

<p align="center"><a href="https://github.com/finalpantasy/scribble-hum-recorder/releases/latest"><b>Download Scribble for Windows</b></a> · <a href="#use-it">How to record</a> · <a href="#control-it-with-ai-mcp">MCP setup</a></p>

<p align="center">
  <img src="docs/window-recording.png" alt="Scribble recording, with live level meter">
  <img src="docs/window-done.png" alt="Scribble after a take, with the list of recent scribbles">
  <img src="docs/window-light.png" alt="Scribble in the light theme">
</p>

## Use it

1. Download the zip from [Scribble releases](https://github.com/finalpantasy/scribble-hum-recorder/releases), unzip it anywhere and run `scribble.exe`.
   A window with a record button opens, plus a tray icon. Both can start recording.
2. Tap **Ctrl+Alt+S** anywhere to start (high beep), tap it again to stop. Or hold the keys
   while you hum and let go to stop.
3. Scribble cleans the take, saves it with a `.mid` of the notes, and copies the WAV. Paste with `Ctrl+V`.
4. One beep means a good take. Three low beeps mean it was too quiet, too noisy, or no voice was heard.
   Set `sounds = false` to turn the beeps off.

Turn on **Stop when I go quiet** in the window and a take ends by itself about two seconds after you stop.
The **Mic** button picks the microphone and has a **Start with Windows** switch.

**The list** (right side) shows recent takes, newest first. Click a row to copy that file, press the
round button to play it, drag a row into Explorer, a chat box or a DAW to drop the WAV there, and use
the mouse wheel to scroll.

Closing the window keeps Scribble running in the tray. Right-click the tray icon for Quit.

## Hum to notes

Every take is pitch-tracked and saved as `scribble_....mid` next to the WAV (format 0, with the
tempo Scribble guessed from your rhythm). The window shows how many notes it found, and
`scribbles.txt` lists them, for example `A3 B3 C4 D4 E4`. It works best on a clear hum or "da da da"
with a short gap between notes. Breathy or spoken takes give no notes.

Mains hum from a cheap mic or cable (50 or 60 Hz and its overtones) is detected and filtered out
first, so it is not mistaken for a low note.

Any WAV works from a shell: `scribble.exe --notes in.wav [out.mid]` prints the notes as JSON.

## Control it with AI (MCP)

`scribble.exe --mcp` is a small MCP server (stdio). It talks to the running Scribble over a
local named pipe that only your Windows account can open, and starts Scribble if it is not running.

```
claude mcp add scribble -- "C:\path\to\scribble.exe" --mcp
```

Then say "record a Scribble to Claude", hum or talk, and stop. Scribble ends the take when you go quiet,
cleans it, puts the file on the clipboard and hands the path back to the assistant (add `paste` to also
press Ctrl+V in the focused window).

| Tool | What it does |
|---|---|
| `scribble_record` | Record until you go quiet, return the cleaned WAV path and verdict. Options: `silence_seconds`, `wait_seconds`, `max_seconds`, `paste` |
| `scribble_start` / `scribble_stop` | Manual start and stop |
| `scribble_status` | Recording state, live level, hotkey, output folder |
| `scribble_list` | Recent scribbles with paths, lengths, verdicts, notes |
| `scribble_notes` | The notes in the latest take or any WAV path, optionally writing a MIDI file (`midi_out`) |

Replies from `scribble_record` and `scribble_stop` include the notes too, as `note:seconds` pairs.

From a shell: `scribble.exe --call "{\"cmd\":\"status\"}"`.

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
| `auto_stop` | `false` | Stop recording when you go quiet (also a switch in the window) |
| `midi` | `true` | Find the notes and save a `.mid` next to each take |
| `mic` | empty | Microphone by name (pick it with the Mic button). Empty uses the Windows default |
| `sounds` | `true` | Beeps when a take starts and when something goes wrong |

**Start with Windows** (under the Mic button) adds Scribble to your account's startup list
(`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`). Switching it off removes the entry.

Files are named `scribble_YYYYMMDD_HHMMSS.wav` (48 kHz, mono, 16-bit). `scribbles.txt` in the
output folder lists each take with its length and verdict. Recordings stop by themselves at 5 minutes.
Scribble only ever deletes files that match its own naming pattern, and each one's `.mid`.

## Check the download

Release zips are built by GitHub Actions from the tagged source, and GitHub signs a record of
each build. With the [GitHub CLI](https://cli.github.com) installed:

```
gh attestation verify Scribble-0.4.0-Windows-x64.zip -R finalpantasy/scribble-hum-recorder
```

Each release lists the zip's SHA-256 with a VirusTotal link. The exe is not code-signed, so
Windows SmartScreen may warn on first run: choose **More info**, then **Run anyway**.

## Build

```
cargo build --release
```

Needs Rust and the Windows SDK resource compiler (installed with Visual Studio Build Tools).
`scribble.exe --test 3` records 3 seconds without the hotkey, and
`scribble.exe --process in.wav out.wav` runs the cleanup on any WAV file, and
`scribble.exe --preview out.png dark` draws the window to a PNG without opening it.
`cargo test` runs the pitch tracker tests (a synthetic hummed scale, vibrato, mains hum, silence).

## Credits

Open Sans is bundled under the SIL Open Font License (`assets/OpenSans-OFL.txt`), cut down
to the basic Latin characters the window uses (about 9 KB).

## License

MIT
