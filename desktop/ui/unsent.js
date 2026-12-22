// The dictations that did not go through (Dictation tab), and the buttons
// that open a folder of recordings. What is done here applies at once.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const list = $('unsent');
const result = $('unsent-result');
let status = null;
let drawn = '';
/** The recording whose "Delete" was clicked once and waits for the second click */
let confirming = null;
/** The one sent from here, until the app is done with it */
let sending = null;

function say(text, kind) {
  result.textContent = text;
  result.dataset.kind = kind;
}

/** "Dictation-2026-12-22-093005.wav" as a date and a time. */
function when(file) {
  const parts = /(\d{4})-(\d\d)-(\d\d)-(\d\d)(\d\d)(\d\d)/.exec(file);
  if (!parts) return file;
  const [year, month, day, hour, minute, second] = parts.slice(1).map(Number);
  return new Date(year, month - 1, day, hour, minute, second).toLocaleString();
}

function duration(seconds) {
  const whole = Math.max(1, Math.round(seconds));
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, '0')}`;
}

function button(text, action, disabled) {
  const element = document.createElement('button');
  element.type = 'button';
  element.className = 'link';
  element.textContent = text;
  element.disabled = disabled;
  element.addEventListener('click', action);
  return element;
}

async function send(entry) {
  say('', '');
  sending = entry.file;
  try {
    await invoke('unsent_send', { file: entry.file });
  } catch (error) {
    sending = null;
    say(String(error), 'error');
  }
}

async function discard(entry) {
  if (confirming !== entry.file) {
    // It cannot be brought back: two clicks
    confirming = entry.file;
    render();
    setTimeout(() => {
      if (confirming !== entry.file) return;
      confirming = null;
      render();
    }, 4000);
    return;
  }
  confirming = null;
  try {
    await invoke('unsent_discard', { file: entry.file });
  } catch (error) {
    say(String(error), 'error');
  }
}

function render() {
  const busy = status.phase !== 'idle';
  const signature = JSON.stringify([status.unsent, busy, confirming, sending]);
  if (signature === drawn) return;
  drawn = signature;
  $('unsent-none').hidden = status.unsent.length > 0;
  list.replaceChildren(
    ...status.unsent.map((entry) => {
      const item = document.createElement('li');
      const name = document.createElement('span');
      name.className = 'file';
      name.textContent = `${when(entry.file)} \u00b7 ${duration(entry.seconds)}`;
      name.title = entry.file;
      const state = document.createElement('span');
      state.className = 'state';
      state.textContent = busy && sending === entry.file ? 'Transcribing\u2026' : entry.reason || 'From an earlier session';
      const actions = document.createElement('span');
      actions.className = 'actions';
      actions.append(
        button('Transcribe', () => send(entry), busy),
        button(confirming === entry.file ? 'Really delete?' : 'Delete', () => discard(entry), busy),
      );
      item.append(name, state, actions);
      return item;
    }),
  );
}

function onStatus(next) {
  status = next;
  if (sending && status.phase === 'idle') {
    // Its file is gone once its text is there
    if (status.unsent.some((entry) => entry.file === sending)) say(status.message || 'Not transcribed', 'error');
    else say('Transcribed: the text is in the clipboard', 'ok');
    sending = null;
  }
  render();
}

for (const opener of document.querySelectorAll('[data-open-folder]')) {
  opener.addEventListener('click', async () => {
    try {
      await invoke('open_folder', { which: opener.dataset.openFolder });
    } catch (error) {
      say(String(error), 'error');
    }
  });
}

listen('status', (event) => onStatus(event.payload));
invoke('get_status').then((current) => {
  if (!status) onStatus(current);
});
