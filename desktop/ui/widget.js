// The small always-on-top window: one button, one line of state.
// It never takes the keyboard focus, so everything here is mouse only.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const body = document.body;
const mic = document.getElementById('mic');
const grip = document.getElementById('grip');
const title = document.getElementById('title');
const detail = document.getElementById('detail');
const meterFill = document.getElementById('meter-fill');
const undo = document.getElementById('undo');
const fix = document.getElementById('fix');

/** How long "Typed" or "Too short" stays before the window says "Ready" again. */
const RESULT_MS = 6000;
const DELIVERY_LABEL = {
  typed: 'Typed',
  pasted: 'Pasted',
  clipboard: 'Copied: press Ctrl+V',
};
const MIC_LABEL = {
  idle: 'Start dictation',
  recording: 'Stop and transcribe',
  transcribing: 'Cancel',
};

let status = null;
let resultTimer = null;
/** The result on show has had its time: the same state sent again (settings
 *  saved, the erase option running out) must not bring it back. */
let resultOver = false;
let shownLevel = 0;

function clock(seconds) {
  const whole = Math.floor(seconds);
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, '0')}`;
}

function setLine(element, text, tooltip) {
  element.textContent = text || '';
  element.title = tooltip || '';
}

const RETRY_HINT = 'Kept: click to send it again';
/** After the state, when Enter follows the text (second shortcut set to send). */
const enterMark = () => (status.enter ? ' + Enter' : '');

/** Idle with nothing to report: the state the window rests in. */
function renderReady() {
  body.dataset.view = 'ready';
  setLine(title, 'Ready');
  // A recording whose text never came back is not forgotten
  setLine(detail, status.can_retry ? RETRY_HINT : status.hotkey || 'Click the microphone');
}

/** Back to "Ready" once a result or a note has been shown long enough. */
function restAfter(milliseconds) {
  resultTimer = setTimeout(() => {
    resultOver = true;
    renderReady();
  }, milliseconds);
}

function render(previous) {
  if (!status) return;
  clearTimeout(resultTimer);
  body.dataset.phase = status.phase;
  mic.title = MIC_LABEL[status.phase];
  mic.setAttribute('aria-label', MIC_LABEL[status.phase]);

  // Only while the last dictation can still be taken back out of its window
  undo.hidden = status.erasable == null;
  if (status.erasable != null) {
    const label = `Erase the last dictation (${status.erasable} character${status.erasable === 1 ? '' : 's'})`;
    undo.title = label;
    undo.setAttribute('aria-label', label);
  }
  // Only while the last dictation is still where its words can be replaced
  fix.hidden = !status.correctable;
  if (!previous || previous.result !== status.result) resultOver = false;

  if (status.phase === 'recording') {
    // "Recording" only shows once the microphone really delivers audio
    body.dataset.view = 'recording';
    setLine(title, 'Starting…');
    setLine(detail, status.device || '', status.device || '');
    return;
  }
  if (status.phase === 'transcribing') {
    body.dataset.view = 'transcribing';
    // The text is there, and waits for Ctrl, Alt, Shift or Win to be let go of
    const waiting = status.correcting ? 'Correcting…' : `Transcribing…${enterMark()}`;
    const held = status.keys_held ? `Release ${status.keys_held}` : '';
    setLine(title, held || waiting, held);
    setLine(detail, 'Click the button to cancel');
    return;
  }

  shownLevel = 0;
  meterFill.style.width = '0%';
  body.dataset.retry = status.can_retry ? 'true' : 'false';

  if (!status.configured) {
    body.dataset.view = 'error';
    setLine(title, 'Add your server and API key', 'Click the gear to open Settings');
    setLine(detail, '');
    return;
  }
  if (status.message && status.is_error) {
    // Errors stay until the next dictation: they need to be read
    body.dataset.view = 'error';
    setLine(title, status.message, status.message);
    setLine(detail, status.can_retry ? RETRY_HINT : '');
    return;
  }
  if (resultOver) {
    renderReady();
    return;
  }
  if (status.delivery) {
    body.dataset.view = 'result';
    // Typed as heard because its check against the vocabulary failed
    body.dataset.warn = status.correction_error ? 'true' : 'false';
    let label = DELIVERY_LABEL[status.delivery] || 'Done';
    if (status.correction_error) label = 'Not corrected';
    else if (status.corrected) label = status.delivery === 'clipboard' ? 'Corrected: Ctrl+V' : 'Corrected';
    setLine(title, `${label}${enterMark()}`, status.correction_error || '');
    setLine(detail, status.last_text || '', 'Click to copy this text again');
    restAfter(RESULT_MS);
    return;
  }
  if (status.message) {
    body.dataset.view = 'note';
    // "Not erased: another window is in front" takes both lines
    const [head, ...rest] = status.message.split(': ');
    setLine(title, head, status.message);
    setLine(detail, status.can_retry ? RETRY_HINT : rest.join(': ') || status.hotkey || '', status.message);
    restAfter(RESULT_MS);
    return;
  }
  renderReady();
}

function onLevel({ live, level, seconds, max_seconds: maxSeconds }) {
  if (!status || status.phase !== 'recording' || !live) return;
  title.textContent = `Recording ${clock(seconds)}${enterMark()}`;
  const left = maxSeconds - seconds;
  detail.textContent = left <= 10 ? `Stops in ${Math.max(1, Math.ceil(left))} s` : status.device || '';
  // Speech peaks sit low on a linear scale: the square root makes them visible.
  // Rise at once, fall slowly, like a level meter.
  const target = Math.min(1, Math.sqrt(level) * 1.15);
  shownLevel = target > shownLevel ? target : shownLevel * 0.82;
  meterFill.style.width = `${Math.round(shownLevel * 100)}%`;
}

mic.addEventListener('click', () => invoke('toggle_dictation'));
undo.addEventListener('click', () => invoke('erase_last_text'));
fix.addEventListener('click', () => invoke('correct_last_text'));
document.getElementById('settings').addEventListener('click', () => invoke('open_settings'));
document.getElementById('hide').addEventListener('click', () => invoke('hide_widget'));

// Dragging: the window has no title bar, so the text area is the handle. The
// moves are added up and sent once per frame.
let drag = null;

grip.addEventListener('pointerdown', (event) => {
  if (event.button !== 0) return;
  grip.setPointerCapture(event.pointerId);
  drag = { x: event.screenX, y: event.screenY, dx: 0, dy: 0, travelled: 0, frame: 0 };
});

grip.addEventListener('pointermove', (event) => {
  if (!drag) return;
  const dx = event.screenX - drag.x;
  const dy = event.screenY - drag.y;
  drag.x = event.screenX;
  drag.y = event.screenY;
  drag.dx += dx;
  drag.dy += dy;
  drag.travelled += Math.abs(dx) + Math.abs(dy);
  if (drag.travelled < 4 || drag.frame) return;
  body.classList.add('dragging');
  drag.frame = requestAnimationFrame(() => {
    if (!drag) return;
    drag.frame = 0;
    const { dx: moveX, dy: moveY } = drag;
    drag.dx = 0;
    drag.dy = 0;
    if (moveX || moveY) invoke('move_widget', { dx: moveX, dy: moveY });
  });
});

function endDrag(event) {
  if (!drag) return;
  const wasClick = drag.travelled < 4;
  if (drag.frame) cancelAnimationFrame(drag.frame);
  const { dx, dy } = drag;
  drag = null;
  body.classList.remove('dragging');
  if (grip.hasPointerCapture(event.pointerId)) grip.releasePointerCapture(event.pointerId);
  if (wasClick) {
    onGripClick();
    return;
  }
  const settle = dx || dy ? invoke('move_widget', { dx, dy }) : Promise.resolve();
  settle.finally(() => invoke('widget_moved'));
}

grip.addEventListener('pointerup', endDrag);
grip.addEventListener('pointercancel', endDrag);

function onGripClick() {
  if (!status || status.phase !== 'idle') return;
  const view = body.dataset.view;
  if (status.can_retry && view !== 'result') {
    invoke('retry_dictation');
  } else if (view === 'error') {
    invoke('open_settings');
  } else if (view === 'result' && status.last_text) {
    invoke('copy_last_text').then(() => {
      setLine(title, 'Copied');
      clearTimeout(resultTimer);
      restAfter(2000);
    });
  }
}

// A right click would open the browser's own menu
window.addEventListener('contextmenu', (event) => event.preventDefault());

listen('status', (event) => {
  const previous = status;
  status = event.payload;
  render(previous);
});
listen('level', (event) => onLevel(event.payload));

invoke('get_status').then((current) => {
  status = current;
  render();
});
