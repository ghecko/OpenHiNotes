// The small always-on-top window: the dictation button with its two lines of
// state, and the button that records a meeting. While a meeting is recorded
// and no dictation has anything to show, the two lines are the meeting's: its
// time and the level of each side.
// It never takes the keyboard focus, so everything here is mouse only.
//
// The window always has the size of the bar, and is see-through. Set to be a
// bubble (settings), only the microphone is drawn until the mouse is over it
// or there is something to read: the bar then rolls out of the bubble, and
// rolls back into it a moment after the mouse has left. Set to stay in the
// tray icon, the bar is drawn coming out of the icon and going back into it.
// The moves themselves are in style.css; this file says when.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const body = document.body;
const shell = document.querySelector('.shell');
const mic = document.getElementById('mic');
const grip = document.getElementById('grip');
const title = document.getElementById('title');
const detail = document.getElementById('detail');
const meterFill = document.getElementById('meter-fill');
const undo = document.getElementById('undo');
const fix = document.getElementById('fix');
const meet = document.getElementById('meet');
/** The two sides of a meeting, in the order the app counts them: the others, you. */
const sides = ['source-others', 'source-me'].map((id) => {
  const element = document.getElementById(id);
  return { element, bar: element.querySelector('.bar span'), shown: 0 };
});
/** What the output is set to when every output is recorded at once. */
const EVERY_OUTPUT = '*';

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
/** The meeting recorder, as the app last described it */
let meeting = null;
/** No dictation has anything on show: the two lines are free for the meeting */
let resting = false;
/** What the recorder last said ("Sent to OpenHiNotes…", why it was not), until it has been read */
let meetingNote = null;
let meetingSaid = '';
let meetingTimer = null;
let lastMeetClick = 0;

/** The mouse has to stay this long on the bubble before it opens: a pointer that only passes does not open it */
const OPEN_AFTER = 120;
/** How long the bar stays open once the mouse has left it */
const FOLD_AFTER = 800;
/** How long it opens by itself when a meeting recording starts or stops */
const NEWS_MS = 4000;
/** The time the bar takes to roll back into the bubble (the transition in style.css, with a little to spare) */
const ROLL_MS = 280;
/** The bar has to be open under the mouse this long for what it says to count as read */
const READ_AFTER = 900;
/** The time the bar takes to come out of the tray icon, and to go back into it (the animations in style.css) */
const ARRIVE_MS = 340;
const LEAVE_MS = 180;
/** The window is cut down to the bubble now: what the app last answered */
let folded = false;
/** The style the window was last shaped for: null until the app has answered once */
let shapedFor = null;
let morphing = false;
/** How many more times the app is asked again when it does not answer what the window is */
let shapeTries = 20;
let hovering = false;
let hoverSince = 0;
/** There is something to read until then: the bar stays open */
let freshUntil = 0;
let settleTimer = null;
/** Something went wrong and has not been read yet: the rim of the bubble says so */
let unread = false;
/** The meetings that were not sent, as last counted: one more is something new to read */
let unsentBefore = 0;
/** The bar that lives in the tray icon: 'away', 'arriving', 'here' or 'leaving' */
let presence = 'away';
let presenceTimer = null;

function clock(seconds) {
  const whole = Math.floor(seconds);
  const pad = (n) => String(n).padStart(2, '0');
  const minutes = Math.floor(whole / 60);
  // A dictation never lasts an hour, a meeting does
  return minutes >= 60 ? `${Math.floor(minutes / 60)}:${pad(minutes % 60)}:${pad(whole % 60)}` : `${minutes}:${pad(whole % 60)}`;
}

// The state of a meeting comes several times a second: only what changed is
// written, so that a tooltip on show is not closed under the mouse.
function setLine(element, text, tooltip) {
  if (element.textContent !== (text || '')) element.textContent = text || '';
  if (element.title !== (tooltip || '')) element.title = tooltip || '';
}

function setMark(name, value) {
  if (body.dataset[name] !== value) body.dataset[name] = value;
}

/** How the window stays out of the way: 'bar', 'bubble' or 'hover'. */
function style() {
  return (status && status.widget_style) || 'bar';
}

/** Whether the bubble has a reason to be open as the bar. */
function wantsOpen() {
  const now = Date.now();
  if (drag) return true;
  if (hovering && now - hoverSince >= OPEN_AFTER) return true;
  // A dictation shows its time and its level; with no server yet there is something to do
  if (status.phase !== 'idle' || !status.configured) return true;
  if (meeting && meeting.sending) return true;
  return now < freshUntil;
}

const pause = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const wantsFolded = () => style() === 'bubble' && !wantsOpen();

/** Draw what should be drawn now: the bubble alone, or the bar.
 *
 * The window does not move for this. While only the bubble is drawn, the app
 * lets the mouse through the rest of the window: so the app is asked for the
 * whole window before the bar rolls out, and told only once it has rolled back in. */
async function morph() {
  if (morphing || !status) return;
  morphing = true;
  try {
    for (;;) {
      const target = wantsFolded();
      if (target === folded && shapedFor === style()) break;
      if (target && shapedFor !== null) {
        setMark('folded', 'true');
        await pause(ROLL_MS);
        if (!wantsFolded()) {
          // The mouse came back while the bar was rolling up
          setMark('folded', 'false');
          continue;
        }
      }
      let shape = null;
      try {
        shape = await invoke('widget_fold', { folded: target });
      } catch {
        // Asked before the app has finished starting
      }
      if (!shape) {
        setMark('folded', String(folded));
        // Asked again in a moment; and if the app never says, the bar is drawn as it is
        // rather than not at all
        if (shapeTries > 0) {
          shapeTries -= 1;
          setTimeout(settle, 250);
        } else {
          body.classList.remove('unshaped');
        }
        break;
      }
      shapeTries = 20;
      folded = shape.folded;
      shapedFor = style();
      setMark('side', shape.side);
      setMark('folded', String(folded));
      if (body.classList.contains('unshaped')) {
        // The first time, what is drawn is simply there: nothing rolls
        // (reading a size makes the page take the marks in before it may move again)
        void shell.offsetWidth;
        body.classList.remove('unshaped');
      }
      if (folded !== target) break;
    }
  } finally {
    morphing = false;
  }
}

/** The meetings that are still on this computer because sending them failed. */
const unsentCount = () => (meeting ? meeting.waiting.filter((entry) => entry.error).length : 0);

/** Write down whether there is something that went wrong and has not been read. */
function markUnread() {
  // Nothing is wrong any more: there is nothing left to have read
  const wrong = body.dataset.view === 'error' || Boolean(meetingNote?.isError) || unsentCount() > 0;
  if (!wrong) unread = false;
  setMark('unread', String(unread));
}

/** What went wrong counts as read once the bar has been open under the mouse for a moment: the rim of the bubble goes back to plain. */
function read() {
  if (!unread || !hovering || body.dataset.folded === 'true') return;
  if (Date.now() - hoverSince < READ_AFTER) return;
  unread = false;
  markUnread();
}

/** Something that decides between bubble and bar changed: look again now, and when what keeps the bar open runs out. */
function settle() {
  clearTimeout(settleTimer);
  if (!status) return;
  const now = Date.now();
  const later = [];
  if (style() === 'bubble') later.push(freshUntil, hovering ? hoverSince + OPEN_AFTER : 0);
  if (unread && hovering) later.push(hoverSince + READ_AFTER);
  const next = later.filter((time) => time > now);
  if (next.length) settleTimer = setTimeout(settle, Math.min(...next) - now + 10);
  read();
  morph();
}

function setPresence(next) {
  presence = next;
  setMark('presence', next);
}

/** The bar that lives in the tray icon is coming out of it, or going back into it: x and y say where the icon is from the bar. */
function onPresence({ here, x, y }) {
  body.style.setProperty('--from-x', `${Math.round(x * 100)}%`);
  body.style.setProperty('--from-y', `${Math.round(y * 100)}%`);
  if (here) {
    if (presence === 'here' || presence === 'arriving') return;
    clearTimeout(presenceTimer);
    setPresence('arriving');
    presenceTimer = setTimeout(() => setPresence('here'), ARRIVE_MS);
  } else {
    // The window is about to be hidden, and does not say that the mouse left it
    hovering = false;
    if (presence === 'away' || presence === 'leaving') return;
    clearTimeout(presenceTimer);
    setPresence('leaving');
    presenceTimer = setTimeout(() => setPresence('away'), LEAVE_MS);
  }
}

/** The app says which way the window stays out of the way: in the tray icon, the bar is away until the app says otherwise. */
function onStyle(before) {
  setMark('style', style());
  if (style() !== 'hover' || before === 'hover') return;
  clearTimeout(presenceTimer);
  setPresence('away');
  invoke('widget_presence')
    .then((now) => {
      if (style() === 'hover' && now.here) onPresence(now);
    })
    .catch(() => {});
}

/** There is something to read: the bar stays open for it. */
function fresh(milliseconds) {
  freshUntil = Math.max(freshUntil, Date.now() + milliseconds);
  settle();
}

const RETRY_HINT = 'Kept: click to send it again';
/** After the state, when Enter follows the text (second shortcut set to send). */
const enterMark = () => (status.enter ? ' + Enter' : '');

/** Idle with nothing to report: the state the window rests in. */
function renderReady() {
  setMark('view', 'ready');
  setLine(title, 'Ready');
  const unsent = unsentCount();
  setMark('unsent', String(unsent > 0 && !status.can_retry));
  if (status.can_retry) {
    // A recording whose text never came back is not forgotten
    setLine(detail, RETRY_HINT);
  } else if (unsent) {
    // Nor is a meeting that is still on this computer
    setLine(detail, unsent === 1 ? 'A meeting was not sent: click' : `${unsent} meetings were not sent: click`);
  } else {
    setLine(detail, status.hotkey || 'Click the microphone');
  }
}

/** What one side of the meeting is doing: a mark for its name, and a tooltip. */
function sideState(view, index) {
  if (index === 0) {
    if (!meeting.can_record_output) return ['off', 'What the computer plays is not recorded: that needs Windows for now'];
    if (view.preferred === EVERY_OUTPUT) {
      if (view.open === 0 && view.switching) return ['', 'The others: opening the outputs…'];
      if (view.open === 0) return ['warning', view.note || 'What the computer plays is not recorded: no output could be opened'];
      return ['', view.device ? `The others: sound is coming from ${view.device}` : 'The others: nothing is playing right now'];
    }
    if (!view.device && view.switching) return ['', 'The others: opening the output…'];
    if (!view.device) return ['warning', view.note || 'What the computer plays is not recorded'];
    return ['', view.heard ? `The others: ${view.device}` : `The others: ${view.device}, nothing is playing right now`];
  }
  if (!view.device && view.switching) return ['', 'You: opening the microphone…'];
  if (!view.device) return ['warning', view.note || 'The microphone is not recorded'];
  if (!view.heard) return ['warning', `No sound is coming from ${view.device}`];
  return ['', `You: ${view.device}`];
}

/** A meeting is being recorded: its time, and one level per side. */
function renderMeeting() {
  setMark('view', 'meeting');
  setMark('about', 'meeting');
  setLine(title, `Meeting ${clock(meeting.seconds)}`, 'Click to see the devices');
  setLine(detail, '');
  meeting.sources.forEach((view, index) => {
    const side = sides[index];
    // Rise at once, fall slowly, like the level of a dictation
    side.shown = Math.max(view.level, side.shown * 0.75);
    side.bar.style.width = `${Math.round(Math.min(1, Math.sqrt(side.shown) * 1.15) * 100)}%`;
    const [kind, tooltip] = sideState(view, index);
    if (side.element.dataset.kind !== kind) side.element.dataset.kind = kind;
    if (side.element.title !== tooltip) side.element.title = tooltip;
  });
}

/** No dictation has anything to show: the meeting recorder has the two lines, or the window says "Ready". */
function renderRest() {
  drawRest();
  markUnread();
}

function drawRest() {
  resting = true;
  setMark('about', '');
  if (meeting?.recording) {
    renderMeeting();
    return;
  }
  for (const side of sides) side.shown = 0;
  if (!status.configured) {
    setMark('view', 'error');
    setLine(title, 'Add your server and API key', 'Click to open the Server tab');
    setLine(detail, '');
    return;
  }
  if (meeting?.sending) {
    const entry = meeting.waiting.find((waiting) => waiting.file === meeting.sending);
    setMark('view', 'note');
    setMark('about', 'meeting');
    setLine(title, 'Sending the meeting…');
    setLine(detail, entry ? `${entry.megabytes.toFixed(1)} MB to OpenHiNotes` : '');
    return;
  }
  if (meetingNote?.isError) {
    // Stays until it is clicked: a meeting that was not sent needs to be known
    setMark('view', 'error');
    setMark('about', 'meeting');
    setLine(title, meetingNote.text, `${meetingNote.text}. Click to open the Meeting tab.`);
    setLine(detail, '');
    return;
  }
  if (meetingNote) {
    // "Sent to OpenHiNotes: it is being transcribed" takes both lines
    const [head, ...rest] = meetingNote.text.split(': ');
    setMark('view', 'note');
    setMark('about', 'meeting');
    setLine(title, head, meetingNote.text);
    setLine(detail, rest.join(': '), meetingNote.text);
    return;
  }
  renderReady();
}

/** "Microphone (2- HiDock P1)" as "HiDock P1": what tells it from the others, on a short line. */
function shortName(device) {
  const inside = /\((?:\d+- )?([^)]+)\)?/.exec(device);
  return inside && /^micro/i.test(device) && !/array|réseau/i.test(device) ? inside[1] : device.split(' (')[0];
}

/** Back to rest once a result or a note has been shown long enough. */
function restAfter(milliseconds) {
  resultTimer = setTimeout(() => {
    resultOver = true;
    renderRest();
  }, milliseconds);
}

/** The button that records a meeting: red with a square while one is recorded. */
function renderMeet() {
  const recording = Boolean(meeting?.recording);
  setMark('meeting', recording ? 'recording' : 'idle');
  const keys = meeting?.hotkey && meeting.hotkey_active ? ` (${meeting.hotkey})` : '';
  const label = recording ? `Stop the meeting recording and send it${keys}` : `Record a meeting${keys}`;
  if (meet.title !== label) {
    meet.title = label;
    meet.setAttribute('aria-label', label);
  }
}

function onMeeting(next) {
  const before = meeting;
  meeting = next;
  renderMeet();
  // One more meeting that could not be sent is something new to read
  const unsent = unsentCount();
  if (unsent > unsentBefore) unread = true;
  unsentBefore = unsent;
  const said = meeting.message || '';
  if (said !== meetingSaid) {
    meetingSaid = said;
    clearTimeout(meetingTimer);
    meetingNote = said ? { text: said, isError: meeting.is_error } : null;
    if (meetingNote?.isError) unread = true;
    if (meetingNote && !meetingNote.isError) {
      meetingTimer = setTimeout(() => {
        meetingNote = null;
        if (resting) renderRest();
      }, RESULT_MS);
    }
    if (meetingNote) fresh(meetingNote.isError ? RESULT_MS * 2 : RESULT_MS);
  }
  if (status && resting) renderRest();
  else markUnread();
  // A recording that starts or stops is worth a look, a sending that ends lets the bubble fold
  const changed = !before || before.recording !== meeting.recording || before.sending !== meeting.sending;
  if (before && before.recording !== meeting.recording) fresh(NEWS_MS);
  else if (changed) settle();
}

function render(previous) {
  if (!status) return;
  draw(previous);
  markUnread();
}

function draw(previous) {
  clearTimeout(resultTimer);
  resting = false;
  setMark('about', '');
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
  const isNew = !previous || previous.result !== status.result;
  if (isNew) resultOver = false;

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
    renderRest();
    return;
  }
  if (status.message && status.is_error && !resultOver) {
    // Errors stay until the next dictation: they need to be read. A meeting
    // that is being recorded gets its two lines back after a while.
    body.dataset.view = 'error';
    setLine(title, status.message, status.message);
    setLine(detail, status.can_retry ? RETRY_HINT : '');
    if (meeting?.recording) restAfter(RESULT_MS * 2);
    if (isNew) {
      unread = true;
      fresh(RESULT_MS * 2);
    }
    return;
  }
  if (resultOver) {
    renderRest();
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
    if (isNew) fresh(RESULT_MS);
    return;
  }
  if (status.message) {
    body.dataset.view = 'note';
    // "Not erased: another window is in front" takes both lines
    const [head, ...rest] = status.message.split(': ');
    setLine(title, head, status.message);
    setLine(detail, status.can_retry ? RETRY_HINT : rest.join(': ') || status.hotkey || '', status.message);
    restAfter(RESULT_MS);
    if (isNew) fresh(RESULT_MS);
    return;
  }
  renderRest();
}

function onLevel({ live, level, seconds, max_seconds: maxSeconds, device, silent }) {
  if (!status || status.phase !== 'recording' || !live) return;
  title.textContent = `Recording ${clock(seconds)}${enterMark()}`;
  const left = maxSeconds - seconds;
  // The preferred microphone is silent and another one took over: said here,
  // where it is seen while speaking
  const source = silent ? `${shortName(silent)} silent, using ${shortName(device)}` : device;
  setLine(detail, left <= 10 ? `Stops in ${Math.max(1, Math.ceil(left))} s` : source, silent ? `No sound from ${silent}. Recording from ${device}` : device);
  // Speech peaks sit low on a linear scale: the square root makes them visible.
  // Rise at once, fall slowly, like a level meter.
  const target = Math.min(1, Math.sqrt(level) * 1.15);
  shownLevel = target > shownLevel ? target : shownLevel * 0.82;
  meterFill.style.width = `${Math.round(shownLevel * 100)}%`;
}

mic.addEventListener('click', () => invoke('toggle_dictation'));
meet.addEventListener('click', () => {
  // A double click would start a recording and stop it at once
  if (Date.now() - lastMeetClick < 1000) return;
  lastMeetClick = Date.now();
  invoke('meeting_toggle');
});
undo.addEventListener('click', () => invoke('erase_last_text'));
fix.addEventListener('click', () => invoke('correct_last_text'));
// The window opens on the tab it was left on
document.getElementById('settings').addEventListener('click', () => invoke('open_settings', { tab: null }));
document.getElementById('hide').addEventListener('click', () => {
  // A hidden window is not told that the mouse has left it: a bubble would come back as the bar
  hovering = false;
  invoke('hide_widget')
    .catch(() => {})
    .finally(settle);
});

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
  // The pointer is on the bar: a bubble does not fold under it
  hovering = true;
  hoverSince = Date.now() - OPEN_AFTER;
  if (wasClick) {
    onGripClick();
    return;
  }
  const lastMove = dx || dy ? invoke('move_widget', { dx, dy }) : Promise.resolve();
  lastMove
    .catch(() => {})
    .then(() => invoke('widget_moved'))
    .then((side) => {
      // A bubble dragged across the middle of the screen opens the other way
      if (side) setMark('side', side);
    })
    .catch(() => {})
    .finally(settle);
}

grip.addEventListener('pointerup', endDrag);
grip.addEventListener('pointercancel', endDrag);

function onGripClick() {
  if (!status || status.phase !== 'idle') return;
  const view = body.dataset.view;
  // Clicked: read
  unread = false;
  markUnread();
  if (body.dataset.about === 'meeting') {
    // The recording in progress, or what became of the last one: the
    // Meeting tab has the devices and the recordings that were not sent
    if (meetingNote?.isError) meetingNote = null;
    invoke('open_settings', { tab: 'meeting' });
    if (resting) renderRest();
  } else if (status.can_retry && view !== 'result') {
    invoke('retry_dictation');
  } else if (view === 'error') {
    // Where the thing to fix is: the server and its key, or the shortcuts,
    // the microphones and the recordings that did not go through
    invoke('open_settings', { tab: status.configured ? 'dictation' : 'server' });
  } else if (view === 'ready' && body.dataset.unsent === 'true') {
    invoke('open_settings', { tab: 'meeting' });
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

// Where the mouse is decides when a bubble opens and folds: the window never
// has the keyboard focus, so there is no focus to lose. Only what is drawn
// counts: the see-through rest of the window is not the bubble.
function mouseIsOver() {
  if (hovering) return;
  hovering = true;
  hoverSince = Date.now();
  settle();
}
shell.addEventListener('mouseenter', mouseIsOver);
shell.addEventListener('mousemove', mouseIsOver);
shell.addEventListener('mouseleave', () => {
  hovering = false;
  // Time to come back, before the bar folds. A bubble the pointer only
  // passed over stays a bubble.
  if (body.dataset.folded === 'true') settle();
  else fresh(FOLD_AFTER);
});

/** A new state of the app: what it says, and which way the window stays out of the way. */
function onStatus(next) {
  const previous = status;
  status = next;
  onStyle(previous ? previous.widget_style || 'bar' : null);
  render(previous);
  settle();
}

listen('status', (event) => onStatus(event.payload));
listen('level', (event) => onLevel(event.payload));
listen('meeting', (event) => onMeeting(event.payload));
listen('widget-presence', (event) => onPresence(event.payload));

// This window exists before the app has finished starting: a request that
// comes too early is refused, and what the app sends while it starts is
// missed. So the two states are asked for until the app answers.
function ask(command, use, tries = 20) {
  invoke(command)
    .then(use)
    .catch(() => {
      if (tries > 0) setTimeout(() => ask(command, use, tries - 1), 250);
    });
}

ask('get_status', (current) => {
  // Something newer may have arrived meanwhile
  if (!status) onStatus(current);
});
ask('meeting_status', (current) => {
  if (!meeting) onMeeting(current);
});
