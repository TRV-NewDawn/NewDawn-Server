// The kit every area of the page is built from: the calls to trvd, the shared lists, words for
// times and sizes, and the parts of a page. Text from trvd is only ever put in the page as text.

const TOKEN = document.querySelector('meta[name="trv-token"]').content;

export let META = null;
// The methods trvd serves to this page (admin.role): all of them on the admin socket, the
// moderation ones on the moderator socket.
let allowed = null;
export let role = 'admin';
// The person this page acts for, {id, name, role}; null when its proxy names nobody.
export let me = null;

// The methods of the features that are off.
let off = new Set();

export function can(method) {
  return (!allowed || allowed.has(method)) && !off.has(method);
}

// Asks trvd which features are on; an older one has no such list.
export async function learnFeatures() {
  if (!can('feature.list')) return;
  const reply = await api('feature.list', undefined, { quiet: true });
  if (reply.ok) off = new Set(reply.result.features.filter((f) => !f.works).flatMap((f) => f.methods || []));
}

// ----- calls -------------------------------------------------------------------------------

export const activity = [];

// Calls `method` and gives {ok, result} or {ok: false, error}. Calls made to draw a page are
// `quiet`: they stay out of the activity list.
export async function api(method, params, { confirmed = false, quiet = false } = {}) {
  const body = { method };
  if (params !== undefined) body.params = params;
  if (confirmed) body.confirmed = true;
  let reply;
  try {
    const res = await fetch('/api/call', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-TRV-Token': TOKEN },
      body: JSON.stringify(body),
      credentials: 'same-origin',
      cache: 'no-store',
    });
    reply = await res.json();
    if (!reply.ok && reply.error.message.startsWith('cannot connect')) {
      reply.error.message = 'The game server does not answer. It may be stopped, or still starting.';
    }
  } catch {
    reply = { ok: false, error: { category: 'network', message: 'No answer. Check your connection, or sign in again by reloading the page.' } };
  }
  if (!quiet) {
    activity.unshift({ at: new Date(), method, params: shownParams(params, method), reply: shownReply(reply) });
    activity.length = Math.min(activity.length, 200);
    document.dispatchEvent(new Event('activity'));
    forget();
  }
  return reply;
}

// A quiet read: the result, or an Error with trvd's message.
export async function read(method, params) {
  const reply = await api(method, params, { quiet: true });
  if (reply.ok) return reply.result;
  throw new Error(sentence(reply.error.message));
}

// What the activity list keeps of a request: no Glyph id, no chat line.
function shownParams(params, method) {
  if (params === undefined) return undefined;
  const copy = JSON.parse(JSON.stringify(params));
  if (copy.glyph_account_id !== undefined) copy.glyph_account_id = '***';
  if (copy.action && copy.action.text !== undefined) copy.action.text = '(chat line not shown)';
  if (typeof copy.text === 'string') copy.text = `(${copy.text.length} characters)`;
  for (const key of ['code', 'password', 'secret', ...(method === 'webhook.save' ? ['url'] : [])]) if (copy[key] !== undefined) copy[key] = '(not kept)';
  return copy;
}

// Codes and tickets work like passwords, so the activity list never holds one.
function shownReply(reply) {
  if (!reply.ok || !reply.result || typeof reply.result !== 'object' || Array.isArray(reply.result)) return reply;
  const result = { ...reply.result };
  for (const key of ['ticket', 'code', 'secret']) if (typeof result[key] === 'string') result[key] = '(shown once, not kept)';
  if (Array.isArray(result.links)) result.links = `(${result.links.length}, not kept)`;
  return { ...reply, result };
}

// ----- shared lists ------------------------------------------------------------------------

const cache = new Map();
const KEEP_MS = 4000;

export function forget() {
  cache.clear();
}

function kept(key, make) {
  const held = cache.get(key);
  if (held && Date.now() - held.at < KEEP_MS) return held.value;
  const value = make();
  cache.set(key, { at: Date.now(), value });
  value.catch(() => cache.delete(key));
  return value;
}

// Every account, each with `session` when it is in now: {id, label, name, allowed, login,
// masked_glyph_id, import_state, imported_at, session}. Those in come first, then by name.
export function people() {
  return kept('people', async () => {
    const [accounts, status] = await Promise.all([read('account.list'), read('status')]);
    const sessions = new Map(status.sessions.map((s) => [s.account.id, s]));
    return accounts
      .map((a) => ({ ...a, name: nameOf(a), session: sessions.get(a.id) || null }))
      .sort((a, b) => (!a.session - !b.session) || a.name.localeCompare(b.name));
  });
}

export async function person(id) {
  return (await people()).find((p) => p.id === Number(id)) || null;
}

export function worlds() {
  return kept('worlds', () => read('world.list'));
}

export function puppets() {
  return kept('puppets', () => read('puppet.list'));
}

// ----- words -------------------------------------------------------------------------------

export function nameOf(account) {
  if (account === null || account === undefined) return 'nobody';
  if (typeof account !== 'object') return `account ${account}`;
  return account.label || account.login || `account ${account.id}`;
}

export function sentence(text) {
  const clean = String(text || '').trim();
  if (!clean) return 'The server gave no reason.';
  const first = clean[0].toUpperCase() + clean.slice(1);
  return /[.!?]$/.test(first) ? first : `${first}.`;
}

export function plural(n, one, many = `${one}s`) {
  return `${number(n)} ${n === 1 ? one : many}`;
}

export function number(n, digits = 0) {
  return n === null || n === undefined ? 'none' : Number(n).toLocaleString('en-GB', { maximumFractionDigits: digits });
}

// 'crafting_skill' as 'Crafting skill'.
export function words(key) {
  const text = String(key).replace(/[_.]+/g, ' ').trim();
  return text ? text[0].toUpperCase() + text.slice(1) : text;
}

// '2 days', '3 hours', '14 minutes' or '20 seconds'.
export function duration(seconds) {
  const s = Math.max(0, Math.round(seconds));
  if (s >= 172800) return plural(Math.floor(s / 86400), 'day');
  if (s >= 6000) return plural(Math.round(s / 3600), 'hour');
  if (s >= 120) return plural(Math.floor(s / 60), 'minute');
  return plural(s, 'second');
}

export function bytes(count) {
  let value = Number(count);
  for (const unit of ['B', 'KB', 'MB', 'GB']) {
    if (value < 1024 || unit === 'GB') return `${number(value, unit === 'B' ? 0 : 1)} ${unit}`;
    value /= 1024;
  }
  return '';
}

function asDate(value) {
  if (value instanceof Date) return value;
  if (typeof value === 'number') return new Date(value > 1e11 ? value : value * 1000);
  return new Date(value);
}

// A <time> that reads '3 hours ago' or 'in 5 days', the full local time on hover. `value` is
// an RFC 3339 text or a Unix time in seconds or milliseconds; `none` stands for a missing one.
export function when(value, none = 'never') {
  if (value === null || value === undefined || value === '') return none;
  const date = asDate(value);
  if (Number.isNaN(date.getTime())) return String(value);
  const away = (date - Date.now()) / 1000;
  // A span ahead is rounded, so a new week reads 'in 7 days'.
  const text = Math.abs(away) < 45 ? 'just now' : away < 0 ? `${duration(-away)} ago` : `in ${duration(away + (away > 172800 ? 43200 : 30))}`;
  return el('time', { datetime: date.toISOString(), title: date.toLocaleString('en-GB', { dateStyle: 'full', timeStyle: 'short' }) }, text);
}

// ----- nodes -------------------------------------------------------------------------------

export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key === 'class') node.className = value;
    else if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value === true ? '' : String(value));
  }
  put(node, children);
  return node;
}

function put(node, children) {
  for (const child of children.flat(Infinity)) {
    if (child === undefined || child === null || child === false || child === '') continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
}

export function icon(name) {
  const node = document.getElementById('icon').content.firstElementChild.cloneNode(true);
  node.firstElementChild.setAttribute('href', `#i-${name}`);
  return node;
}

let serial = 0;
export function newId(prefix = 'f') {
  serial += 1;
  return `${prefix}-${serial}`;
}

// ----- navigation --------------------------------------------------------------------------

export function go(href) {
  if (location.hash === href) refresh();
  else location.hash = href;
}

// Draws the current page again, from trvd's current state.
export function refresh() {
  forget();
  document.dispatchEvent(new Event('redraw'));
}

export function link(href, ...children) {
  return el('a', { href }, children);
}

export function playerLink(account, section = '') {
  const id = typeof account === 'object' ? account.id : account;
  return link(`#/players/${id}${section ? `/${section}` : ''}`, nameOf(account));
}

// ----- parts of a page ---------------------------------------------------------------------

// A whole page: {title, lead, back: {href, label}, actions: [node], tabs: [{href, label,
// current}]}, then its sections.
export function page({ title, lead, back, actions: buttons = [], tabs = [] }, ...children) {
  document.title = `${title}, New Dawn admin`;
  return el('div', { class: 'page' },
    back ? el('a', { class: 'back', href: back.href }, icon('back'), back.label) : null,
    el('div', { class: 'title' },
      el('div', {}, el('h1', { tabindex: '-1' }, title), lead ? el('p', { class: 'lead' }, lead) : null),
      buttons.filter(Boolean).length ? el('div', { class: 'title-actions' }, buttons) : null),
    tabs.length ? el('nav', { class: 'tabs', 'aria-label': `${title} sections` },
      tabs.map((tab) => el('a', { href: tab.href, 'aria-current': tab.current ? 'page' : undefined }, tab.label))) : null,
    children);
}

// A titled part of a page: {title, text, id, actions, wide}.
export function section({ title, text, id, actions: buttons = [] } = {}, ...children) {
  return el('section', { id, class: 'part' },
    title || buttons.length ? el('div', { class: 'part-head' }, title ? el('h2', {}, title) : null, buttons.length ? el('div', { class: 'part-actions' }, buttons) : null) : null,
    text ? el('p', { class: 'part-text' }, text) : null,
    children);
}

// Two columns that become one when there is no room.
export function columns(...children) {
  return el('div', { class: 'columns' }, children);
}

// Labelled values: [[label, value], ...]; a value left out is not shown.
export function facts(pairs) {
  return el('dl', { class: 'facts' }, pairs.filter((pair) => pair && pair[1] !== undefined && pair[1] !== null)
    .map(([label, value]) => el('div', {}, el('dt', {}, label), el('dd', {}, value))));
}

export function empty(text, ...children) {
  return el('div', { class: 'empty' }, el('p', {}, text), children);
}

// kind: 'done', 'refused' or 'plain'.
export function notice(kind, ...children) {
  return el('div', { class: `notice ${kind}`, role: kind === 'refused' ? 'alert' : 'status' }, kind === 'plain' ? null : el('span', { class: 'lamp', 'aria-hidden': 'true' }), el('div', {}, children));
}

// A state in a word: tone 'in' (lamp yellow), 'bad', 'wait' or 'quiet'.
export function tag(text, tone = 'quiet') {
  return el('span', { class: `tag ${tone}` }, text);
}

// A player's name plate, lit while the player is in: `person` from people(), or {id, label}.
export function plate(who, { detail, section: part } = {}) {
  return el('a', { class: who.session ? 'plate in' : 'plate', href: `#/players/${who.id}${part ? `/${part}` : ''}` },
    el('span', { class: 'lamp', 'aria-hidden': 'true' }), el('strong', {}, nameOf(who)),
    el('span', { class: 'plate-detail' }, detail || (who.session ? '' : 'out')));
}

// Rows as a table on wide screens and as stacked entries on phones. `columns` are {title, value,
// end (right-aligned numbers), main (the row's name)}; `open` gives a row's address or a function
// to run; `buttons(row)` its actions. Past `more` rows a button shows the rest; `filter: true`
// puts a box above that keeps the rows holding what is typed. `compact: true` gives a phone two
// lines a row without labels: the main column with the `side` one at its right, then the others
// but the `wide` ones.
//
// A click on a column's title sorts by it: by its `raw(row)`, a value in `unit`, or by what it shows
// when it has none.
// `filter` also brings the button that saves the rows as CSV, and `views`, [[title, test(row)], ...],
// a choice of which rows show.
export function table({ columns: cols, rows, open, buttons, none = 'Nothing here.', more = 50, filter = false, views = [], compact = false, caption }) {
  if (!rows.length) return empty(none);
  const holder = el('div', { class: compact ? 'table compact' : 'table' });
  const texts = new Map();
  let typed = '';
  let shown = more;
  let sorted = null;
  let only = 0;
  const main = Math.max(0, cols.findIndex((c) => c.main));
  const picked = () => {
    let found = only ? rows.filter(views[only - 1][1]) : rows;
    if (typed) {
      found = found.filter((row) => {
        if (!texts.has(row)) texts.set(row, cols.map((c) => { const v = c.value(row); return v instanceof Node ? v.textContent : v; }).join(' ').toLowerCase());
        return texts.get(row).includes(typed);
      });
    }
    return sorted ? inOrder(found, cols[sorted.by], sorted.down) : found;
  };
  // The first click on numbers and times shows the largest first.
  const sortBy = (by) => {
    const falls = rows.some((row) => ['number', 'object'].includes(typeof rawOf(cols[by], row)));
    sorted = !sorted || sorted.by !== by ? { by, down: falls } : sorted.down === falls ? { by, down: !falls } : null;
    draw();
  };
  const head = (c, i) => {
    const down = sorted && sorted.by === i ? sorted.down : null;
    return el('th', { scope: 'col', class: c.end ? 'end' : undefined, 'aria-sort': down === null ? undefined : down ? 'descending' : 'ascending' },
      rows.length > 1 ? el('button', { type: 'button', class: 'sort', onclick: () => { sortBy(i); holder.querySelectorAll('.sort')[i]?.focus(); } }, c.title) : c.title);
  };
  const draw = () => {
    const found = picked();
    const body = found.slice(0, shown).map((row) => {
      const target = open ? open(row) : null;
      return el('tr', { class: target ? 'opens' : undefined, onclick: target ? (event) => {
        if (event.target.closest('a, button, input, select') || String(getSelection())) return;
        if (typeof target === 'function') target(); else go(target);
      } : undefined }, cols.map((c, i) => {
        const value = c.value(row);
        const shownValue = value === undefined || value === null || value === '' ? el('span', { class: 'none' }, 'none') : value;
        const inner = i === main && typeof target === 'string' ? el('a', { href: target }, shownValue)
          : i === main && typeof target === 'function' ? el('button', { type: 'button', class: 'linklike', onclick: target }, shownValue) : shownValue;
        return el('td', { class: [c.end && 'end', c.whole && 'whole', c.side && 'side', c.wide && 'wide', i === main && 'main'].filter(Boolean).join(' ') || undefined, 'data-label': c.title }, inner);
      }), buttons ? el('td', { class: 'row-buttons' }, buttons(row)) : null);
    });
    holder.replaceChildren(
      found.length ? el('table', {}, caption ? el('caption', {}, caption) : null,
        el('thead', {}, el('tr', {}, cols.map(head), buttons ? el('th', { scope: 'col' }, el('span', { class: 'unseen' }, 'Actions')) : null)),
        el('tbody', {}, body)) : empty(typed ? `Nothing matches "${typed}".` : 'None of them now.'),
      found.length > shown ? el('button', { type: 'button', class: 'quiet', onclick: () => { shown += 200; draw(); } }, `Show more (${number(found.length - shown)} left)`) : '');
  };
  const box = filter && rows.length >= 8 ? el('input', { type: 'search', class: 'filter', placeholder: 'Filter this list', 'aria-label': 'Filter this list', autocomplete: 'off', oninput: () => { typed = box.value.trim().toLowerCase(); shown = more; draw(); } }) : null;
  const view = views.length ? el('select', { class: 'view', 'aria-label': 'Which ones to show', onchange: () => { only = Number(view.value); shown = more; draw(); } },
    [['Everyone', () => true], ...views].map(([title, test], i) => el('option', { value: i }, `${title} (${number(rows.filter(test).length)})`))) : null;
  // A phone has no column titles to press.
  const order = rows.length >= 8 ? el('select', { class: 'order', 'aria-label': 'Sort by', onchange: () => {
    const [by, down] = order.value.split(' ').map(Number);
    sorted = order.value ? { by, down: !!down } : null;
    draw();
  } }, el('option', { value: '' }, 'Usual order'), cols.flatMap((c, i) => [el('option', { value: `${i} 0` }, `${c.title}, lowest first`), el('option', { value: `${i} 1` }, `${c.title}, highest first`)])) : null;
  const save = filter ? el('button', { type: 'button', class: 'quiet', onclick: () => saveCsv(cols, picked()) }, 'Save as CSV') : null;
  // What the admin chose here, for the same table on the page drawn anew.
  holder.columns = cols.map((c) => c.title).join('|');
  holder.chosen = () => ({ typed: box ? box.value : '', shown, sorted, only });
  holder.choose = (was) => {
    if (box) { box.value = was.typed; typed = was.typed.trim().toLowerCase(); }
    if (view) { view.value = String(was.only); only = was.only; }
    if (order && was.sorted) order.value = `${was.sorted.by} ${Number(was.sorted.down)}`;
    ({ shown, sorted } = was);
    draw();
  };
  draw();
  return box || view || order || save ? el('div', {}, el('div', { class: 'table-tools' }, box, view, order, save), holder) : holder;
}

// What a cell sorts by and a CSV holds: a number, a Date, a text, or null when it is empty.
function rawOf(c, row) {
  const value = c.raw ? c.raw(row) : c.value(row);
  if (value === undefined || value === null || value === '') return null;
  if (typeof value === 'number' || value instanceof Date) return value;
  if (value instanceof HTMLTimeElement) return new Date(value.dateTime);
  const text = value instanceof Node ? value.textContent : Array.isArray(value) ? el('span', {}, value).textContent : String(value);
  return /^[-+]?\d{1,3}(,\d{3})*(\.\d+)?$/.test(text) ? Number(text.replace(/,/g, '')) : text;
}

function inOrder(rows, c, down) {
  const rank = (v) => (v === null ? 2 : typeof v === 'string' ? 1 : 0);
  const compare = (a, b) => rank(a) - rank(b) || (a === null ? 0
    : (typeof a === 'string' ? a.localeCompare(b, undefined, { numeric: true, sensitivity: 'base' }) : a - b) * (down ? -1 : 1));
  return rows.map((row) => [rawOf(c, row), row]).sort((a, b) => compare(a[0], b[0])).map(([, row]) => row);
}

export function saveFile(name, type, text) {
  const address = URL.createObjectURL(new Blob([text], { type }));
  el('a', { href: address, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(address), 10000);
}

// A cell of a CSV. A spreadsheet runs a text that begins with one of these as a formula, so it gets
// a quote in front.
export function csvCell(value) {
  if (value === null) return '';
  if (typeof value === 'number') return String(value);
  const text = value instanceof Date ? value.toISOString() : /^\s*[=+\-@\t\r]/.test(value) ? `'${value}` : value;
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

function saveCsv(cols, rows) {
  const lines = [cols.map((c) => csvCell(c.unit ? `${c.title} (${c.unit})` : c.title)), ...rows.map((row) => cols.map((c) => csvCell(rawOf(c, row))))];
  const name = document.title.split(',')[0].toLowerCase().replace(/[^a-z0-9]+/g, '-');
  saveFile(`${name}-${new Date().toISOString().slice(0, 10)}.csv`, 'text/csv;charset=utf-8', `\ufeff${lines.map((line) => line.join(',')).join('\r\n')}\r\n`);
}

// Draws `draw(await get())` in place, with grey bars while it waits and a way to try again when
// it fails. The node's `ready` settles once it is drawn.
export function load(get, draw, { lines = 3 } = {}) {
  const holder = el('div', { class: 'load', 'aria-busy': 'true' });
  const run = () => { holder.ready = fill(); };
  const fill = async () => {
    holder.replaceChildren(el('div', { class: 'bars' }, Array.from({ length: lines }, () => el('span'))));
    holder.setAttribute('aria-busy', 'true');
    try {
      const node = draw(await get(), run);
      holder.replaceChildren(...[node].flat().filter((n) => n !== null && n !== undefined && n !== false));
    } catch (error) {
      holder.replaceChildren(notice('refused', el('p', {}, error.message), el('button', { type: 'button', class: 'quiet', onclick: run }, 'Try again')));
    }
    holder.removeAttribute('aria-busy');
  };
  run();
  return holder;
}

// Any result as facts and tables, for the ones no page draws by hand.
export function describe(value, title) {
  if (value === null || value === undefined) return el('p', { class: 'none' }, 'nothing');
  if (Array.isArray(value)) {
    if (!value.length) return empty(title ? `No ${title}.` : 'Nothing here.');
    if (value.every((v) => v && typeof v === 'object' && !Array.isArray(v))) {
      const keys = [...new Set(value.flatMap((v) => Object.keys(v)))];
      return table({ rows: value, filter: true, columns: keys.map((key) => ({ title: words(key), end: value.every((v) => typeof v[key] === 'number'), value: (row) => plain(key, row[key]) })) });
    }
    return el('ul', { class: 'plain-list' }, value.map((v) => el('li', {}, plain('', v))));
  }
  if (typeof value !== 'object') return el('p', {}, plain('', value));
  const simple = [];
  const rest = [];
  for (const [key, v] of Object.entries(value)) {
    const big = v && typeof v === 'object' && !isAccount(v) && !(Array.isArray(v) && v.length < 5 && v.every((x) => typeof x !== 'object'));
    (big ? rest : simple).push([key, v]);
  }
  return el('div', { class: 'described' }, simple.length ? facts(simple.map(([key, v]) => [words(key), plain(key, v)])) : null,
    rest.map(([key, v]) => el('div', { class: 'described-part' }, el('h3', {}, words(key)), describe(v, words(key).toLowerCase()))));
}

function isAccount(v) {
  return v && typeof v === 'object' && 'id' in v && 'label' in v && Object.keys(v).length === 2;
}

const TIME_KEY = /(_at|^ts|_since|_seen|^from|^to|^first|^last|_ends|ends|starts|_start|_until)$/;

function plain(key, v) {
  if (v === null || v === undefined || v === '') return el('span', { class: 'none' }, 'none');
  if (v instanceof Node) return v;
  if (isAccount(v)) return playerLink(v);
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  if (TIME_KEY.test(key) && (typeof v === 'string' ? /^\d{4}-\d\d-\d\dT/.test(v) : v > 1e9)) return when(v);
  if (typeof v === 'number') return number(v, 2);
  if (Array.isArray(v)) return v.length ? v.map((x) => (typeof x === 'number' ? number(x, 1) : typeof x === 'object' ? JSON.stringify(x) : x)).join(', ') : el('span', { class: 'none' }, 'none');
  return typeof v === 'object' ? JSON.stringify(v) : String(v);
}

// A code or ticket shown this once, with a button that copies it.
export function secret(value, text = 'Copy it now. It is not shown again.') {
  const copy = el('button', { type: 'button', class: 'quiet', onclick: async () => {
    await navigator.clipboard.writeText(value);
    toast('Copied.');
  } }, icon('copy'), 'Copy');
  return el('div', { class: 'secret' }, el('code', {}, value), copy, el('p', { class: 'hint' }, text));
}

// A line in the corner. A refusal stays until it is closed, the next line comes or the page changes.
export function toast(text, kind = 'done') {
  const refused = kind === 'refused';
  const node = el('div', { class: `toast ${kind}`, role: refused ? 'alert' : undefined }, el('span', { class: 'lamp', 'aria-hidden': 'true' }), el('span', {}, text),
    refused ? el('button', { type: 'button', class: 'bare', 'aria-label': 'Close', onclick: () => node.remove() }, icon('close')) : null);
  untoast();
  document.getElementById('toasts').append(node);
  if (!refused) setTimeout(() => node.remove(), 5000);
}

export function untoast() {
  document.querySelectorAll('#toasts .refused').forEach((node) => node.remove());
}

// Asks before something that cannot be undone or that other people feel. {title, text, button,
// danger, type: a word to type first}. Gives true once agreed.
export function confirmDialog({ title, text, button = 'Do it', danger = true, type }) {
  const dialog = document.getElementById('confirm');
  return new Promise((resolve) => {
    let agreed = false;
    const yes = el('button', { type: 'submit', class: danger ? 'danger' : 'main', disabled: !!type }, button);
    const id = newId();
    const box = type ? el('input', { id, autocomplete: 'off', oninput: () => { yes.disabled = box.value.trim() !== String(type); } }) : null;
    const cancel = el('button', { type: 'button', class: 'quiet', onclick: () => dialog.close() }, 'Cancel');
    dialog.replaceChildren(el('form', { method: 'dialog', onsubmit: () => { agreed = true; } },
      el('h2', { id: 'confirm-title' }, title), text ? el('p', {}, text) : null,
      box ? el('div', { class: 'field' }, el('label', { for: id }, 'Type ', el('strong', {}, type), ' to go on'), box) : null,
      el('div', { class: 'ask-buttons' }, cancel, yes)));
    dialog.addEventListener('close', () => resolve(agreed), { once: true });
    dialog.showModal();
    (box || cancel).focus();
  });
}

// ----- fields ------------------------------------------------------------------------------
//
// A field is {name, label, type, optional, value, options, help, placeholder, min, max}. It gives a
// value, or undefined when left empty (an optional field is then left out of the params). Types:
// text, email, digits, password, long (several lines), int, float, bool, select, choice, account, world, puppet, mob, item, file,
// vec3, ivec3, ivec2, stats. Those that name something of the game suggest it as you type.

function choices(spec) {
  const list = typeof spec.options === 'string' ? META[spec.options] : spec.options;
  return (list || []).map((choice, index) => (Array.isArray(choice) ? choice : [spec.indexed ? String(index) : String(choice), words(choice)]));
}

function readNumber(input, spec, integer) {
  const text = input.value.trim().replace(/[\s,](?=\d{3}\b)/g, '');
  if (text === '') return undefined;
  const value = Number(text);
  if (!Number.isFinite(value)) throw new Error('Type a number.');
  if (integer && !Number.isInteger(value)) throw new Error('Type a whole number.');
  if (spec.min !== undefined && value < spec.min) throw new Error(`Type ${number(spec.min, 2)} or more.`);
  if (spec.max !== undefined && value > spec.max) throw new Error(`Type ${number(spec.max, 2)} or less.`);
  return value;
}

// A list that fills itself from `get`, keeping what was chosen.
function lazySelect(id, spec, get, first) {
  const select = el('select', { id }, el('option', { value: spec.value === undefined ? '' : String(spec.value) }, 'Loading'));
  get().then((rows) => {
    const wanted = select.value;
    select.replaceChildren(el('option', { value: '' }, spec.optional ? (spec.placeholder || 'Leave out') : first),
      ...rows.map(([value, text]) => el('option', { value: String(value) }, text)));
    select.value = wanted;
    if (select.selectedIndex < 0) select.value = '';
  }, () => select.replaceChildren(el('option', { value: '' }, 'The list did not load')));
  return { node: select, read: () => (select.value === '' ? undefined : Number(select.value)), focus: select };
}

const SUGGESTED = 30;

// The rows that hold every word of the query, those that start with it first.
function matching(rows, query) {
  const wanted = query.toLowerCase().split(/\s+/).filter(Boolean);
  const text = (row) => [row.title, row.text, row.path, row.also, row.value].filter((part) => part !== undefined && part !== null).join(' ').toLowerCase();
  const starts = (row) => String(row.title).toLowerCase().startsWith(query.toLowerCase());
  return rows.filter((row) => { const all = text(row); return wanted.every((word) => all.includes(word)); }).sort((a, b) => starts(b) - starts(a));
}

// An input with suggestions under it. `find(query)` gives {rows, total}, each row {value, title,
// text, path, note, fill}: `fill` goes into the input (else the title), `note` under it once chosen.
//   free   takes a typed text that no row has, when it is true of the text
//   what   what to choose, for the message when the text is none of the rows
//   least  how many letters it takes before it looks
//   wait   how long to wait for more letters, in ms
//   known  gives the row of the value the field starts with
function suggest(spec, id, { find, free = () => false, what = 'one', least = 0, wait = 0, known }) {
  let picked = spec.value === undefined ? null : { value: spec.value };
  let last = [];
  let turn = 0;
  let timer = 0;
  const input = el('input', {
    id, placeholder: spec.placeholder, maxlength: spec.max, autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false',
    role: 'combobox', 'aria-autocomplete': 'list', 'aria-expanded': 'false', 'aria-controls': `${id}-list`,
  });
  const list = el('ul', { id: `${id}-list`, class: 'matches', role: 'listbox', 'aria-label': spec.label || words(spec.name), hidden: true, onmousedown: (event) => event.preventDefault() });
  const chosen = el('p', { class: 'hint chosen' });
  const fill = (row) => { input.value = row.fill || row.title; chosen.textContent = row.note || ''; };
  const close = () => {
    turn += 1;
    clearTimeout(timer);
    list.hidden = true;
    input.setAttribute('aria-expanded', 'false');
    input.removeAttribute('aria-activedescendant');
  };
  const pick = (row) => {
    picked = row;
    fill(row);
    close();
    input.dispatchEvent(new CustomEvent('pick', { detail: row, bubbles: true }));
  };
  const open = async (query) => {
    turn += 1;
    const mine = turn;
    if (query.length < least) { close(); return; }
    let found = { rows: [] };
    let trouble = null;
    try { found = await find(query); } catch (error) { trouble = error.message; }
    if (mine !== turn || document.activeElement !== input) return;
    last = found.rows;
    const rows = found.rows.slice(0, SUGGESTED);
    const total = found.total === undefined ? found.rows.length : found.total;
    if (!rows.length && !trouble && (!query || free(query))) { close(); return; }
    list.replaceChildren(...rows.map((row, i) => el('li', { role: 'option', id: `${id}-o${i}`, 'aria-selected': 'false', onmousedown: () => pick(row) },
      el('strong', {}, row.title), row.text ? [' ', el('span', {}, row.text)] : null, row.path && row.path !== row.title ? el('span', { class: 'path' }, row.path) : null)));
    if (!rows.length) list.append(el('li', { class: 'none' }, trouble || 'Nothing has that name.'));
    else if (total > rows.length) list.append(el('li', { class: 'none' }, `${number(rows.length)} of ${number(total)}. Type more to narrow it down.`));
    list.hidden = false;
    list.scrollTop = 0;
    input.setAttribute('aria-expanded', 'true');
  };
  const look = () => open(picked ? '' : input.value.trim());
  input.addEventListener('input', () => { picked = null; chosen.textContent = ''; clearTimeout(timer); timer = setTimeout(look, wait); });
  input.addEventListener('focus', () => { if (picked) input.select(); look(); });
  input.addEventListener('click', () => { if (list.hidden) look(); });
  input.addEventListener('blur', close);
  input.addEventListener('keydown', (event) => {
    if (list.hidden) {
      if (event.key === 'ArrowDown') { event.preventDefault(); look(); }
      return;
    }
    const typed = input.value.trim();
    if (event.key === 'Enter' && !input.hasAttribute('aria-activedescendant') && !picked && typed && !free(typed) && last.length) { event.preventDefault(); pick(last[0]); }
  });
  listKeys(input, list);
  if (picked && known) {
    known(spec.value).then((row) => {
      if (!picked || picked.value !== spec.value) return;
      if (row) { picked = row; fill(row); } else picked = null;
    }, () => { if (picked && picked.value === spec.value) input.value = String(spec.value); });
  }
  return { node: el('div', { class: 'picker' }, input, list, chosen), focus: input, read: () => {
    if (picked) return picked.value;
    const typed = input.value.trim();
    if (!typed) return undefined;
    const same = last.filter((row) => [row.fill, row.title, row.value].some((part) => part !== undefined && String(part).toLowerCase() === typed.toLowerCase()));
    if (same.length === 1) return same[0].value;
    if (free(typed)) return typed;
    throw new Error(`Choose ${what} from the list.`);
  } };
}

// Finds among all of `get`'s rows.
const among = (get) => async (query) => ({ rows: matching(await get(), query) });

// What was typed in fields with the same `recall` since this page was opened, the latest first.
const recalled = new Map();

function remember(spec, value) {
  if (!spec.recall || typeof value !== 'string') return;
  const before = recalled.get(spec.recall) || [];
  recalled.set(spec.recall, [value, ...before.filter((one) => one !== value)].slice(0, 20));
}

// The usual reasons to act against a player or an address.
export const WHY = ['Cheating', 'Spam in chat', 'Insulting others', 'Scamming in a trade', 'Came back on a new account', 'Offensive name', 'Offensive building'];

const playerRow = (p) => ({ value: p.id, title: p.name, text: p.session ? `in ${p.session.world || 'a world'}` : 'out', also: [p.login, p.id].filter(Boolean).join(' ') });
const worldRow = (w) => ({ value: w.id, title: w.name, text: [words(w.kind), w.players ? plural(w.players, 'player') : null].filter(Boolean).join(', ') });
const itemRow = (item) => ({ ...item, value: item.prefab, title: item.name || item.prefab, text: [item.rarity_name, item.item_type].filter(Boolean).map(words).join(', '), path: item.prefab, note: item.name ? item.prefab : '' });

const makers = {
  // With `names` (a kind of `name.search`, or a function that gives it), `options` or `recall`, it
  // suggests those and still takes what is typed; `within` is that method's param of the name.
  text(spec, id) {
    // A function gives one of several kinds, so it is asked for the kind at each search.
    const known = (kind) => can('name.search') && META.name_search_kinds.includes(kind);
    const asks = typeof spec.names === 'function' ? can('name.search') : known(spec.names);
    if (!asks && !spec.options && !spec.recall) {
      const input = el('input', { id, value: spec.value, placeholder: spec.placeholder, autocomplete: 'off', maxlength: spec.max });
      return { node: input, read: () => input.value.trim() || undefined };
    }
    const now = (part) => (typeof part === 'function' ? part() : part);
    const own = () => [...new Set([...(recalled.get(spec.recall) || []), ...(spec.options || [])])].map((text) => ({ value: text, title: text }));
    return suggest(spec, id, {
      wait: asks ? 180 : 0, free: () => true,
      known: async (value) => ({ value, title: value }),
      find: async (query) => {
        const mine = matching(own(), query);
        const kind = now(spec.names);
        if (!asks || !known(kind)) return { rows: mine };
        const params = { kind, query: query.slice(0, 64), limit: SUGGESTED };
        if (spec.within) params.within = now(spec.within);
        const reply = await read('name.search', params);
        const rows = reply.names.filter((one) => !mine.some((row) => row.value === one.name)).map((one) => ({ value: one.name, title: one.text || one.name, path: one.name, fill: one.name, note: one.text || '' }));
        return { rows: [...mine, ...rows], total: mine.length + reply.total };
      },
    });
  },
  email: (spec, id) => line(spec, id, { type: 'email', autocomplete: 'off', placeholder: spec.placeholder }),
  digits: (spec, id) => line(spec, id, { inputmode: 'numeric', autocomplete: 'one-time-code' }),
  password(spec, id) {
    const input = el('input', { id, type: 'password', autocomplete: 'new-password', maxlength: spec.max });
    return { node: input, read: () => input.value || undefined };
  },
  long(spec, id) {
    const input = el('textarea', { id, rows: 3, placeholder: spec.placeholder, maxlength: spec.max }, spec.value);
    return { node: input, read: () => input.value.trim() || undefined };
  },
  // A day and a time by the clock of some place, as '2027-01-15T18:00'.
  clock(spec, id) {
    const input = el('input', { id, type: 'datetime-local', value: spec.value });
    return { node: input, read: () => input.value.slice(0, 16) || undefined };
  },
  int(spec, id) {
    const input = el('input', { id, class: 'short', inputmode: spec.min < 0 ? 'text' : 'numeric', value: spec.value, placeholder: spec.placeholder, autocomplete: 'off' });
    return { node: input, read: () => readNumber(input, spec, true) };
  },
  float(spec, id) {
    const input = el('input', { id, class: 'short', inputmode: 'decimal', value: spec.value, placeholder: spec.placeholder, autocomplete: 'off' });
    return { node: input, read: () => readNumber(input, spec, false) };
  },
  bool(spec, id) {
    const input = el('input', { id, type: 'checkbox', checked: !!spec.value });
    return { node: input, read: () => input.checked };
  },
  select(spec, id) {
    const select = el('select', { id }, spec.optional ? el('option', { value: '' }, spec.placeholder || 'Leave out') : null,
      choices(spec).map(([value, text]) => el('option', { value, selected: value === String(spec.value) }, text)));
    if (spec.onchange) select.addEventListener('change', () => spec.onchange(select.value));
    return { node: select, read: () => (select.value === '' ? undefined : spec.indexed ? Number(select.value) : select.value) };
  },
  // One of a few, each [value, title, text, locked]; a locked one is shown and cannot be chosen.
  choice(spec, id) {
    const inputs = spec.options.map(([value, , , locked], i) => el('input', { type: 'radio', id: i ? `${id}-${i}` : id, name: id, value, checked: value === spec.value, disabled: locked && value !== spec.value }));
    const node = el('div', { class: 'choices', role: 'radiogroup', 'aria-label': spec.label || words(spec.name) },
      spec.options.map(([, title, text], i) => el('label', { class: 'choice' }, inputs[i], el('span', {}, el('strong', {}, title), text ? el('span', {}, text) : null))));
    return { node, focus: inputs[0], read: () => { const on = inputs.find((input) => input.checked); return on ? on.value : undefined; } };
  },
  account(spec, id) {
    return suggest({ placeholder: 'Type or choose a player', ...spec }, id, {
      what: 'a player', find: among(async () => (await people()).map(playerRow)),
      known: async (value) => { const p = await person(value); return p && playerRow(p); },
    });
  },
  world(spec, id) {
    const all = async () => (await worlds()).map(worldRow).sort((a, b) => a.title.localeCompare(b.title));
    return suggest({ placeholder: 'Type or choose a world', ...spec }, id, {
      what: 'a world', find: among(all), known: async (value) => (await all()).find((w) => w.value === Number(value)),
    });
  },
  puppet(spec, id) {
    return lazySelect(id, spec, async () => (await puppets()).map((p) => [p.id, `Puppet ${p.id}, account ${p.account}`]), 'Choose a puppet');
  },
  mob(spec, id) {
    return suggest({ placeholder: 'Type or choose a creature', ...spec }, id, {
      free: () => true, known: async (value) => ({ value, title: value }),
      find: among(async () => (await read('mob.list')).mobs.map((name) => ({ value: name, title: words(name), path: name, fill: name }))),
    });
  },
  // Finds an item by words of its name or its prefab path; `kind` narrows it (META.item_search_kinds).
  item(spec, id) {
    const find = async (query) => {
      const reply = await read('item.search', { query, kind: spec.kind || 'any', limit: SUGGESTED });
      return { rows: reply.matches.map(itemRow), total: reply.total };
    };
    return suggest({ placeholder: 'Type part of its name or path', ...spec }, id, {
      what: 'an item', least: 2, wait: 180, free: (text) => text.includes('/'), find,
      known: async (prefab) => (await find(prefab)).rows.find((row) => row.value === prefab) || itemRow({ prefab }),
    });
  },
  file(spec, id) {
    const input = el('input', { id, type: 'file', accept: spec.accept });
    return { node: input, read: async () => (input.files[0] ? { name: input.files[0].name, text: await input.files[0].text() } : undefined) };
  },
  vec3: (spec, id) => point(spec, id, ['x', 'y', 'z'], false),
  ivec3: (spec, id) => point(spec, id, ['x', 'y', 'z'], true),
  ivec2: (spec, id) => point(spec, id, ['x', 'z'], true),
  stats(spec, id) {
    const rows = el('div', { class: 'stat-rows' });
    const add = () => {
      if (rows.children.length >= META.limits.given_stats_max) return;
      const stat = el('select', { 'aria-label': 'Stat' }, META.stats.map((name) => el('option', { value: name }, words(name))));
      const amount = el('input', { class: 'short', placeholder: 'rolled', inputmode: 'decimal', 'aria-label': 'Amount' });
      const row = el('div', { class: 'stat-row' }, stat, amount, el('button', { type: 'button', class: 'bare', 'aria-label': 'Remove this stat', onclick: () => row.remove() }, icon('close')));
      row.stat = () => {
        const value = readNumber(amount, {}, false);
        return value === undefined ? { stat: stat.value } : { stat: stat.value, amount: value };
      };
      rows.append(row);
    };
    const button = el('button', { id, type: 'button', class: 'quiet', onclick: add }, 'Add a stat');
    return { node: el('div', {}, rows, button), focus: button, read: () => {
      const stats = [...rows.children].map((row) => row.stat());
      return stats.length ? stats : undefined;
    } };
  },
};

function line(spec, id, attrs) {
  const input = el('input', { id, value: spec.value, maxlength: spec.max, ...attrs });
  return { node: input, read: () => input.value.trim() || undefined };
}

function point(spec, id, axes, integer) {
  const inputs = axes.map((axis, i) => el('input', { id: i ? undefined : id, class: 'short', placeholder: axis, 'aria-label': axis, inputmode: 'text', autocomplete: 'off', value: spec.value ? spec.value[i] : undefined }));
  return { node: el('span', { class: 'point' }, inputs), focus: inputs[0], read: () => {
    const values = inputs.map((input) => readNumber(input, {}, integer));
    if (values.every((v) => v === undefined)) return undefined;
    if (values.some((v) => v === undefined)) throw new Error('Give every coordinate, or none.');
    return values;
  } };
}

// Up, down, enter and escape over a list of matches.
export function listKeys(input, list) {
  input.addEventListener('keydown', (event) => {
    const items = [...list.querySelectorAll('[role="option"]')];
    if (list.hidden || !items.length) return;
    let at = items.findIndex((item) => item.getAttribute('aria-selected') === 'true');
    if (event.key === 'ArrowDown') at = (at + 1) % items.length;
    else if (event.key === 'ArrowUp') at = (at <= 0 ? items.length : at) - 1;
    else if (event.key === 'Escape') { list.hidden = true; event.stopPropagation(); return; }
    else if (event.key === 'Enter' && at >= 0) { event.preventDefault(); items[at].dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true })); return; }
    else return;
    event.preventDefault();
    items.forEach((item, i) => item.setAttribute('aria-selected', String(i === at)));
    input.setAttribute('aria-activedescendant', items[at].id);
    items[at].scrollIntoView({ block: 'nearest' });
  });
}

export function field(spec) {
  const id = newId();
  const type = spec.type || 'text';
  const made = makers[type](spec, id);
  const target = made.focus || made.node;
  const error = el('p', { class: 'error', id: `${id}-error`, hidden: true });
  const hint = spec.help ? el('p', { class: 'hint', id: `${id}-hint` }, spec.help) : null;
  if (hint) target.setAttribute('aria-describedby', hint.id);
  const label = el('label', { for: id }, spec.label || words(spec.name), spec.optional && type !== 'bool' && !(spec.placeholder && (made.node.tagName === 'SELECT' || ['account', 'world'].includes(type))) ? el('span', { class: 'optional' }, ' optional') : null);
  const say = (message) => {
    error.textContent = message || '';
    error.hidden = !message;
    target.toggleAttribute('aria-invalid', !!message);
    if (message) target.setAttribute('aria-describedby', error.id);
  };
  const node = type === 'bool'
    ? el('div', { class: 'field check' }, made.node, label, hint, error)
    : el('div', { class: `field ${type}` }, label, made.node, hint, error);
  for (const change of ['input', 'pick']) node.addEventListener(change, () => say(''));
  return { node, spec, say, focus: () => target.focus(), read: made.read };
}

// ----- actions -----------------------------------------------------------------------------
//
// An action is one admin method as a form: {title, text, method, fields, fixed, build(values),
// submit, danger, confirm, done(result, params), then}.
//   text     one plain sentence on what it does
//   fixed    params that are not asked, such as {account: 3} on a player's page
//   build    makes the params of the values when they are not the values themselves
//   confirm  {title, text, button, type}, or a function of the params that gives one or null
//   done     what to say or show once it worked: a text, a node, or nothing for the plain result
//   then     run after it worked; `refresh` draws the page again
//   extra    a node beside the button
//   send     makes the calls itself and gives one reply for them all
//   instead  given the values, does something else than the call and says so with true
// It is null when trvd does not serve the method to this page.

const NEEDS_CONFIRM_PARAM = ['world.reset', 'world.regen', 'account.reset_profile', 'account.restore', 'account.delete', 'import.skip'];

function isDryRun(method, params) {
  return (method === 'import.apply' && params && params.dry_run)
    || (['gear.restat', 'account.reclaim_names'].includes(method) && !(params && params.apply));
}

// Asks when it must, calls, and gives the reply; null when the admin said no.
export async function perform(spec, params) {
  let confirmed = false;
  if ((META.destructive.includes(spec.method) || spec.confirm) && !isDryRun(spec.method, params)) {
    const question = typeof spec.confirm === 'function' ? spec.confirm(params) : spec.confirm;
    if (question !== null) {
      if (!await confirmDialog({ title: `${spec.title}?`, text: 'This cannot be undone.', button: spec.submit || spec.title, ...question })) return null;
    }
    confirmed = true;
  }
  const sent = NEEDS_CONFIRM_PARAM.includes(spec.method) ? { ...params, confirm: true } : params;
  return api(spec.method, sent, { confirmed });
}

// The refusal of an action that waits for a second admin is no failure.
const waits = (reply) => !reply.ok && reply.error.category === 'waiting';

// The same action on the page drawn anew has the same key.
function keyOf(spec) {
  return [spec.method, spec.title, JSON.stringify(spec.fixed || {})].join(' ');
}

function finished(spec, result, params) {
  const said = spec.done ? spec.done(result, params) : undefined;
  if (said === undefined || said === null) return notice('done', el('p', {}, 'Done.'), describe(result));
  return notice('done', typeof said === 'string' ? el('p', {}, said) : said);
}

export function form(spec) {
  if (!can(spec.method)) return null;
  const fields = (spec.fields || []).filter(Boolean).map(field);
  const out = el('div', { class: 'outcome' });
  const danger = spec.danger ?? META.destructive.includes(spec.method);
  const submit = el('button', { type: 'submit', class: spec.kind || (danger ? 'danger' : 'main') }, spec.submit || spec.title);
  const send = async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    const values = {};
    let wrong = null;
    for (const f of fields) {
      f.say('');
      try {
        const value = await f.read();
        if (value !== undefined) values[f.spec.name] = value;
        else if (!f.spec.optional) throw new Error('This is needed.');
      } catch (error) {
        f.say(error.message);
        wrong = wrong || f;
      }
    }
    if (wrong) { wrong.focus(); return; }
    if (spec.instead && spec.instead(values)) { node.dirty = false; return; }
    let params;
    try {
      const built = spec.build ? spec.build(values) : values;
      params = { ...spec.fixed, ...built };
      if (!Object.keys(params).length) params = undefined;
    } catch (error) {
      out.replaceChildren(notice('refused', error.message));
      return;
    }
    submit.disabled = true;
    submit.setAttribute('aria-busy', 'true');
    const reply = spec.send ? await spec.send(params) : await perform(spec, params);
    submit.disabled = false;
    submit.removeAttribute('aria-busy');
    if (!reply) return;
    if (waits(reply)) { node.dirty = false; out.replaceChildren(notice('done', sentence(reply.error.message))); return; }
    if (!reply.ok) { out.replaceChildren(notice('refused', sentence(reply.error.message))); return; }
    for (const f of fields) remember(f.spec, values[f.spec.name]);
    if (spec.then === refresh) {
      const said = spec.done ? spec.done(reply.result, params) : 'Done.';
      if (typeof said === 'string') { node.dirty = false; node.sent = true; toast(said); refresh(); return; }
    }
    out.replaceChildren(finished(spec, reply.result, params));
    if (spec.then && spec.then !== refresh) spec.then(reply.result, params);
  };
  const node = el('form', { class: 'form', novalidate: true, 'data-key': keyOf(spec), onsubmit: send }, fields.map((f) => f.node),
    el('div', { class: 'form-end' }, submit, spec.extra), out);
  for (const change of ['input', 'change', 'pick']) node.addEventListener(change, () => { node.dirty = true; });
  return node;
}

// An action folded under its title and sentence; `open: true` starts it unfolded.
export function action(spec) {
  const inner = form(spec);
  if (!inner) return null;
  const danger = spec.danger ?? META.destructive.includes(spec.method);
  return el('details', { class: danger ? 'action danger' : 'action', open: spec.open, 'data-method': spec.method, 'data-key': keyOf(spec) },
    el('summary', {}, el('span', { class: 'action-title' }, spec.title), el('span', { class: 'action-text' }, spec.text), icon('open')), inner);
}

// A list of folded actions; nothing when trvd serves none of them.
export function actions(...specs) {
  const nodes = specs.flat().filter(Boolean).map((spec) => (spec instanceof Node ? spec : action(spec))).filter(Boolean);
  return nodes.length ? el('div', { class: 'actions' }, nodes) : null;
}

// A button that makes one call at once: an action without fields, `label` its text, `kind` its
// look (main, quiet, danger, bare).
export function quick(spec) {
  if (!can(spec.method)) return null;
  const button = el('button', { type: 'button', class: spec.kind || 'quiet', onclick: async () => {
    button.disabled = true;
    const reply = await perform(spec, spec.fixed);
    button.disabled = false;
    if (!reply) return;
    if (!reply.ok) { toast(sentence(reply.error.message), waits(reply) ? 'done' : 'refused'); return; }
    const said = spec.done ? spec.done(reply.result) : 'Done.';
    if (typeof said === 'string') toast(said);
    else if (said) button.after(notice('done', said));
    if (spec.then) spec.then(reply.result);
  } }, spec.icon ? icon(spec.icon) : null, spec.label || spec.title);
  return button;
}

// ----- start -------------------------------------------------------------------------------

export async function begin() {
  const res = await fetch('/api/meta', { headers: { 'X-TRV-Token': TOKEN }, credentials: 'same-origin', cache: 'no-store' });
  if (!res.ok) throw new Error('The admin page could not start. Reload it to sign in again.');
  META = await res.json();
  const reply = await api('admin.role', undefined, { quiet: true });
  if (reply.ok) {
    allowed = new Set(reply.result.methods);
    role = reply.result.role;
    me = reply.result.person || null;
  } else if (reply.error.category === 'forbidden') throw new Error(sentence(reply.error.message));
  await learnFeatures();
}
