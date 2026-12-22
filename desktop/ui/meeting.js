// The Meeting tab: which devices are recorded, their levels, start and stop,
// the recordings that are not on the server yet, and the shortcut. Everything
// here applies at once, there is nothing to save.

import { captureShortcut } from './shortcut.js';
import { currentTab } from './tabs.js';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const panel = $('panel-meeting');
const tabButton = $('tab-meeting');
const record = $('record');
const clockLine = $('clock');
const message = $('meeting-message');
const keepAudio = $('keep-audio');
const waitingBlock = $('waiting-block');
const waitingList = $('waiting');
const sendAgain = $('send-again');
const hotkey = $('meeting-hotkey');
const hotkeyWarning = $('meeting-hotkey-warning');

/** What the output is set to when every output is recorded at once. */
const EVERY_OUTPUT = '*';
/** What no device in particular means, for each source. */
const BY_DEFAULT = {
  output: 'Windows default, followed when it changes',
  microphone: 'Automatic: your list (Dictation tab), or default',
};

/** The two sources, in the order the app counts them. */
const SOURCES = [
  {
    key: 'output',
    select: $('meeting-output'),
    level: $('meeting-output-level'),
    note: $('meeting-output-note'),
    shown: 0,
  },
  {
    key: 'microphone',
    select: $('meeting-microphone'),
    level: $('meeting-microphone-level'),
    note: $('meeting-microphone-note'),
    shown: 0,
  },
];

let status = null;
/** What the system offers, as last listed: { output: [...], microphone: [...] } */
let devices = { output: [], microphone: [] };
/** The recording whose "Delete" was clicked once and waits for the second click */
let confirming = null;
/** The lists the selects were built from, to rebuild them only when they change */
const built = { output: '', microphone: '' };
/** Whether the app was told that this tab is on show */
let watched = false;
/** Why the shortcut that was just pressed could not be taken */
let hotkeyError = '';

function clock(seconds) {
  const whole = Math.floor(seconds);
  const pad = (n) => String(n).padStart(2, '0');
  const hours = Math.floor(whole / 3600);
  const minutes = Math.floor((whole % 3600) / 60);
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(whole % 60)}` : `${minutes}:${pad(whole % 60)}`;
}

/** Whether the device in use is the one that was asked for. */
function matches(device, preferred) {
  return !preferred || device === preferred || device.toLowerCase().includes(preferred.toLowerCase());
}

/** Fill a select with its automatic choices, the devices, and the preferred one when it is not plugged in. */
function buildSelect(source, preferred) {
  const list = devices[source.key];
  const signature = JSON.stringify([list, preferred]);
  // Rebuilding a list that is open closes it under the mouse
  if (signature === built[source.key] || document.activeElement === source.select) return;
  built[source.key] = signature;
  const options = [];
  if (source.key === 'output') {
    // A meeting application plays where it was told to, often not the default output
    options.push(new Option('Every output at once (recommended)', EVERY_OUTPUT));
  }
  options.push(new Option(BY_DEFAULT[source.key], ''));
  for (const device of list) {
    options.push(new Option(device.is_default ? `${device.name} (default)` : device.name, device.name));
  }
  if (preferred && preferred !== EVERY_OUTPUT && !list.some((device) => device.name === preferred)) {
    const found = list.some((device) => matches(device.name, preferred));
    options.push(new Option(found ? `Any device named "${preferred}"` : `${preferred} (not there)`, preferred));
  }
  source.select.replaceChildren(...options);
  source.select.value = preferred;
}

/** What to say under the output when every output is recorded. */
function describeEveryOutput(view) {
  if (view.open === 0) {
    if (view.note) return [view.note, 'error'];
    return [view.switching ? 'Opening the outputs…' : '', ''];
  }
  if (!view.device) {
    const outputs = view.open === 1 ? '1 output' : `${view.open} outputs`;
    return [`Listening to ${outputs}. Nothing is playing right now.`, ''];
  }
  if (view.device.includes(', ')) {
    // The same call on two outputs would be recorded twice, one a little late
    return [
      `Sound is coming from ${view.device}. If they play the same thing, pick one of them in the list: it would be recorded twice.`,
      '',
    ];
  }
  return [`Sound is coming from ${view.device}.`, ''];
}

function describe(view, index) {
  if (index === 0 && !status.can_record_output) {
    return ['Recording what the computer plays needs Windows for now: only the microphone is recorded.', 'warning'];
  }
  if (!status.listening) return ['', ''];
  if (index === 0 && view.preferred === EVERY_OUTPUT) return describeEveryOutput(view);
  if (view.note && !view.device) return [view.note, 'error'];
  if (view.switching && !view.device) return ['Opening the device…', ''];
  if (!view.device) return ['', ''];
  // The device in use goes on until the other one has started
  if (view.switching) return [`Changing device, still on ${view.device}…`, ''];
  if (view.note) return [`${view.note}. Still on ${view.device}.`, 'warning'];
  if (!matches(view.device, view.preferred)) return [`${view.preferred} is not there: using ${view.device}.`, 'warning'];
  const using = view.preferred ? '' : `Using ${view.device}. `;
  // A loopback delivers nothing while nothing plays: say so, it looks like a fault otherwise
  if (index === 0 && !view.heard) return [`${using}Nothing is playing right now.`, ''];
  if (index === 1 && !view.heard) return [`${using}No sound is coming from this microphone.`, 'warning'];
  return [using, ''];
}

function renderWaiting() {
  const waiting = status.waiting;
  waitingBlock.hidden = waiting.length === 0;
  waitingList.replaceChildren(
    ...waiting.map((entry) => {
      const item = document.createElement('li');
      const name = document.createElement('span');
      name.className = 'file';
      name.textContent = `${entry.file} · ${entry.megabytes.toFixed(1)} MB`;
      const state = document.createElement('span');
      state.className = 'state';
      const sending = status.sending === entry.file;
      state.textContent = sending ? 'Sending…' : entry.error || (status.recording ? 'Sent when the recording ends' : 'Waiting');
      if (entry.error && !sending) state.dataset.kind = 'error';
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'link';
      remove.disabled = sending;
      // A recording that was never sent cannot be brought back: two clicks
      const asked = confirming === entry.file;
      remove.textContent = asked ? 'Really delete?' : 'Delete';
      remove.addEventListener('click', () => {
        if (asked) {
          invoke('meeting_discard', { file: entry.file });
          return;
        }
        confirming = entry.file;
        renderWaiting();
        setTimeout(() => {
          if (confirming === entry.file) {
            confirming = null;
            renderWaiting();
          }
        }, 4000);
      });
      item.append(name, state, remove);
      return item;
    }),
  );
  sendAgain.hidden = !waiting.some((entry) => entry.error) || Boolean(status.sending) || status.recording;
}

function renderHotkey() {
  // While the field listens it shows what is being pressed
  if (document.activeElement !== hotkey) hotkey.value = status.hotkey;
  const taken =
    status.hotkey && !status.hotkey_active
      ? `${status.hotkey} is not active: another application already uses it. Choose another shortcut.`
      : '';
  hotkeyWarning.textContent = hotkeyError || taken;
  hotkeyWarning.dataset.kind = hotkeyError ? 'error' : 'warning';
}

function render(next) {
  status = next;
  // The tab says that a recording is running, whichever tab is on show
  tabButton.dataset.recording = String(status.recording);
  panel.dataset.recording = String(status.recording);
  record.textContent = status.recording ? 'Stop and send' : 'Start recording';
  clockLine.textContent = clock(status.seconds);
  clockLine.hidden = !status.recording;
  message.textContent = status.message || '';
  message.dataset.kind = status.is_error ? 'error' : 'ok';
  $('meeting-setup-hint').hidden = status.configured;
  $('meeting-key-hint').hidden = !status.configured || status.key_can_record !== false;
  keepAudio.checked = status.keep_audio;

  SOURCES.forEach((source, index) => {
    const view = status.sources[index];
    buildSelect(source, view.preferred);
    source.select.disabled = index === 0 && !status.can_record_output;
    const [text, kind] = describe(view, index);
    source.note.textContent = text;
    source.note.dataset.kind = kind;
    // Fall slowly, so a word is seen and not only its loudest instant
    source.shown = Math.max(view.level, source.shown * 0.75);
    if (!status.listening) source.shown = 0;
    source.level.style.width = `${Math.round(Math.sqrt(source.shown) * 100)}%`;
  });
  // Picked once and forgotten, a device by name is not the one of the next place
  $('meeting-microphone-fixed').hidden = !status.sources[1].preferred;
  renderWaiting();
  renderHotkey();
}

async function listDevices() {
  if (!watched) return;
  try {
    devices = await invoke('meeting_devices');
    if (status) render(status);
  } catch {
    // The lists stay as they were
  }
}

/** The levels are live while this tab can be seen, and only then: the app lets go of the microphone otherwise. */
function watch() {
  const wanted = currentTab() === 'meeting' && document.visibilityState === 'visible';
  if (wanted === watched) return;
  watched = wanted;
  invoke('meeting_watch', { watched });
  if (watched) listDevices();
}

record.addEventListener('click', () => invoke('meeting_toggle'));
keepAudio.addEventListener('change', () => invoke('meeting_keep_audio', { keep: keepAudio.checked }));
sendAgain.addEventListener('click', () => invoke('meeting_send_again'));
for (const source of SOURCES) {
  source.select.addEventListener('change', () => {
    invoke('meeting_use_device', { source: source.key, device: source.select.value });
    source.select.blur();
  });
}

captureShortcut(hotkey, $('meeting-hotkey-clear'), {
  read: () => status?.hotkey ?? '',
  write: async (text, settled) => {
    await settled;
    try {
      await invoke('meeting_set_hotkey', { hotkey: text });
      hotkeyError = '';
    } catch (error) {
      hotkeyError = String(error);
    }
    // The shortcut in use, new or still the old one
    render(await invoke('meeting_status'));
  },
});

// A new try: what was wrong with the last one no longer matters
hotkey.addEventListener('focus', () => {
  hotkeyError = '';
  if (status) renderHotkey();
});

listen('meeting', (event) => render(event.payload));
document.addEventListener('tab', watch);
document.addEventListener('visibilitychange', watch);
window.addEventListener('focus', listDevices);
// A headset switched on shows up in the lists without reopening the window
setInterval(listDevices, 4000);

(async () => {
  render(await invoke('meeting_status'));
  watch();
})();
