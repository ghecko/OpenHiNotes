// The microphones of the Dictation tab: the ones to use, in order, the other
// ones that are plugged in, and the ones never to be used. The app says what
// each entry stands for right now. A change applies at once, there is nothing
// to save.

import { currentTab } from './tabs.js';

const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
/** Part of a name: stands for the H1 and the P1 alike */
const HIDOCK = 'HiDock';
/** A microphone plugged in while the tab is on show turns up by itself */
const LOOK_EVERY = 3000;

const same = (a, b) => a.toLowerCase() === b.toLowerCase();

function button(text, label, action, disabled = false) {
  const element = document.createElement('button');
  element.type = 'button';
  element.textContent = text;
  element.title = label;
  element.setAttribute('aria-label', label);
  element.disabled = disabled;
  element.addEventListener('click', action);
  return element;
}

function row(name, state, kind, buttons) {
  const item = document.createElement('li');
  const title = document.createElement('span');
  title.className = 'name';
  title.textContent = name;
  const line = document.createElement('span');
  line.className = 'state';
  line.textContent = state;
  line.dataset.kind = kind;
  const actions = document.createElement('span');
  actions.className = 'actions';
  actions.append(...buttons);
  item.append(title, line, actions);
  return item;
}

export function createMicrophones() {
  let order = [];
  let never = [];
  /** What the app last said, and for which lists */
  let view = null;
  let drawn = '';
  /** Only the answer to the last question counts */
  let asked = 0;

  async function look() {
    const question = ++asked;
    try {
      const answer = await invoke('microphones_overview', { order, never });
      if (question !== asked) return;
      view = answer;
      render();
    } catch {
      // The lists stay as they were
    }
  }

  async function change(nextOrder, nextNever) {
    const before = [order, never];
    order = nextOrder;
    never = nextNever;
    $('microphones-error').textContent = '';
    try {
      await invoke('set_microphones', { order, never });
    } catch (error) {
      // Show what is in use, not what could not be kept
      [order, never] = before;
      $('microphones-error').textContent = String(error);
    }
    look();
  }

  const without = (list, name) => list.filter((entry) => !same(entry, name));
  function move(index, step) {
    const next = [...order];
    [next[index], next[index + step]] = [next[index + step], next[index]];
    change(next, never);
  }

  function renderOrder({ order: entries, plan }) {
    const rows = entries.map(({ entry, device }, index) => {
      // Windows names a device "Microphone (HiDock H1)": anything else was
      // typed, or added below, as a part of a name
      const part = !entry.includes('(') && !(device && same(device, entry));
      const name = part ? `Any "${entry}"` : entry;
      const found = part && device ? device : 'Plugged in';
      const used = device && device === plan.first;
      return row(name, used ? `${found}: used now` : device ? found : 'Not plugged in', used ? 'used' : '', [
        button('\u2191', `Move ${name} up`, () => move(index, -1), index === 0),
        button('\u2193', `Move ${name} down`, () => move(index, 1), index === entries.length - 1),
        button('Remove', `Take ${name} off the list`, () => change(without(order, entry), never)),
      ]);
    });
    if (!rows.length) {
      const none = document.createElement('li');
      none.className = 'none';
      none.textContent = 'Nothing yet: the Windows default is used.';
      rows.push(none);
    }
    $('microphones-order').replaceChildren(...rows);
  }

  function render() {
    const signature = JSON.stringify(view);
    if (signature === drawn) return;
    drawn = signature;
    // A list drawn again must not lose the button the keyboard is on
    const focused = $('microphones').contains(document.activeElement) ? document.activeElement.getAttribute('aria-label') : null;

    renderOrder(view);
    $('add-hidock').hidden = order.some((entry) => same(entry, HIDOCK));

    const note = (name) => [
      name === view.plan.first ? 'used now' : '',
      name === view.default ? 'Windows default' : '',
    ].filter(Boolean).join(', ');
    $('microphones-others').replaceChildren(
      ...view.others.map((name) =>
        row(name, note(name), name === view.plan.first ? 'used' : '', [
          button('Add', `Add ${name} to the list`, () => change([...order, name], never)),
          button('Never use', `Never use ${name}`, () => change(without(order, name), [...never, name])),
        ]),
      ),
    );
    $('microphones-others-block').hidden = view.others.length === 0;
    $('microphones-never').replaceChildren(
      ...view.never.map(({ entry, device }) =>
        row(entry, device ? 'Plugged in' : 'Not plugged in', '', [
          button('Allow', `Allow ${entry} again`, () => change(order, without(never, entry))),
        ]),
      ),
    );
    $('microphones-never-block').hidden = view.never.length === 0;

    const now = $('microphone-now');
    const { first, next } = view.plan;
    now.dataset.kind = first ? 'info' : 'warning';
    if (!first) now.textContent = 'No microphone that may be used is plugged in.';
    else now.textContent = `Now: ${first}.${next.length ? ` If it is muted: ${next.join(', then ')}.` : ''}`;

    if (focused) {
      const again = [...$('microphones').querySelectorAll('button')].find((b) => b.getAttribute('aria-label') === focused);
      again?.focus();
    }
  }

  $('add-hidock').addEventListener('click', () => change([HIDOCK, ...order], never));
  const lookIfShown = () => {
    if (currentTab() === 'dictation' && document.visibilityState === 'visible') look();
  };
  document.addEventListener('tab', lookIfShown);
  document.addEventListener('visibilitychange', lookIfShown);
  window.addEventListener('focus', lookIfShown);
  setInterval(lookIfShown, LOOK_EVERY);

  return {
    /** The lists as they are saved. */
    show(savedOrder, savedNever) {
      order = [...savedOrder];
      never = [...savedNever];
      look();
    },
  };
}
