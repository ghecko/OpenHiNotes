// Recording a global shortcut in a field: click the field, press the
// combination.

const { invoke } = window.__TAURI__.core;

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

/**
 * A field listens from the moment it has the focus. Meanwhile the app lets
 * go of its own shortcuts, so a current combination can be pressed again
 * without starting anything.
 *
 * `read()` gives the shortcut the field stands for. `write(text, settled)`
 * is called with a new one (empty: none); `settled` resolves once the app
 * has its shortcuts back, for a change that is applied at once.
 */
export function captureShortcut(field, clearButton, { read, write }) {
  const IDLE = 'None: click here, then press the keys';
  const LISTENING = 'Press the keys…';
  /** What was pressed while the field listened */
  let pressed = null;
  const showHeld = (event) => {
    const modifiers = heldModifiers(event);
    // What is held so far: "Ctrl+Alt+…"
    field.placeholder = modifiers.length ? `${modifiers.join('+')}+…` : LISTENING;
  };

  field.addEventListener('focus', () => {
    pressed = null;
    field.classList.add('listening');
    field.value = '';
    field.placeholder = LISTENING;
    invoke('pause_hotkey');
  });

  field.addEventListener('blur', () => {
    field.classList.remove('listening');
    field.placeholder = IDLE;
    const next = pressed;
    pressed = null;
    field.value = next ?? read();
    const settled = invoke('resume_hotkey').catch(() => {});
    if (next !== null) write(next, settled);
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
    pressed = [...heldModifiers(event), keyName(event.code)].join('+');
    field.blur();
  });

  field.addEventListener('keyup', (event) => {
    if (field.classList.contains('listening')) showHeld(event);
  });

  clearButton.addEventListener('click', () => {
    field.value = '';
    write('', Promise.resolve());
  });
}
