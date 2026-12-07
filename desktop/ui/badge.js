// The mark against the mouse pointer: draws the state it is told about.
// Where the window sits (next to the pointer, or off the screens) is decided
// in badge.rs, and so is how large the disc is.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const root = document.documentElement;
const body = document.body;
const dot = document.getElementById('dot');

let status = null;
// The microphone delivers audio: speaking before that is not recorded
let live = false;
let shownLevel = 0;
// Shown from the Settings window while a size or a position is being chosen
let preview = false;
let previewTimer = null;

function render() {
  let state = '';
  if (status && status.phase === 'recording') state = live ? 'recording' : 'starting';
  else if (status && status.phase === 'transcribing') state = 'busy';
  // A preview looks like a recording: that is the state seen most
  else if (preview) state = 'recording';
  else if (status && status.is_error) state = 'error';
  body.dataset.state = state;
}

function setLevel(level) {
  dot.style.setProperty('--level', (0.55 + 0.45 * level).toFixed(3));
}

function onStatus(next) {
  status = next;
  if (status.phase !== 'recording') {
    live = false;
    shownLevel = 0;
  }
  render();
}

function onLevel({ live: isLive, level }) {
  if (isLive !== live) {
    live = isLive;
    render();
  }
  // Rise at once, fall slowly, like the meter of the small window
  const target = Math.min(1, Math.sqrt(level) * 1.15);
  shownLevel = target > shownLevel ? target : shownLevel * 0.8 + target * 0.2;
  setLevel(shownLevel);
}

function onLook({ size, preview: isPreview }) {
  root.style.setProperty('--size', `${size}px`);
  preview = isPreview;
  clearInterval(previewTimer);
  previewTimer = null;
  if (preview) {
    // No voice to follow: breathe, to show how the dot moves when there is one
    const started = performance.now();
    previewTimer = setInterval(() => {
      const beat = Math.abs(Math.sin((performance.now() - started) / 260));
      setLevel(0.25 + 0.75 * beat);
    }, 80);
  }
  render();
}

listen('status', (event) => onStatus(event.payload));
listen('level', (event) => onLevel(event.payload));
listen('badge-look', (event) => onLook(event.payload));
invoke('get_badge_look').then(onLook);
invoke('get_status').then(onStatus);
