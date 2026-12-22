# OpenHiNotes Dictation

A small Windows tray app: press a shortcut, speak, press again, and the text
is typed where your cursor is (a terminal, a chat box, an editor). The audio is
transcribed by your own OpenHiNotes server; nothing is stored there. A
dictation that fails is kept on your computer, to be sent again.

Any microphone works, including a HiDock H1 or P1 plugged in over USB.

It can also [record a meeting](#recording-a-meeting): what the computer plays
and your microphone, sent to your OpenHiNotes account to be transcribed like a
recording pulled from a HiDock.

It needs an OpenHiNotes server with API keys enabled, see
[docs/API_KEYS.md](../docs/API_KEYS.md).

## Recording a meeting

**Start and stop.** One click on the second round button of the small window
(two people and a red dot, next to the microphone). Or a shortcut of your
own, set at the bottom of the Meeting tab; or the tray menu; or the button of
the Meeting tab. While a meeting is recorded that button is red, the small
window shows the elapsed time and a level for each side ("Others", "You"),
and the tray icon shows two people on red. The small window comes up by
itself when a recording starts, so that a recording never starts without
being on screen; it can be hidden again. A dictation still works in the
middle of a meeting.

Two things are recorded:

- **The others: what this computer plays.** Windows gives an application that
  asks for it a copy of everything an output plays. Nothing is installed and
  the app is not on the path of the call: no added delay, nothing to select in
  Teams or Zoom, and the call goes on if this app stops. This part needs
  Windows; elsewhere only the microphone is recorded.
- **You: the microphone.** Opened next to the meeting application, which
  keeps using it.

The **Meeting** tab of the window (the gear of the small window, or
"Meeting recorder…" in the tray menu) has a list and a level meter for each.
The levels are live while that tab is on show, so you can check both before a
meeting; nothing is recorded or sent until a recording is started, and on
another tab or with the window minimised or closed the app lets go of the
microphone. The window can be closed during a recording: the small window and
the tray icon show that it goes on.

**Which output.** A meeting application plays where it was told to, which is
often not the default output of Windows (the call in the headset, the system
sounds in the loudspeakers). Out of the box the app therefore listens to
**every output at once**: whichever one plays the call, it is in the
recording, an output that plays nothing adds nothing, and a headset switched
on in the middle of the meeting joins in. The tab names the output the sound
is coming from. If the same sound plays on two outputs at once (a virtual
cable that is also listened to in a headset, say) it would be recorded twice:
the tab says so, pick one of them in the list. The list also has "Windows
default, followed when it changes" and every output by name.

**Which microphone.** "Automatic": the first one plugged in of
[your list](#which-microphone) in the Dictation tab, or the Windows default,
followed when that changes. Or a device by name, before or during a
recording: that one is then used whenever it is plugged in, whatever your list says.
The one in use keeps recording until the new one has started. A
device that goes away (a headset switched off) leaves silence and is replaced
the same way; a preferred device that comes back is taken again.

**What is recorded.** One 16 kHz FLAC file with two channels, the microphone
on the first and what the computer plays on the second (60 to 120 MB an hour,
depending on how much both sides talk), under `meetings` in the app's folder
(`%APPDATA%\com.openhinotes.dictation`). OpenHiNotes plays it with both sides
in both ears; another player puts one on each side. Keeping them apart lets
the server tell who is in the room from who is at the other end: alone at your
microphone, you are named without having enrolled your voice; when several
people share it they are told apart by their voices. On loudspeakers the
microphone picks up the other people as well, which the server recognises as
an echo; with a headset the two are clean. Muting
yourself in the meeting application does not mute the recording; the mute
button of a headset does. The other participants see nothing: telling them is
yours to do.

**Where it goes.** When you stop, the file is sent to your server, which
transcribes it in its queue; it then shows up in your transcriptions, marked
"Desktop app", and the local file is removed. If the server cannot be reached
the file stays, listed in the Meeting tab with the reason, until "Send again"
works or you delete it; the small window says that a meeting was not sent
until then. A recording cut short by a crash is found again at the next start
and sent.

**The key.** Adding recordings to an account is a permission of its own: the
API key needs "May add recordings to my account", ticked when the key is
created in OpenHiNotes (Settings > API keys). A key made for dictation only
is refused; the Meeting tab says so, and so does **Test connection** in the
Server tab. See [docs/API_KEYS.md](../docs/API_KEYS.md).

To check the capture on a machine without the window or the server:

```powershell
cd desktop\src-tauri
cargo test --test meeting_devices -- --ignored --nocapture
```

It lists the devices, records ten seconds of every output and of the default
microphone, prints each second which outputs are playing and the level of
each side, and leaves the file in the temporary folder.

## Which microphone

The Dictation tab holds one list for every place you work in:

- **In this order**: the first microphone of the list that is plugged in is
  used. "Any HiDock" stands for the H1 and the P1 alike. A device is known
  again on another USB port, where Windows gives it another number.
- **Never used**: a microphone that must not be picked even when Windows makes
  it the default one, such as the one a docking station announces.
- With no microphone of the list plugged in, the Windows default is used, or
  another one if the default is never to be used. If the only ones plugged in
  are never to be used, the dictation does not start and says so.

A change of the list applies at once, without **Save**. The line above the
list says which one would be used now. For instance "Any
HiDock", then the microphone of the laptop, and the docking station under
"Never used": the H1 at home, the P1 at the office, the laptop without either.

**Muted in Teams.** With a USB device that has a mute button, a meeting
application can mute the device itself, and it is then silent for every
application. The app does not unmute it, which could open your microphone in
the meeting. When the microphone in use sends nothing but silence, the next
one of the list (then the Windows default) is opened next to it, within about
half a second, and the one that heard you is kept. The small window says
"HiDock P1 silent, using ...". The mute of the meeting stays as it is. This
needs a second microphone in the list. If that one is muted as well, turning
off "Sync device buttons" in the device settings of Teams keeps its mute
inside Teams. The recording of a meeting does not do this: muted there means
muted.

## When something goes wrong

**A dictation that failed is not lost.** Its recording is written to
`%APPDATA%\com.openhinotes.dictation\dictations`, with the date and time as
its name, and listed at **Dictations that did not go through** in the
Dictation tab with the reason: the server could not be reached, nothing was
heard in it, you cancelled the wait. From there it can be transcribed (the
text goes to the clipboard), deleted, or found with **Open the folder**. The
last 30 are kept, for 30 days, and one that goes through is removed. Untick
"Keep the recording on this computer" to have nothing written: a failed
recording is then kept in memory only, until the next dictation. After a
restart, a recording made with the second shortcut is transcribed in the
language of the first one. A microphone that sent nothing at all leaves no
file: there is nothing in it.

**A diagnostic log.** Start the app with the environment variable `OPENHINOTES_DICTATION_LOG` set
to `1`, for instance from PowerShell:

```powershell
$env:OPENHINOTES_DICTATION_LOG = "1"; & "$env:LOCALAPPDATA\OpenHiNotes Dictation\openhinotes-dictation.exe"
```

It then writes what it does to
`%APPDATA%\com.openhinotes.dictation\dictation.log`: each shortcut as it
arrives, which of Ctrl, Alt, Shift and Win Windows reports as down at that
moment, the kind of window the text went to, how long it waited and how it
was delivered. Never the text that was dictated, the server address or the
key: the file can be attached to a bug report as it is. Without the variable
nothing is written.

## Install

The [releases](https://github.com/ghecko/OpenHiNotes/releases) of the project
named "OpenHiNotes Dictation" hold one file per platform:

| Your computer | File |
|---|---|
| Windows, Intel or AMD processor | `OpenHiNotes-Dictation_<version>_windows-x64-setup.exe` |
| Windows on ARM (Snapdragon) | `OpenHiNotes-Dictation_<version>_windows-arm64-setup.exe` |
| Linux, Intel or AMD processor | `OpenHiNotes-Dictation_<version>_linux-x64.deb` (experimental) |
| Linux on ARM | `OpenHiNotes-Dictation_<version>_linux-arm64.deb` (experimental) |

**Windows**: run the installer. It installs for the current user only,
without administrator rights, and adds the app to the Start menu. To update,
run the installer of the newer version: settings and key are kept. To remove
the app, use Windows Settings > Apps.

- The installer is not signed. Windows SmartScreen may show "Windows
  protected your PC" the first time: check the file against the `.sha256`
  published next to it (`Get-FileHash` on the file in PowerShell gives the
  same value), then "More info" > "Run anyway".
- Uninstalling leaves your API key in the Windows Credential Manager. Remove
  it first with "Forget the saved key" in the app's Settings, or revoke the
  key in OpenHiNotes.

**Linux** (Debian, Ubuntu): `sudo apt install ./OpenHiNotes-Dictation_<version>_linux-arm64.deb`,
then start `openhinotes-dictation` with your key in the environment
(`OPENHINOTES_API_KEY=ohn_... openhinotes-dictation`). This is the build the
app is tested with outside Windows, not a finished Linux app:

- the text is not typed into the application in front, it is left in the
  clipboard for you to paste (so there is nothing to erase or to correct in
  place either);
- the key is not kept in a keyring, it is read from that variable;
- the global shortcuts only work in an X11 session, not under Wayland; the
  tray icon and the button of the small window work in both.

The files are built by the repository's "Desktop app installer" workflow when
a `desktop-v<version>` tag is pushed (see
`.github/workflows/desktop-installer.yml`), or by hand as described below.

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
2. Start the app. Its window opens on the **Server** tab: enter the server
   address and the key, then **Test connection** and **Save**.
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
| Erase what was just typed | The arrow that appears in the small window, tray menu > Erase the last dictation, or its own shortcut once set in Settings |
| Put back the terms of your vocabulary | Once turned on in Settings: its shortcut, the "A" button of the small window, or tray menu > Correct the last dictation |
| Send a recording again after a failure | Click "Kept: click to send it again" in the small window, or tray menu > Send the kept recording again |
| Record a meeting | The second round button of the small window, its shortcut once set in the Meeting tab, or tray menu > Record a meeting |
| Open the window with the settings | The gear of the small window, or the tray menu |
| Move the small window | Drag it by its text |
| Hide the small window | Its `x`. The app stays in the tray; the shortcut keeps working |
| Open the menu | Right click on the tray icon |

The small window stays above other windows and never takes the keyboard focus,
so clicking it does not move your cursor out of the application you are in.
Wait for "Recording" before speaking: a microphone takes a moment to start.

The tray icon says what the app is doing. A microphone is a dictation: dark
when idle, red while recording, amber while transcribing. Two people on red
are a meeting being recorded; a dictation in the middle of one keeps its
microphone and gains a recording dot in the corner.
A small mark against the mouse pointer shows the same thing where you are
looking: a red dot that moves with your voice while recording, a spinner
while the text is on its way, an exclamation mark for a few seconds when a
dictation failed.

## Settings

One window, four tabs. **Meeting** is described under
[Recording a meeting](#recording-a-meeting): what it sets applies at once.
**Dictation**, **Server** and **App** hold what follows and are saved with
**Save**. The window opens on the tab it was left on.

- **Microphones**: the ones to use, in order, and the ones never to be used,
  see [Which microphone](#which-microphone).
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
- **Shortcut that erases the last dictation** (optional): the same as the
  arrow of the small window, from the keyboard. See "Good to know" for what
  erasing can and cannot do.
- **Vocabulary**: speech recognition writes the terms it does not know as
  ordinary words that sound alike. Your OpenHiNotes vocabulary (Settings >
  Vocabulary on the server) lists those terms, and the server's language
  model can put them back. **When I ask**: the text is typed as it was heard;
  the shortcut of this section, the "A" button of the small window or the
  tray menu then has it checked, and the words that change are replaced where
  they were typed. That works for two minutes after the dictation, in the
  window it went into, and not after a dictation that pressed Enter. **In
  every dictation**: the check happens before the text is typed, which adds
  the model's answer time to each dictation (usually around a second for a
  short text); without an answer after 12 seconds the text is typed as heard,
  the small window says "Not corrected", and you can still ask afterwards.
  The model only says which words were misheard and for which term: the
  server makes the replacement, and only with terms of your vocabulary, so a
  correction can never add text of the model's own.
- **Text**: typed as keystrokes (default), pasted with Ctrl+V, or only copied.
  Line breaks become spaces, so a dictation never presses Enter for you
  (unless you ask for it with the second shortcut).
- **The small window** either stays on screen or stays in the tray icon.
  - *Stays on screen*, with what goes with that:
    - *as a bar* (default), or *as a bubble*: the microphone alone, where
      you drag the bar to. The bar rolls out of the bubble when the mouse
      stays on it, and by itself while there is something to read (a
      dictation in progress, its text, an error, a meeting that starts or
      was sent), then rolls back in about a second after the mouse has left.
      It never takes the keyboard focus, so the mouse is what it goes by. On
      the right half of the screen the bar rolls out towards the left: the
      microphone never moves. The rim of the bubble is red while a meeting
      is recorded, and amber when something went wrong that you have not
      read: it goes back to plain once you have had the bar open under the
      mouse for a moment (the bar goes on saying what went wrong, until the
      next dictation or until the meeting is sent). On Windows the mouse
      goes through the part of the window where nothing is drawn; on Linux
      that strip, as long as the bar, stays the window's.
    - *Show it when the app starts*: turn it off to keep only the tray icon
      until you ask for the window there.
    - *A click on the tray icon* shows or hides the small window, or starts
      and stops a dictation.
  - *Stays in the tray icon*: the bar comes out of the icon when the mouse
    stays on it, with no click (a click does it too), and goes back into it
    once the mouse has left both. It also comes out for a few seconds when
    a meeting recording starts, stops and is sent, and when a dictation
    fails. The tray icon is then what shows the state: keep it on the
    taskbar, not among the hidden icons. (Linux does not tell an app that
    the mouse is over its icon: click it, or use the tray menu.)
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
- In the Notepad of Windows 11 the text is pasted, even when the setting says
  to type it: while its spell check is on, Notepad mixes up characters that
  are typed that fast (runs of letters come out as copies of a later one, the
  end of the text as spaces). As with any pasted text, it then also sits in
  the clipboard, in place of what was there. Notepad loses presses of
  Backspace in the same way, so erasing the dictation presses Ctrl+Z once
  there instead (Ctrl+Y brings the text back), and a correction undoes the
  text and pastes it again whole.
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
- Nothing is typed, pasted or erased while Ctrl, Alt, Shift or the Windows
  key is down: with one of them down, each character would be a shortcut of
  the application in front (in a terminal, text would arrive as `^D^R^N`).
  The app waits for the keys to be let go of, and the small window says
  which ones ("Release Ctrl+Alt"). That is why the shortcuts that erase and correct act
  when you release them. After 5 seconds a dictation is left in the
  clipboard instead, and an erasure or a correction is given up (it can be
  asked again).
- A correction on request changes the text in its window the same way: it
  erases from the first word that changes to the end, then types the end
  again, with the same limits as erasing. If the text is no longer in reach
  (it only reached the clipboard), the corrected text goes to the clipboard.
  The correction needs an OpenHiNotes server recent enough to have
  `POST /api/transcriptions/oneshot/correct`, a language model configured on
  it, and at least one term in your vocabulary.
- A recording stops by itself after 5 minutes (configurable). The server
  transcribes before it answers, so long recordings mean a long wait.
- If the server cannot be reached, nothing is lost: the app tries once more by
  itself, and after that a click sends the recording again. The same holds
  when you cancel a wait that drags on. It is also written to a folder, see
  [When something goes wrong](#when-something-goes-wrong).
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
   microphones.rs  which microphone, and another one when it is silent
   audio.rs        microphone (WASAPI) -> mono -> 16 kHz WAV in memory
   api.rs          POST /api/transcriptions/oneshot  (Authorization: Bearer ohn_...)
                   POST /api/transcriptions/oneshot/correct  (vocabulary, if turned on)
   focus.rs        bring back the application that was in front, if needed
   inject.rs       type the text (SendInput), or paste, or copy; Enter if asked
   history.rs      the last texts, in memory, for the tray menu
   unsent.rs       the recordings of the dictations that failed, as files
```

`ui/` is the interface (plain HTML, CSS and JavaScript, no build step):
`index.html` is the small window, `settings.html` the form, `badge.html` the
mark next to the pointer. `tray.rs` holds the tray icon and the windows,
`widget.rs` decides where the small window is and when (bar, bubble, next to
the tray icon), `badge.rs` moves the mark, `hotkey.rs` the shortcuts, `config.rs` the settings
and the key.

The small window never moves or changes size to become a bubble, or to come
out of the tray icon: it always has the rectangle of the bar and is
see-through, and `style.css` draws the bar rolling out of the bubble
(`clip-path`) or coming out of the icon (`transform`). `widget.js` says when,
and `widget.rs` only follows: while nothing but the bubble is drawn, it cuts
the window down to the bubble's square (`SetWindowRgn`, Windows only) so that
the rest of the rectangle belongs to what is underneath. The order matters:
the whole window is given back before the bar is drawn, and cut down only
after the bar has rolled back in.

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
# ... and with a second one that takes over when the first is muted
OPENHINOTES_TEST_MIC="HiDock;Array" cargo test --test microphone -- --ignored --nocapture

# The two server calls against a real instance
OPENHINOTES_TEST_URL=https://notes.example.com OPENHINOTES_TEST_KEY=ohn_... \
  cargo test --test live_server -- --nocapture
```

Icons are generated by `scripts/make_icons.py` (needs Pillow).
