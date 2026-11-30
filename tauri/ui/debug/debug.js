const { invoke } = window.__TAURI__.core;

const POLL_MS = 150;
const KEPT = 5000;
const TAGS = ['[Stata]', '[Tauri]', '[OCR]', '[ONNX]', '[Focus]', '[Overlay] Slow',
  '[Page]', '[Identify]'];
const ERROR = /\b(error|failed|panicked|didn't start|can't|couldn't|could not|unreadable)\b/i;
const WARN = /\b(slow|not loaded|not fetched|refused|retry|left out|skipped)\b/i;

const log = document.getElementById('log');
const filter = document.getElementById('filter');
const follow = document.getElementById('follow');
const tagsBar = document.getElementById('tags');
const tagsOn = new Set();
let lastSeq = 0;
let stick = true;

for (const tag of TAGS) {
  const button = document.createElement('button');
  button.textContent = tag;
  button.addEventListener('click', () => {
    if (tagsOn.has(tag)) tagsOn.delete(tag); else tagsOn.add(tag);
    button.classList.toggle('on', tagsOn.has(tag));
    refilter();
  });
  tagsBar.appendChild(button);
}

function level(line) {
  if (ERROR.test(line.text)) return 'error';
  if (WARN.test(line.text)) return 'warn';
  return '';
}

function shown(text) {
  const needle = filter.value.trim().toLowerCase();
  if (needle && !text.toLowerCase().includes(needle)) return false;
  if (tagsOn.size === 0) return true;
  for (const tag of tagsOn) if (text.includes(tag)) return true;
  return false;
}

function add(lines) {
  const fragment = document.createDocumentFragment();
  for (const line of lines) {
    if (line.seq <= lastSeq) continue;
    lastSeq = line.seq;
    const row = document.createElement('div');
    row.className = 'row ' + (line.mark ? 'mark' : level(line));
    row.dataset.text = line.text;
    const time = document.createElement('span');
    time.className = 't';
    time.textContent = line.time;
    row.append(time, line.text);
    row.hidden = !line.mark && !shown(line.text);
    fragment.appendChild(row);
  }
  log.appendChild(fragment);
  while (log.childElementCount > KEPT) log.firstElementChild.remove();
  if (stick) log.scrollTop = log.scrollHeight;
  else follow.hidden = false;
}

function refilter() {
  for (const row of log.children) row.hidden = !row.classList.contains('mark') && !shown(row.dataset.text);
  if (stick) log.scrollTop = log.scrollHeight;
}

log.addEventListener('scroll', () => {
  stick = log.scrollHeight - log.scrollTop - log.clientHeight < 8;
  if (stick) follow.hidden = true;
});
follow.addEventListener('click', () => {
  stick = true;
  follow.hidden = true;
  log.scrollTop = log.scrollHeight;
});
filter.addEventListener('input', refilter);

document.getElementById('copy').addEventListener('click', async () => {
  const text = [...log.children]
    .filter(row => !row.hidden)
    .map(row => `${row.firstChild.textContent} ${row.dataset.text}`)
    .join('\n');
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const area = document.createElement('textarea');
    area.value = text;
    document.body.appendChild(area);
    area.select();
    document.execCommand('copy');
    area.remove();
  }
});
document.getElementById('clear').addEventListener('click', () => {
  log.replaceChildren();
  follow.hidden = true;
  stick = true;
});
document.getElementById('open').addEventListener('click', () => invoke('open_log_file'));
document.getElementById('logs-folder').addEventListener('click', () => invoke('open_logs_folder'));

async function poll() {
  try {
    const answer = await invoke('log_lines', { after: lastSeq });
    add(answer.lines);
    if (answer.tab) showTab(answer.tab);
  } catch (e) {
    console.error('log_lines', e);
  }
  if (startTab === 'log') loaded();
  setTimeout(poll, POLL_MS);
}

function nextFrame() {
  return new Promise(resolve => {
    requestAnimationFrame(() => setTimeout(resolve, 0));
    setTimeout(resolve, 100);
  });
}

const startTab = window.viewerTab === 'settings' ? 'settings' : 'log';

function loaded() {
  document.getElementById('loading')?.remove();
}

const tabButtons = [...document.querySelectorAll('#tabs button')];
for (const button of tabButtons) button.addEventListener('click', () => showTab(button.dataset.tab));

async function showTab(name) {
  const was = document.querySelector('#tabs button.on').dataset.tab;
  for (const button of tabButtons) button.classList.toggle('on', button.dataset.tab === name);
  for (const section of document.querySelectorAll('.tab')) section.hidden = section.id !== 'tab-' + name;
  if (name !== 'settings') stopRecording();
  if (name === 'log' && stick) log.scrollTop = log.scrollHeight;
  if (name === 'settings' && was !== 'settings' && !unsaved()) await loadSettings();
}

let namesByVk = {};
let shownNames = {};
const MODIFIER_VKS = [16, 17, 18, 91, 92];
const VK_ESCAPE = 27;
const VK_PRINT_SCREEN = 44;

function modifiersOf(event) {
  return (event.ctrlKey ? 'Ctrl+' : '') + (event.altKey ? 'Alt+' : '') + (event.shiftKey ? 'Shift+' : '');
}

function shownCombination(combination) {
  const at = combination.lastIndexOf('+') + 1;
  const key = combination.slice(at);
  return combination.slice(0, at) + (shownNames[key] || key);
}

const keysBody = document.querySelector('#keys tbody');
const notesBox = document.getElementById('notes');
const saveButton = document.getElementById('save');
const savedLine = document.getElementById('saved');
const capturesBox = document.getElementById('save-captures');
const capturesLine = document.getElementById('captures-saved');
let actions = [];
let saved = {};
let edited = {};
let problems = [];
let recording = null;
let held = '';

function unsaved() {
  return actions.some(a => edited[a.id] !== saved[a.id]);
}

window.addEventListener('beforeunload', event => {
  if (!unsaved()) return;
  event.preventDefault();
  event.returnValue = '';
});

async function loadSettings() {
  if (recording) return;
  try {
    const page = await invoke('settings_get');
    actions = page.actions;
    namesByVk = Object.fromEntries(page.keys.map(k => [k.vk, k.name]));
    shownNames = Object.fromEntries(page.keys.map(k => [k.name, k.shown]));
    saved = Object.fromEntries(actions.map(a => [a.id, a.binding]));
    edited = { ...saved };
    document.getElementById('path').textContent = page.path || '(none)';
    notesBox.replaceChildren(...page.notes.map(note => {
      const p = document.createElement('p');
      p.textContent = note;
      return p;
    }));
    savedLine.textContent = '';
    capturesBox.checked = page.save_captures;
    document.getElementById('captures-kept').textContent = page.captures_kept;
    capturesLine.textContent = '';
    showRealms(page.realms, page.realm);
    await check();
  } catch (e) {
    notesBox.textContent = 'The settings couldn\'t be read: ' + e;
  }
}

async function check() {
  try {
    problems = await invoke('settings_check', { bindings: edited });
  } catch (e) {
    problems = [];
    console.error('settings_check', e);
  }
  render();
}

function render() {
  const rows = actions.map(action => {
    const row = document.createElement('tr');
    if (recording === action.id) row.className = 'recording';
    const name = cell('name', action.name);
    const what = cell('what', action.what);
    const keys = cell('keys');
    const combo = document.createElement('span');
    combo.className = 'combo' + (edited[action.id] !== saved[action.id] ? ' changed' : '');
    combo.textContent = recording === action.id ? (held || 'Press the keys...') : shownCombination(edited[action.id]);
    keys.append(combo);
    for (const problem of problems.filter(p => p.action === action.id)) {
      const line = document.createElement('div');
      line.className = 'problem ' + (problem.blocks ? 'block' : 'warn');
      line.textContent = problem.text;
      keys.append(line);
    }
    const buttons = cell('buttons');
    if (recording === action.id) {
      buttons.append(button('Cancel', 'Keep ' + shownCombination(edited[action.id]), stopRecording));
    } else {
      buttons.append(button('Record', 'The next key combination pressed here becomes this one\'s',
        () => startRecording(action.id)));
      const reset = button('Reset', 'Back to ' + shownCombination(action.default),
        () => setBinding(action.id, action.default));
      reset.disabled = edited[action.id] === action.default;
      buttons.append(reset);
    }
    row.append(name, what, keys, buttons);
    return row;
  });
  keysBody.replaceChildren(...rows);
  const blocked = problems.some(p => p.blocks);
  saveButton.disabled = blocked || recording !== null;
  saveButton.title = blocked ? 'Fix the keys in red first' : 'Write them to the settings file';
}

function cell(className, text) {
  const td = document.createElement('td');
  td.className = className;
  if (text) td.textContent = text;
  return td;
}

function button(text, title, onClick) {
  const b = document.createElement('button');
  b.textContent = text;
  b.title = title;
  b.addEventListener('click', onClick);
  return b;
}

function setBinding(id, combination) {
  edited[id] = combination;
  savedLine.textContent = '';
  check();
}

function startRecording(id) {
  recording = id;
  held = '';
  render();
}

function stopRecording() {
  if (recording === null) return;
  recording = null;
  held = '';
  render();
}

window.addEventListener('keydown', event => {
  if (recording === null) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.repeat) return;
  if (event.keyCode === VK_ESCAPE && recording !== 'close' && !modifiersOf(event)) {
    stopRecording();
    return;
  }
  if (MODIFIER_VKS.includes(event.keyCode)) {
    held = modifiersOf(event) || '';
    render();
    return;
  }
  if (event.metaKey) {
    held = 'The Windows key can\'t be part of a hotkey: press another';
    render();
    return;
  }
  const name = namesByVk[event.keyCode];
  if (!name) {
    held = `${modifiersOf(event)}${event.code || event.key} can't be a hotkey: press another`;
    render();
    return;
  }
  const id = recording;
  recording = null;
  held = '';
  setBinding(id, modifiersOf(event) + name);
}, true);

window.addEventListener('keyup', event => {
  if (recording === null) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.keyCode === VK_PRINT_SCREEN && !event.metaKey) {
    const id = recording;
    recording = null;
    setBinding(id, modifiersOf(event) + namesByVk[VK_PRINT_SCREEN]);
  } else if (MODIFIER_VKS.includes(event.keyCode)) {
    held = modifiersOf(event);
    render();
  }
}, true);

document.getElementById('reset-all').addEventListener('click', () => {
  stopRecording();
  edited = Object.fromEntries(actions.map(a => [a.id, a.default]));
  savedLine.textContent = '';
  check();
});

capturesBox.addEventListener('change', async () => {
  const on = capturesBox.checked;
  try {
    await invoke('settings_captures', { on });
    capturesLine.textContent = on ? 'Saved: captures on.' : 'Saved: captures off.';
  } catch (e) {
    capturesBox.checked = !on;
    capturesLine.textContent = 'Not saved: ' + e;
  }
});

const realmsBox = document.getElementById('realms');
const realmLine = document.getElementById('realm-saved');
let realmSaved = '';

function showRealms(realms, picked) {
  realmSaved = picked;
  realmLine.textContent = '';
  realmsBox.replaceChildren(...realms.map(realm => {
    const label = document.createElement('label');
    label.className = 'switch';
    const radio = document.createElement('input');
    radio.type = 'radio';
    radio.name = 'realm';
    radio.value = realm.key;
    radio.checked = realm.key === picked;
    radio.addEventListener('change', () => pickRealm(realm));
    label.append(radio, ' ' + realm.label);
    return label;
  }));
}

async function pickRealm(realm) {
  try {
    await invoke('settings_realm', { key: realm.key });
    realmSaved = realm.key;
    realmLine.textContent = `Saved: prices in ${realm.label}.`;
  } catch (e) {
    const was = realmsBox.querySelector(`input[value="${realmSaved}"]`);
    if (was) was.checked = true;
    realmLine.textContent = 'Not saved: ' + e;
  }
}

saveButton.addEventListener('click', async () => {
  try {
    const path = await invoke('settings_save', { bindings: edited });
    saved = { ...edited };
    notesBox.replaceChildren();
    savedLine.textContent = `Saved to ${path}: the overlay takes them up within a few seconds.`;
    render();
  } catch (e) {
    savedLine.textContent = 'Not saved: ' + e;
  }
});

async function start() {
  if (startTab === 'settings') {
    await showTab('settings');
    loaded();
    await nextFrame();
  }
  poll();
}
start();
