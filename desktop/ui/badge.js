// The mark next to the mouse pointer: draws the state it is told about.
// Where the window sits (next to the pointer, or off the screens) is decided
// in badge.rs.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const body = document.body;
const dot = document.getElementById('dot');

let status = null;
// The microphone delivers audio: speaking before that is not recorded
let live = false;
let shownLevel = 0;

function render() {
  let state = '';
  if (status) {
    if (status.phase === 'recording') state = live ? 'recording' : 'starting';
    else if (status.phase === 'transcribing') state = 'busy';
    else if (status.is_error) state = 'error';
  }
  body.dataset.state = state;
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
  dot.style.setProperty('--level', (0.55 + 0.45 * shownLevel).toFixed(3));
}

listen('status', (event) => onStatus(event.payload));
listen('level', (event) => onLevel(event.payload));
invoke('get_status').then(onStatus);
