// The tabs of the window: Meeting, Dictation, Server, App. The one on show is
// named on <body data-tab>, and a "tab" event on the document tells the other
// scripts when it changes.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const TABS = ['meeting', 'dictation', 'server', 'app'];
/** Where the tab the window was left on is kept, for the next time it opens */
const REMEMBERED = 'tab';
const buttons = [...document.querySelectorAll('.tabs [role="tab"]')];

/** The tab on show; empty until the first one is chosen. */
export function currentTab() {
  return document.body.dataset.tab || '';
}

export function showTab(name) {
  if (!TABS.includes(name) || name === currentTab()) return;
  document.body.dataset.tab = name;
  for (const button of buttons) {
    const selected = button.dataset.tab === name;
    button.setAttribute('aria-selected', String(selected));
    button.tabIndex = selected ? 0 : -1;
    document.getElementById(button.getAttribute('aria-controls')).hidden = !selected;
  }
  window.scrollTo(0, 0);
  try {
    localStorage.setItem(REMEMBERED, name);
  } catch {
    // Not remembered: the window opens on its first tab next time
  }
  document.dispatchEvent(new CustomEvent('tab', { detail: name }));
}

function remembered() {
  try {
    return localStorage.getItem(REMEMBERED);
  } catch {
    return null;
  }
}

/** The tab the app asked for (a tray entry, a click in the small window), if any. */
async function asked() {
  try {
    return await invoke('settings_tab');
  } catch {
    return null;
  }
}

for (const button of buttons) {
  button.addEventListener('click', () => showTab(button.dataset.tab));
  // Left and right move along the tabs, as in any tab bar
  button.addEventListener('keydown', (event) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const next = buttons[(buttons.indexOf(button) + step + buttons.length) % buttons.length];
    showTab(next.dataset.tab);
    next.focus();
  });
}

// A link in a text: "set them in the Server tab"
for (const link of document.querySelectorAll('[data-show-tab]')) {
  link.addEventListener('click', () => showTab(link.dataset.showTab));
}

// The window is already open and the app wants another tab of it
listen('show-tab', async () => {
  const tab = await asked();
  if (tab) showTab(tab);
});

(async () => {
  const tab = await asked();
  // A tab chosen by hand while the answer was on its way stays
  if (currentTab()) return;
  showTab(TABS.includes(tab) ? tab : TABS.includes(remembered()) ? remembered() : TABS[0]);
})();
