// The meeting window: which devices are recorded, their levels, start and
// stop, and the recordings that are not on the server yet.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const record = $('record');
const clockLine = $('clock');
const message = $('message');
const keepAudio = $('keep-audio');
const waitingBlock = $('waiting-block');
const waitingList = $('waiting');
const sendAgain = $('send-again');

/** The two sources, in the order the app counts them. */
const SOURCES = [
  {
    key: 'output',
    select: $('output'),
    level: $('output-level'),
    note: $('output-note'),
    byDefault: 'Windows default, followed when it changes',
    shown: 0,
  },
  {
    key: 'microphone',
    select: $('microphone'),
    level: $('microphone-level'),
    note: $('microphone-note'),
    byDefault: 'Windows default, followed when it changes',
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

/** Fill a select with the default choice, the devices, and the preferred one when it is not plugged in. */
function buildSelect(source, preferred) {
  const list = devices[source.key];
  const signature = JSON.stringify([list, preferred]);
  // Rebuilding a list that is open closes it under the mouse
  if (signature === built[source.key] || document.activeElement === source.select) return;
  built[source.key] = signature;
  source.select.replaceChildren(new Option(source.byDefault, ''));
  for (const device of list) {
    source.select.add(new Option(device.is_default ? `${device.name} (default)` : device.name, device.name));
  }
  if (preferred && !list.some((device) => device.name === preferred)) {
    const found = list.some((device) => matches(device.name, preferred));
    source.select.add(new Option(found ? `Any device named "${preferred}"` : `${preferred} (not there)`, preferred));
  }
  source.select.value = preferred;
}

function describe(source, view, index) {
  if (index === 0 && !status.can_record_output) {
    return ['Recording what the computer plays needs Windows for now: only the microphone is recorded.', 'warning'];
  }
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

function render(next) {
  status = next;
  document.body.dataset.recording = String(status.recording);
  record.textContent = status.recording ? 'Stop and send' : 'Start recording';
  clockLine.textContent = clock(status.seconds);
  clockLine.hidden = !status.recording;
  message.textContent = status.message || '';
  message.dataset.kind = status.is_error ? 'error' : 'ok';
  $('setup-hint').hidden = status.configured;
  $('key-hint').hidden = !status.configured || status.key_can_record !== false;
  keepAudio.checked = status.keep_audio;

  SOURCES.forEach((source, index) => {
    const view = status.sources[index];
    buildSelect(source, view.preferred);
    source.select.disabled = index === 0 && !status.can_record_output;
    const [text, kind] = describe(source, view, index);
    source.note.textContent = text;
    source.note.dataset.kind = kind;
    // Fall slowly, so a word is seen and not only its loudest instant
    source.shown = Math.max(view.level, source.shown * 0.75);
    if (!status.listening) source.shown = 0;
    source.level.style.width = `${Math.round(Math.sqrt(source.shown) * 100)}%`;
  });
  renderWaiting();
}

async function listDevices() {
  try {
    devices = await invoke('meeting_devices');
    if (status) render(status);
  } catch {
    // The lists stay as they were
  }
}

record.addEventListener('click', () => invoke('meeting_toggle'));
keepAudio.addEventListener('change', () => invoke('meeting_keep_audio', { keep: keepAudio.checked }));
sendAgain.addEventListener('click', () => invoke('meeting_send_again'));
$('form').addEventListener('submit', (event) => event.preventDefault());
for (const source of SOURCES) {
  source.select.addEventListener('change', () => {
    invoke('meeting_use_device', { source: source.key, device: source.select.value });
    source.select.blur();
  });
}

listen('meeting', (event) => render(event.payload));
window.addEventListener('focus', listDevices);
// A headset switched on shows up in the lists without reopening the window
setInterval(listDevices, 4000);

(async () => {
  await invoke('meeting_window', { open: true });
  render(await invoke('meeting_status'));
  await listDevices();
})();
