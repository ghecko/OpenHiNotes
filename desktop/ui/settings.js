// The tabs that hold settings: Dictation, Server, App. What they show is
// saved with the Save button; the Meeting tab (meeting.js) applies its changes
// at once. The API key only ever goes from this form to the app: what comes
// back is the first characters of the saved key, to recognise it.

import { captureShortcut } from './shortcut.js';
import { currentTab } from './tabs.js';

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

/** Where the shape of the small window is kept while it lives in the tray icon */
const SHAPE_KEY = 'widget-shape';
let hasSavedKey = false;
/** The shortcuts the form holds. A field shows its own, or "Press the keys…" while it listens. */
const hotkeys = { main: '', second: '', correct: '', erase: '' };
/** Something in the form differs from what is saved */
let unsaved = false;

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

/** Save has nothing to do on the Meeting tab, unless another tab was changed. */
function renderFooter() {
  const nothingToSave = currentTab() === 'meeting' && !unsaved;
  $('save').hidden = nothingToSave;
  $('live-note').hidden = !nothingToSave;
}

const NOT_SAVED = 'Not saved yet';

function setUnsaved(value) {
  const result = $('save-result');
  if (value && !unsaved) say(result, NOT_SAVED, 'warning');
  if (!value && result.textContent === NOT_SAVED) say(result, '');
  unsaved = value;
  renderFooter();
}

/** What goes with a window that stays on screen (its shape, whether it is
 *  there at startup, what a click on the tray icon does) is only offered for
 *  one; the bar that lives in the tray icon has none of it. */
function renderWidgetChoices() {
  const inTray = radio('widget-where') === 'tray';
  $('on-screen').hidden = inTray;
  $('in-tray').hidden = !inTray;
  $('bubble-hint').hidden = radio('widget-shape') !== 'bubble';
}

/** The three ways the small window stays out of the way, as the two questions the form asks. */
function widgetStyle() {
  if (radio('widget-where') === 'tray') return 'hover';
  return radio('widget-shape') === 'bubble' ? 'bubble' : 'bar';
}

function setWidgetStyle(style) {
  setRadio('widget-where', style === 'hover' ? 'tray' : 'screen');
  // In the tray icon it has no shape: the one it would have on screen is kept for a change of mind
  if (style !== 'hover') localStorage.setItem(SHAPE_KEY, style);
  setRadio('widget-shape', style === 'hover' ? localStorage.getItem(SHAPE_KEY) || 'bar' : style);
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
  setWidgetStyle(s.widget_style);
  setRadio('tray-click', s.tray_click);
  fields.trailingSpace.checked = s.trailing_space;
  fields.showAtStartup.checked = s.show_at_startup;
  renderWidgetChoices();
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
      widget_style: widgetStyle(),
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
    text += check.identity.scopes.includes('record')
      ? ' It may also add meeting recordings to your account.'
      : ' It may not add meeting recordings to your account: to record meetings, create a key with "May add recordings to my account".';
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
    // The form shows what is saved again
    setUnsaved(false);
    say($('test-result'), 'The saved key was removed from this computer. Revoke it in OpenHiNotes if it is no longer needed.');
  } catch (error) {
    say($('test-result'), String(error), 'error');
  }
});

// The four shortcuts of the form: kept here until Save
for (const [slot, field, clear] of [
  ['main', fields.hotkey, $('hotkey-clear')],
  ['second', fields.secondHotkey, $('second-hotkey-clear')],
  ['correct', fields.correctHotkey, $('correct-hotkey-clear')],
  ['erase', fields.eraseHotkey, $('erase-hotkey-clear')],
]) {
  captureShortcut(field, clear, {
    read: () => hotkeys[slot],
    write: (text) => {
      if (hotkeys[slot] !== text) setUnsaved(true);
      hotkeys[slot] = text;
    },
  });
}

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  const result = $('save-result');
  $('save').disabled = true;
  say(result, '');
  try {
    show(await invoke('save_settings', { form: collect() }));
    setUnsaved(false);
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

// Anything typed, ticked or chosen in one of the three tabs
for (const panel of ['panel-dictation', 'panel-server', 'panel-app']) {
  $(panel).addEventListener('input', () => setUnsaved(true));
  $(panel).addEventListener('change', () => setUnsaved(true));
}
document.addEventListener('tab', renderFooter);

for (const choice of document.querySelectorAll('input[name="widget-where"], input[name="widget-shape"]')) {
  choice.addEventListener('change', renderWidgetChoices);
}
$('close').addEventListener('click', () => invoke('close_settings'));
fields.microphone.addEventListener('focus', loadMicrophones);

invoke('get_settings').then(show);
loadMicrophones();
renderFooter();
