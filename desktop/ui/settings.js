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
  pointerBadge: $('pointer-badge'),
  pointerBadgePosition: $('pointer-badge-position'),
  autostart: $('autostart'),
};

let hasSavedKey = false;
/** The shortcut the form holds. The field shows it, or "Press the keys…" while it listens. */
let hotkey = '';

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
  hotkey = s.hotkey;
  fields.hotkey.value = hotkey;
  say(
    $('hotkey-warning'),
    hotkey && !view.hotkey_active
      ? `${hotkey} is not active: another application already uses it. Choose another shortcut.`
      : '',
    'warning',
  );
  setRadio('hotkey-mode', s.hotkey_mode);
  setRadio('output', s.output);
  setRadio('tray-click', s.tray_click);
  fields.trailingSpace.checked = s.trailing_space;
  fields.showAtStartup.checked = s.show_at_startup;
  fields.pointerBadge.checked = s.pointer_badge;
  fields.pointerBadgePosition.value = s.pointer_badge_position;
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
      hotkey,
      hotkey_mode: radio('hotkey-mode') || 'toggle',
      output: radio('output') || 'type',
      tray_click: radio('tray-click') || 'widget',
      max_seconds: Number(fields.maxSeconds.value) || 300,
      trailing_space: fields.trailingSpace.checked,
      show_at_startup: fields.showAtStartup.checked,
      pointer_badge: fields.pointerBadge.checked,
      pointer_badge_position: fields.pointerBadgePosition.value || 'above',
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

function heldModifiers(event) {
  const parts = [];
  if (event.ctrlKey) parts.push('Ctrl');
  if (event.altKey) parts.push('Alt');
  if (event.shiftKey) parts.push('Shift');
  if (event.metaKey) parts.push('Super');
  return parts;
}

// The field listens from the moment it has the focus. Meanwhile the app lets
// go of its own shortcut, so the current combination can be pressed again
// without starting a dictation.
fields.hotkey.addEventListener('focus', () => {
  fields.hotkey.classList.add('listening');
  fields.hotkey.value = '';
  fields.hotkey.placeholder = 'Press the keys…';
  invoke('pause_hotkey');
});

fields.hotkey.addEventListener('blur', () => {
  fields.hotkey.classList.remove('listening');
  fields.hotkey.placeholder = 'None: click here, then press the keys';
  fields.hotkey.value = hotkey;
  invoke('resume_hotkey');
});

fields.hotkey.addEventListener('keydown', (event) => {
  if (event.key === 'Tab') return; // keep keyboard navigation working
  event.preventDefault();
  if (event.key === 'Escape') {
    fields.hotkey.blur();
    return;
  }
  const modifiers = heldModifiers(event);
  if (MODIFIER_KEYS.has(event.key) || !event.code) {
    // Show what is held so far: "Ctrl+Alt+…"
    fields.hotkey.placeholder = modifiers.length ? `${modifiers.join('+')}+…` : 'Press the keys…';
    return;
  }
  hotkey = [...modifiers, keyName(event.code)].join('+');
  fields.hotkey.blur();
});

fields.hotkey.addEventListener('keyup', (event) => {
  if (!fields.hotkey.classList.contains('listening')) return;
  const modifiers = heldModifiers(event);
  fields.hotkey.placeholder = modifiers.length ? `${modifiers.join('+')}+…` : 'Press the keys…';
});

$('hotkey-clear').addEventListener('click', () => {
  hotkey = '';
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
