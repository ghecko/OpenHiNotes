// The Settings window. The API key only ever goes from this form to the app:
// what comes back is the first characters of the saved key, to recognise it.

const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
const form = $('form');
const fields = {
  serverUrl: $('server-url'),
  apiKey: $('api-key'),
  microphone: $('microphone'),
  language: $('language'),
  maxSeconds: $('max-seconds'),
  hotkey: $('hotkey'),
  trailingSpace: $('trailing-space'),
  showAtStartup: $('show-at-startup'),
  autostart: $('autostart'),
};

let hasSavedKey = false;

const radio = (name) => form.querySelector(`input[name="${name}"]:checked`)?.value;
function setRadio(name, value) {
  const input = form.querySelector(`input[name="${name}"][value="${value}"]`);
  if (input) input.checked = true;
}

/** Select `value`, adding it as an option if the list does not have it. */
function setSelect(select, value, label) {
  const wanted = String(value);
  if (![...select.options].some((option) => option.value === wanted)) {
    select.add(new Option(label ?? wanted, wanted));
  }
  select.value = wanted;
}

function say(element, text, kind) {
  element.textContent = text || '';
  element.dataset.kind = text ? kind || 'info' : '';
}

function show(view) {
  const s = view.settings;
  fields.serverUrl.value = s.server_url;
  fields.apiKey.value = '';
  fields.microphone.value = s.microphone;
  setSelect(fields.language, s.language, s.language);
  setSelect(fields.maxSeconds, s.max_seconds, `${s.max_seconds} seconds`);
  fields.hotkey.value = s.hotkey;
  setRadio('hotkey-mode', s.hotkey_mode);
  setRadio('output', s.output);
  setRadio('tray-click', s.tray_click);
  fields.trailingSpace.checked = s.trailing_space;
  fields.showAtStartup.checked = s.show_at_startup;
  fields.autostart.checked = view.autostart;

  hasSavedKey = Boolean(view.key_hint);
  fields.apiKey.placeholder = hasSavedKey ? `${view.key_hint} (saved, leave empty to keep it)` : 'ohn_…';
  $('forget').hidden = !hasSavedKey;
  $('version').textContent = `Version ${view.version}`;
}

function collect() {
  return {
    settings: {
      server_url: fields.serverUrl.value,
      microphone: fields.microphone.value,
      language: fields.language.value,
      hotkey: fields.hotkey.value,
      hotkey_mode: radio('hotkey-mode') || 'toggle',
      output: radio('output') || 'type',
      tray_click: radio('tray-click') || 'widget',
      max_seconds: Number(fields.maxSeconds.value) || 300,
      trailing_space: fields.trailingSpace.checked,
      show_at_startup: fields.showAtStartup.checked,
    },
    api_key: fields.apiKey.value,
    autostart: fields.autostart.checked,
  };
}

/** The server sends UTC times without a zone suffix. */
function serverDate(value) {
  return new Date(/(Z|[+-]\d{2}:?\d{2})$/i.test(value) ? value : `${value}Z`);
}

async function loadMicrophones() {
  const list = $('microphones');
  try {
    const devices = await invoke('list_microphones');
    list.replaceChildren(
      ...devices.map((device) => new Option(device.is_default ? `${device.name} (Windows default)` : device.name, device.name)),
    );
  } catch {
    list.replaceChildren();
  }
}

$('test').addEventListener('click', async () => {
  const button = $('test');
  const result = $('test-result');
  button.disabled = true;
  say(result, 'Connecting…');
  try {
    const check = await invoke('test_connection', { serverUrl: fields.serverUrl.value, apiKey: fields.apiKey.value });
    const who = check.identity.user_display_name || check.identity.user_email;
    let text = `Connected to ${check.server_url} as ${who}, with the key "${check.identity.name}".`;
    if (check.identity.expires_at) {
      text += ` The key expires on ${serverDate(check.identity.expires_at).toLocaleDateString()}.`;
    }
    if (check.cleartext) {
      text += ' Warning: this address is not https, so the key and your recordings travel unencrypted.';
    }
    say(result, text, check.cleartext ? 'warning' : 'ok');
  } catch (error) {
    say(result, String(error), 'error');
  } finally {
    button.disabled = false;
  }
});

$('forget').addEventListener('click', async () => {
  try {
    show(await invoke('forget_api_key'));
    say($('test-result'), 'The saved key was removed from this computer. Revoke it in OpenHiNotes if it is no longer needed.');
  } catch (error) {
    say($('test-result'), String(error), 'error');
  }
});

// Shortcut capture: click the field, press the combination.
const MODIFIER_KEYS = new Set(['Control', 'Alt', 'Shift', 'Meta', 'AltGraph']);

function keyName(code) {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return letter[1];
  const digit = /^Digit([0-9])$/.exec(code);
  if (digit) return digit[1];
  return code;
}

fields.hotkey.addEventListener('keydown', (event) => {
  if (event.key === 'Tab') return; // keep keyboard navigation working
  event.preventDefault();
  if (event.key === 'Escape') {
    fields.hotkey.blur();
    return;
  }
  if (!event.ctrlKey && !event.altKey && !event.metaKey && (event.key === 'Backspace' || event.key === 'Delete')) {
    fields.hotkey.value = '';
    return;
  }
  if (MODIFIER_KEYS.has(event.key) || !event.code) return;
  const parts = [];
  if (event.ctrlKey) parts.push('Ctrl');
  if (event.altKey) parts.push('Alt');
  if (event.shiftKey) parts.push('Shift');
  if (event.metaKey) parts.push('Super');
  parts.push(keyName(event.code));
  fields.hotkey.value = parts.join('+');
});

$('hotkey-clear').addEventListener('click', () => {
  fields.hotkey.value = '';
});

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  const result = $('save-result');
  $('save').disabled = true;
  say(result, '');
  try {
    show(await invoke('save_settings', { form: collect() }));
    say(result, 'Saved', 'ok');
  } catch (error) {
    say(result, String(error), 'error');
  } finally {
    $('save').disabled = false;
  }
});

$('close').addEventListener('click', () => invoke('close_settings'));
fields.microphone.addEventListener('focus', loadMicrophones);

invoke('get_settings').then(show);
loadMicrophones();
