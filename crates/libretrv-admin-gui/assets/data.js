// The data files: what chests, boxes, bosses and mobs give, and the other numbers of the game.
// Each is a text that an owner changes here, checks and saves.
import {
  api, bytes, can, confirmDialog, el, empty, facts, link, load, notice, page, perform, read, refresh, section, sentence, table, tag, toast,
} from './ui.js';
import { reloaded } from './controls.js';

const ABOUT = {
  'loot_tags.yaml': 'What mobs, bosses and dungeon chests drop',
  'lootboxes.yaml': 'What boxes and piñatas give',
  'delves/loot.yaml': 'What delve chests and the vault give',
  'geode/timed_loot.yaml': 'What eggs and reliquaries give in the Geode',
  'stash_groups.yaml': 'The collectables that stashes give',
  'forge.yaml': 'Gem rerolls, gem levels, star gains and auras',
  'gear_values.yaml': 'The stats of gear and gems',
  'rewards.yaml': 'What quests, the Star Bar, Paragon levels and five-star dungeons pay',
  'loot.yaml': 'What loot and gem boxes each zone level gives',
  'tuning.yaml': 'Health, damage, invasions, rampages and other rules',
  'mobs.yaml': 'The mobs and who each of them is',
  'mob_tiers.yaml': 'How strong mobs are in each zone level',
  'spawn_layers.yaml': 'Which mobs walk the open ground of each zone',
  'fishing.yaml': 'Fishing: what the game files do not say',
  'clubs.yaml': 'Clubs and club worlds',
  'liquids.yaml': 'How water and lava flow',
  'biomes.yaml': 'The biomes and who lives in them',
  'traps.yaml': 'The traps of dungeons',
  'merchants.yaml': 'What merchants sell and for how much',
  'events.yaml': 'The calendar of events and weekly bonuses',
  'challenges.yaml': 'The hourly challenges',
  'five_star.yaml': 'The five-star dungeons',
  'subclass.yaml': 'How strong the subclasses are',
  'new_account.yaml': 'What a new player starts with',
  'delves/plan.yaml': 'How delves are built and who waits in them',
  'delves/mods.yaml': 'The modifiers of delves',
  'delves/coins.yaml': 'The coins of delves',
};
const WHEN = {
  now: ['Change at once', 'A saved change holds from that moment, in open worlds too.'],
  new_worlds: ['Change in new worlds', 'Worlds that are open keep the old numbers until they end.'],
  restart: ['Change after a restart', 'The server reads these when it starts.'],
};

const at = (file) => `#/data/${encodeURIComponent(file)}`;

function stateOf(row) {
  if (row.waits && row.when === 'restart') return tag('waits for a restart', 'wait');
  if (row.waits) return tag('changed on the host, reload to use it', 'wait');
  if (row.builtin_moved) return tag('the usual one changed since', 'wait');
  return row.own ? tag('yours', 'in') : tag('as usual');
}

function files({ folder, files: rows }) {
  return el('div', { class: 'page' },
    folder ? null : notice('refused', 'Changes cannot be saved: trvd.yaml names no folder for them under world.data_dir.'),
    Object.entries(WHEN).map(([when, [title, text]]) => section({ title, text }, table({
      rows: rows.filter((row) => row.when === when), open: (row) => at(row.file), none: 'None.',
      columns: [
        { title: 'File', main: true, value: (row) => row.file },
        { title: 'What is in it', value: (row) => ABOUT[row.file] || '' },
        { title: 'State', value: stateOf },
        { title: 'Size', end: true, value: (row) => bytes(row.bytes), raw: (row) => row.bytes, unit: 'bytes' },
      ],
    }))));
}

const list = () => page({
  title: 'Drops and rules', lead: 'The files behind what the game gives and how strong things are.',
  actions: [el('button', { type: 'button', class: 'quiet', onclick: refresh }, 'Refresh')],
}, load(() => read('data.files'), files, { lines: 8 }));

// ----- what differs ------------------------------------------------------------------------

const CELLS_MAX = 4000000;

// The lines of `b` against those of `a`: [mark, line] with '-', '+' or ' '.
function differences(a, b) {
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start += 1;
  let end = 0;
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end += 1;
  const from = a.slice(start, a.length - end);
  const to = b.slice(start, b.length - end);
  const middle = [];
  if (from.length * to.length > CELLS_MAX) {
    middle.push(...from.map((line) => ['-', line]), ...to.map((line) => ['+', line]));
  } else {
    const width = to.length + 1;
    const same = new Uint32Array((from.length + 1) * width);
    for (let i = from.length - 1; i >= 0; i -= 1) {
      for (let j = to.length - 1; j >= 0; j -= 1) {
        same[i * width + j] = from[i] === to[j] ? same[(i + 1) * width + j + 1] + 1 : Math.max(same[(i + 1) * width + j], same[i * width + j + 1]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < from.length || j < to.length) {
      if (i < from.length && j < to.length && from[i] === to[j]) { middle.push([' ', from[i]]); i += 1; j += 1; }
      else if (j >= to.length || (i < from.length && same[(i + 1) * width + j] >= same[i * width + j + 1])) { middle.push(['-', from[i]]); i += 1; }
      else { middle.push(['+', to[j]]); j += 1; }
    }
  }
  return [...a.slice(Math.max(0, start - 2), start).map((line) => [' ', line]), ...middle, ...a.slice(a.length - end, a.length - end + 2).map((line) => [' ', line])];
}

const LOOK = { '-': 'gone', '+': 'new', ' ': undefined };

function compared(before, after) {
  if (before === after) return empty('There is no difference.');
  const lines = differences(before.split('\n'), after.split('\n'));
  const near = (i) => lines.slice(Math.max(0, i - 2), i + 3).some(([mark]) => mark !== ' ');
  const shown = [];
  let skipped = false;
  lines.forEach((line, i) => {
    if (near(i)) { shown.push(line); skipped = false; } else if (!skipped) { shown.push([' ', '...']); skipped = true; }
  });
  return el('div', { class: 'diff', tabindex: '0' }, shown.map(([mark, line]) => el('div', { class: LOOK[mark] }, `${mark} ${line}`)));
}

// ----- one file ----------------------------------------------------------------------------

const LINE_HEIGHT = 20;

function editor(shown) {
  const { file, text, hash, when } = shown;
  const save = can('data.save');
  const box = el('textarea', { class: 'code', spellcheck: 'false', autocapitalize: 'off', wrap: 'off', 'aria-label': `The text of ${file}`, readonly: !save });
  box.value = text;
  const out = el('div', { class: 'outcome' });
  const now = () => box.value.replace(/\r\n?/g, '\n');
  const changed = () => now() !== text;

  const go = (from, to) => {
    box.focus();
    box.setSelectionRange(from, to);
    box.scrollTop = Math.max(0, (box.value.slice(0, from).split('\n').length - 6) * LINE_HEIGHT);
  };
  const find = el('input', { type: 'search', placeholder: 'Find in the text', 'aria-label': 'Find in the text' });
  const next = () => {
    const wanted = find.value.toLowerCase();
    if (!wanted) return;
    const all = box.value.toLowerCase();
    const found = [all.indexOf(wanted, box.selectionEnd), all.indexOf(wanted)].find((place) => place >= 0);
    if (found === undefined) toast(`"${find.value}" is not in it.`, 'refused'); else go(found, found + wanted.length);
  };
  find.addEventListener('keydown', (event) => { if (event.key === 'Enter') { event.preventDefault(); next(); } });

  const refused = (error) => {
    const line = Number((/\bline (\d+)/.exec(error.message) || [])[1]);
    const toLine = () => {
      const from = box.value.split('\n').slice(0, line - 1).reduce((sum, one) => sum + one.length + 1, 0);
      go(from, from + (box.value.slice(from).split('\n')[0] || '').length);
    };
    return notice('refused', el('p', {}, sentence(error.message)), line ? el('button', { type: 'button', class: 'quiet', onclick: toLine }, `Go to line ${line}`) : null);
  };
  const notes = (said) => (said.length ? el('ul', { class: 'plain-list' }, said.map((note) => el('li', {}, note))) : null);
  const busy = async (button, work) => {
    button.disabled = true;
    button.setAttribute('aria-busy', 'true');
    try { await work(); } finally { button.disabled = false; button.removeAttribute('aria-busy'); look(); }
  };

  const check = () => api('data.check', { file, text: now() });
  const checkButton = can('data.check') ? el('button', { type: 'button', class: 'quiet', onclick: () => busy(checkButton, async () => {
    const reply = await check();
    out.replaceChildren(reply.ok ? notice('done', el('p', {}, 'The server could run with this. Nothing is saved yet.'), notes(reply.result.notes)) : refused(reply.error));
  }) }, 'Check it') : null;
  const saveButton = save ? el('button', { type: 'button', class: 'main', onclick: () => busy(saveButton, async () => {
    const checked = await check();
    if (!checked.ok) { out.replaceChildren(refused(checked.error)); return; }
    const said = checked.result.notes.join(' ');
    if (!await confirmDialog({ title: `Save ${file}?`, text: `${WHEN[when][1]}${said ? ` ${said}` : ''}`, button: 'Save', danger: false })) return;
    const reply = await api('data.save', { file, text: now(), hash });
    if (!reply.ok) { out.replaceChildren(refused(reply.error)); return; }
    done(reply.result);
  }) }, 'Save and use it') : null;
  const done = (report) => {
    toast(when === 'restart' ? 'Saved. It holds after the next restart.' : 'Saved.');
    box.defaultValue = now();
    leave();
    last = { file, report };
    refresh();
  };
  const compareButton = el('button', { type: 'button', class: 'quiet', onclick: () => out.replaceChildren(compared(text, now())) }, 'Show my changes');
  const look = () => {
    const any = changed();
    if (saveButton) saveButton.disabled = !any;
    compareButton.hidden = !any;
  };
  box.addEventListener('input', look);
  look();

  const warn = (event) => { if (!box.isConnected) leave(); else if (changed()) event.preventDefault(); };
  const leave = () => window.removeEventListener('beforeunload', warn);
  window.addEventListener('beforeunload', warn);

  const back = (to, label, title, question) => (can('data.restore') ? el('button', { type: 'button', class: 'quiet', onclick: async () => {
    const reply = await perform({ title, method: 'data.restore', confirm: { text: question, button: label } }, { file, to, hash });
    if (!reply) return;
    if (reply.ok) done(reply.result); else out.replaceChildren(refused(reply.error));
  } }, label) : null);
  const against = (which, label) => el('button', { type: 'button', class: 'quiet', onclick: async () => {
    const reply = await api('data.show', { file, which });
    out.replaceChildren(reply.ok ? compared(reply.result.text, now()) : refused(reply.error));
  } }, label);

  return el('div', { class: 'page' },
    last && last.file === file ? said() : null,
    shown.builtin_moved ? notice('plain', 'An update of the server changed its own version of this file after you made yours. Compare the two and take over what you want.') : null,
    facts([['Holds', WHEN[when][1]], ['State', stateOf(shown)], ['Size', bytes(shown.bytes)]]),
    section({}, el('div', { class: 'finder' }, find, el('button', { type: 'button', class: 'quiet', onclick: next }, 'Next')), box,
      el('div', { class: 'form-end' }, saveButton, checkButton, compareButton), out),
    shown.own || shown.before ? section({ title: 'Older versions', text: 'The text before the last change is kept, so one step back is always possible.' }, el('div', { class: 'ways' },
      shown.own ? against('builtin', 'Compare with the usual one') : null,
      shown.before ? against('before', 'Compare with the one before') : null,
      shown.before ? back('before', 'Take back the last change', `Take back the last change of ${file}?`, 'The text from before it is used again.') : null,
      shown.own ? back('builtin', 'Use the usual one', `Use the usual ${file}?`, 'Your changes of this file are no longer used.') : null)) : null);
}

// What the last save did, shown once on the page drawn anew.
let last = null;
function said() {
  const { report } = last;
  last = null;
  return notice('done', reloaded(report));
}

const one = ({ file }) => page({
  title: file, lead: ABOUT[file], back: { href: '#/data', label: 'Drops and rules' },
}, load(() => read('data.show', { file }), editor, { lines: 10 }), el('p', { class: 'aside' }, 'A line that starts with # is a note and changes nothing. ', link('#/server/audit', 'Who changed what')));

export const routes = { data: list, 'data/:file': one };

export const places = [
  { title: 'Drops and rules', words: 'loot tables chances odds yaml data files tuning balance', href: '#/data', method: 'data.files' },
  { title: 'Check a data file', words: 'yaml valid loot', href: '#/data', method: 'data.check' },
  { title: 'Go back to an older data file', words: 'undo restore default built-in yaml', href: '#/data', method: 'data.restore' },
  ...Object.entries(ABOUT).map(([file, title]) => ({ title, words: `${file} data file change`, href: at(file), method: 'data.show' })),
];
