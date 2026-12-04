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
  secondHotkey: $('second-hotkey'),
  secondLanguage: $('second-language'),
  secondSend: $('second-send'),
  correction: $('correction'),
  correctHotkey: $('correct-hotkey'),
  eraseHotkey: $('erase-hotkey'),
  trailingSpace: $('trailing-space'),
  showAtStartup: $('show-at-startup'),
  pointerBadge: $('pointer-badge'),
  pointerBadgePosition: $('pointer-badge-position'),
  pointerBadgeSize: $('pointer-badge-size'),
  autostart: $('autostart'),
};

let hasSavedKey = false;
/** The shortcuts the form holds. A field shows its own, or "Press the keys…" while it listens. */
const hotkeys = { main: '', second: '', correct: '', erase: '' };

// The second shortcut offers the same languages as the first, after "Same as the first shortcut"
for (const option of fields.language.options) {
  fields.secondLanguage.add(new Option(option.text, option.value));
}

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
  hotkeys.main = s.hotkey;
  hotkeys.second = s.second_hotkey;
  hotkeys.correct = s.correct_hotkey;
  hotkeys.erase = s.erase_hotkey;
  fields.hotkey.value = hotkeys.main;
  fields.secondHotkey.value = hotkeys.second;
  fields.correctHotkey.value = hotkeys.correct;
  fields.eraseHotkey.value = hotkeys.erase;
  fields.correction.value = s.correction;
  const notActive = (shortcut, active) =>
    shortcut && !active ? `${shortcut} is not active: another application already uses it. Choose another shortcut.` : '';
  say($('hotkey-warning'), notActive(s.hotkey, view.hotkey_active), 'warning');
  say($('second-hotkey-warning'), notActive(s.second_hotkey, view.second_hotkey_active), 'warning');
  say($('correct-hotkey-warning'), notActive(s.correct_hotkey, view.correct_hotkey_active), 'warning');
  say($('erase-hotkey-warning'), notActive(s.erase_hotkey, view.erase_hotkey_active), 'warning');
  setSelect(fields.secondLanguage, s.second_language, s.second_language);
  fields.secondSend.checked = s.second_send;
  setRadio('hotkey-mode', s.hotkey_mode);
  setRadio('output', s.output);
  setRadio('tray-click', s.tray_click);
  fields.trailingSpace.checked = s.trailing_space;
  fields.showAtStartup.checked = s.show_at_startup;
  fields.pointerBadge.checked = s.pointer_badge;
  fields.pointerBadgePosition.value = s.pointer_badge_position;
  fields.pointerBadgeSize.value = s.pointer_badge_size;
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
      hotkey: hotkeys.main,
      hotkey_mode: radio('hotkey-mode') || 'toggle',
      second_hotkey: hotkeys.second,
      second_language: fields.secondLanguage.value,
      second_send: fields.secondSend.checked,
      correction: fields.correction.value || 'off',
      correct_hotkey: hotkeys.correct,
      erase_hotkey: hotkeys.erase,
      output: radio('output') || 'type',
      tray_click: radio('tray-click') || 'widget',
      max_seconds: Number(fields.maxSeconds.value) || 300,
      trailing_space: fields.trailingSpace.checked,
      show_at_startup: fields.showAtStartup.checked,
      pointer_badge: fields.pointerBadge.checked,
      pointer_badge_position: fields.pointerBadgePosition.value || 'corner',
      pointer_badge_size: fields.pointerBadgeSize.value || 'medium',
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

// A field listens from the moment it has the focus. Meanwhile the app lets
// go of its own shortcuts, so a current combination can be pressed again
// without starting a dictation.
function captureShortcut(field, clearButton, slot) {
  const IDLE = 'None: click here, then press the keys';
  const LISTENING = 'Press the keys…';
  const showHeld = (event) => {
    const modifiers = heldModifiers(event);
    // What is held so far: "Ctrl+Alt+…"
    field.placeholder = modifiers.length ? `${modifiers.join('+')}+…` : LISTENING;
  };

  field.addEventListener('focus', () => {
    field.classList.add('listening');
    field.value = '';
    field.placeholder = LISTENING;
    invoke('pause_hotkey');
  });

  field.addEventListener('blur', () => {
    field.classList.remove('listening');
    field.placeholder = IDLE;
    field.value = hotkeys[slot];
    invoke('resume_hotkey');
  });

  field.addEventListener('keydown', (event) => {
    if (event.key === 'Tab') return; // keep keyboard navigation working
    event.preventDefault();
    if (event.key === 'Escape') {
      field.blur();
      return;
    }
    if (MODIFIER_KEYS.has(event.key) || !event.code) {
      showHeld(event);
      return;
    }
    hotkeys[slot] = [...heldModifiers(event), keyName(event.code)].join('+');
    field.blur();
  });

  field.addEventListener('keyup', (event) => {
    if (field.classList.contains('listening')) showHeld(event);
  });

  clearButton.addEventListener('click', () => {
    hotkeys[slot] = '';
    field.value = '';
  });
}

captureShortcut(fields.hotkey, $('hotkey-clear'), 'main');
captureShortcut(fields.secondHotkey, $('second-hotkey-clear'), 'second');
captureShortcut(fields.correctHotkey, $('correct-hotkey-clear'), 'correct');
captureShortcut(fields.eraseHotkey, $('erase-hotkey-clear'), 'erase');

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

// The mark shows against the pointer as soon as one of its settings changes,
// so a size or a position is judged on the spot, saved or not.
function previewBadge() {
  invoke('preview_badge', {
    enabled: fields.pointerBadge.checked,
    position: fields.pointerBadgePosition.value || 'corner',
    size: fields.pointerBadgeSize.value || 'medium',
  });
}
for (const field of [fields.pointerBadge, fields.pointerBadgePosition, fields.pointerBadgeSize]) {
  field.addEventListener('change', previewBadge);
}

$('close').addEventListener('click', () => invoke('close_settings'));
fields.microphone.addEventListener('focus', loadMicrophones);

invoke('get_settings').then(show);
loadMicrophones();
