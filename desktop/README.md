# OpenHiNotes Dictation

A small Windows tray app: press a shortcut, speak, press again, and the text
is typed where your cursor is (a terminal, a chat box, an editor). The audio is
transcribed by your own OpenHiNotes server; nothing is stored there.

Any microphone works, including a HiDock H1 or P1 plugged in over USB.

It needs an OpenHiNotes server with API keys enabled, see
[docs/API_KEYS.md](../docs/API_KEYS.md).

## Build

On Windows 10 or 11:

1. Install [Rust](https://rustup.rs) (the default MSVC toolchain, which asks
   for the Visual Studio C++ build tools).
2. Build:

   ```powershell
   cd desktop\src-tauri
   cargo build --release
   ```

3. The app is one file: `target\release\openhinotes-dictation.exe`. Copy it
   wherever you like and run it.

The first build takes several minutes. The interface is embedded in the exe;
it uses the WebView2 runtime that ships with Windows 10 and 11.

For an installer instead (per user, no administrator rights):

```powershell
cargo install tauri-cli --version "^2" --locked
cargo tauri build
```

## First run

1. In OpenHiNotes: an admin turns on **Administration > Features > API Keys**,
   then you create a key in **Settings > API keys** (one per computer).
2. Start the app. The Settings window opens: enter the server address and the
   key, then **Test connection** and **Save**.
3. Windows 11 puts new tray icons in the overflow menu, and an app cannot
   move its own icon out of it. Drag the microphone icon onto the taskbar
   once (or turn it on in Settings > Personalization > Taskbar > Other system
   tray icons) and it stays visible.

## Use

| To | Do |
|---|---|
| Start or stop a dictation | `Ctrl+Alt+Space`, or click the button in the small window |
| Dictate in another language, or send the text straight away | The second shortcut, once set in Settings |
| Cancel while it transcribes | Click the button again |
| Copy the last text again | Click it in the small window, or tray menu > Copy a recent dictation (the first line) |
| Copy an older text | Tray menu > Copy a recent dictation: the last 10, most recent first |
| Erase what was just typed | The arrow that appears in the small window, or tray menu > Erase the last dictation |
| Send a recording again after a failure | Click "Kept: click to send it again" in the small window, or tray menu > Send the kept recording again |
| Move the small window | Drag it by its text |
| Hide the small window | Its `x`. The app stays in the tray; the shortcut keeps working |
| Open the menu | Right click on the tray icon |

The small window stays above other windows and never takes the keyboard focus,
so clicking it does not move your cursor out of the application you are in.
Wait for "Recording" before speaking: a microphone takes a moment to start.

The tray icon is dark when idle, red while recording, amber while transcribing.
A small mark against the mouse pointer shows the same thing where you are
looking: a red dot that moves with your voice while recording, a spinner
while the text is on its way, an exclamation mark for a few seconds when a
dictation failed.

## Settings

- **Microphone**: part of a device name. `HiDock` picks whichever HiDock is
  plugged in; if none matches, the Windows default microphone is used.
- **Language**: sent to the server. "Detect automatically" works but a fixed
  language is more reliable for short sentences.
- **Shortcut**: click the field and press the combination. Press once to start
  and once to stop, or record while the keys are held down. If another
  application already owns the combination (the Claude desktop app takes
  `Ctrl+Alt+Space` by default), the small window and the Settings say so:
  pick another one, or free it in the other application. A keyboard's
  dictation key can be mapped to this shortcut (Logi Options+: select the
  key, then "Keyboard shortcut"); quit this app while you record the
  combination there, and keep the press-to-start mode.
- **Second shortcut** (optional): the same dictation with its own language
  (English next to French, say) and, if you tick **Press Enter after the
  text**, its own ending: the message leaves in a chat, the line runs in a
  terminal. Either shortcut stops a recording; the one that started it decides
  the language and the ending. Enter is only pressed after text that was
  really typed or pasted, never when it ended up in the clipboard, and never
  with the first shortcut, the tray icon or the button. The small window shows
  "+ Enter" during such a dictation. Mind that the text then leaves as it was
  heard, without a chance to read it first.
- **Text**: typed as keystrokes (default), pasted with Ctrl+V, or only copied.
  Line breaks become spaces, so a dictation never presses Enter for you
  (unless you ask for it with the second shortcut).
- **Show the small window when the app starts**: turn it off to keep only the
  tray icon. A click on the icon then shows the window, another click or its
  `x` hides it; the shortcut works either way and the icon's colour shows the
  state.
- **Show a mark against the mouse pointer during a dictation**: on by
  default. The mark follows the pointer, lets clicks through and never takes
  the focus. Nothing is changed in Windows: the mouse cursors stay as they
  are. **Where the mark sits**: against the lower right of the arrow
  (default, where Windows puts its own "working" ring), under the arrow, or
  just above its tip. At the edge of a screen it goes to the other side of
  the tip. **Size of the mark**: small, medium (default) or large. The
  positions are measured for the standard Windows pointer; with a larger
  pointer, "Under the arrow" may sit on it. Changing one of these shows the
  mark against the pointer for a few seconds, before you save.
- **Start with Windows**: registers the exe where it currently is. Turn it off
  and on again after moving the exe.

Settings are in `%APPDATA%\com.openhinotes.dictation\settings.json`. The API
key is not in that file: it is in the Windows Credential Manager, under
"OpenHiNotes Dictation".

## Good to know

- Text cannot be typed into a window that runs as administrator unless this
  app does too (Windows blocks it). The text is then left in the clipboard and
  the small window says "Copied: press Ctrl+V".
- The last 10 texts can be copied again from the tray menu. They are only
  kept in memory, never written to disk, and are gone when the app closes or
  when you pick "Forget them" at the bottom of that list.
- Erasing the last dictation presses Backspace once per character of the
  text, in the window it was typed into. The app cannot see what that window
  holds, so use it right away: it is only right while the text is still as
  it arrived, with the cursor just after it. To keep the damage of a wrong
  click small, it is offered for two minutes, once, only for the last
  dictation, never after a dictation that pressed Enter or only reached the
  clipboard, and it refuses to act if you have moved to another window (go
  back to the one with the text and try again). An application that rewrites
  what is typed (automatic correction, added spaces before punctuation) can
  leave a character or two, or take one too many.
- A recording stops by itself after 5 minutes (configurable). The server
  transcribes before it answers, so long recordings mean a long wait.
- If the server cannot be reached, nothing is lost: the recording is kept in
  memory, the app tries once more by itself, and after that a click sends it
  again. The same holds when you cancel a wait that drags on. It is kept
  until a dictation succeeds or the app is closed (it is not written to disk).
- The exe is not signed: SmartScreen may ask for confirmation the first time,
  and an EDR may notice that it sends keystrokes to other windows.
- Use `https`. With a plain `http` address to another machine, the key and the
  audio travel unencrypted; the connection test warns about it.

## How it works

```
shortcut / tray / button
        |
   controller.rs   idle -> recording -> transcribing -> idle
        |
   audio.rs        microphone (WASAPI) -> mono -> 16 kHz WAV in memory
   api.rs          POST /api/transcriptions/oneshot  (Authorization: Bearer ohn_...)
   focus.rs        bring back the application that was in front, if needed
   inject.rs       type the text (SendInput), or paste, or copy; Enter if asked
   history.rs      the last texts, in memory, for the tray menu
```

`ui/` is the interface (plain HTML, CSS and JavaScript, no build step):
`index.html` is the small window, `settings.html` the form, `badge.html` the
mark next to the pointer. `tray.rs` holds the tray icon and the windows,
`badge.rs` moves the mark, `hotkey.rs` the shortcuts, `config.rs` the settings
and the key.

## Development

The app also builds and runs on Linux, which is how it is tested outside
Windows. There the key comes from the `OPENHINOTES_API_KEY` environment
variable and the text always ends up in the clipboard. The mark next to the
pointer needs a compositing desktop to be transparent, and a window manager
may keep it at a corner of the screen instead of off it while idle.

```bash
cd desktop/src-tauri
cargo test                      # unit tests, no microphone or server needed

# Three seconds from a real microphone: checks capture on this machine
cargo test --test microphone -- --ignored --nocapture

# The two server calls against a real instance
OPENHINOTES_TEST_URL=https://notes.example.com OPENHINOTES_TEST_KEY=ohn_... \
  cargo test --test live_server -- --nocapture
```

Icons are generated by `scripts/make_icons.py` (needs Pillow).
