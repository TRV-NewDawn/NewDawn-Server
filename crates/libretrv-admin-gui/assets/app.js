// The admin page's shell: the areas, the address of each page, the search box and the activity
// list. Each area is a module that gives `routes` (address to page) and `places` (what the search
// box finds in it).
import {
  activity, api, begin, can, el, empty, forget, icon, link, listKeys, me, notice, page, people, plural, read, sentence, untoast, when, worlds,
} from './ui.js';
import * as overview from './overview.js';
import * as players from './players.js';
import * as give from './give.js';
import * as area from './worlds.js';
import * as clubs from './clubs.js';
import * as access from './access.js';
import * as server from './server.js';
import * as tools from './tools.js';
import { roleName } from './admins.js';

// An area shows when trvd serves one of `needs` to this page.
const AREAS = [
  { key: '', label: 'Overview', icon: 'overview', module: overview, needs: ['status'] },
  { key: 'players', label: 'Players', icon: 'players', module: players, needs: ['account.list'] },
  { key: 'give', label: 'Give', icon: 'give', module: give, needs: ['inventory.grant'] },
  { key: 'worlds', label: 'Worlds', icon: 'worlds', module: area, needs: ['world.list'] },
  { key: 'clubs', label: 'Clubs', icon: 'clubs', module: clubs, needs: ['club.list'] },
  { key: 'access', label: 'Access', icon: 'access', module: access, needs: ['auth.status', 'access.denied', 'api.status'] },
  { key: 'server', label: 'Server', icon: 'server', module: server, needs: ['server.state'] },
  { key: 'tools', label: 'Test tools', icon: 'tools', module: tools, needs: ['puppet.list'] },
];
// How many areas the bar at the foot of a phone holds beside More.
const ON_PHONE = 4;

const view = document.getElementById('view');
let mine = AREAS;

// ----- addresses ---------------------------------------------------------------------------

function here() {
  return location.hash.replace(/^#\/?/, '').split('/').filter(Boolean).map((part) => {
    try { return decodeURIComponent(part); } catch { return part; }
  });
}

// The page of `parts`: a route is an address like 'players/:id/:section?', its last parts
// optional when they end in '?'. A fixed word wins over a ':name'.
function find(parts) {
  let best = null;
  for (const { key, module } of mine) {
    for (const [path, make] of Object.entries(module.routes)) {
      const wanted = path.split('/').filter(Boolean);
      const needed = wanted.filter((w) => !w.endsWith('?')).length;
      if (parts.length < needed || parts.length > wanted.length) continue;
      const params = {};
      let fixed = 0;
      const fits = wanted.every((w, i) => {
        if (w.startsWith(':')) { params[w.replace(/[:?]/g, '')] = parts[i]; return true; }
        fixed += 1;
        return w === parts[i];
      });
      if (fits && (!best || fixed > best.fixed)) best = { fixed, area: key, draw: () => make(params) };
    }
  }
  return best;
}

let started = false;
let turns = 0;

function make(found) {
  try {
    return found ? found.draw() : page({ title: 'No such page' }, empty('Nothing lives at this address.', link('#/', 'Back to the overview')));
  } catch (error) {
    return page({ title: 'This page failed' }, notice('refused', error.message));
  }
}

function put(node, at) {
  view.replaceChildren(node);
  window.scrollTo(0, at);
  const tab = view.querySelector('.tabs [aria-current]');
  if (tab) tab.parentElement.scrollLeft = tab.offsetLeft - tab.parentElement.offsetLeft - 16;
}

// Goes to the page the address names.
function draw() {
  turns += 1;
  untoast();
  const found = find(here());
  put(make(found), 0);
  view.removeAttribute('aria-busy');
  const title = view.querySelector('h1');
  if (started && title) title.focus({ preventScroll: true });
  started = true;
  document.querySelectorAll('[data-area]').forEach((a) => {
    if (found && a.dataset.area === found.area) a.setAttribute('aria-current', 'page'); else a.removeAttribute('aria-current');
  });
  document.getElementById('more-button').classList.toggle('on', !!found && mine.findIndex((a) => a.key === found.area) >= ON_PHONE);
}

// Draws the same page again from trvd's state. The one in sight stays until the new one is whole.
// `alone`: nobody asked for it, so it gives way to what the admin does, and to a page that failed.
async function redraw({ alone = false } = {}) {
  turns += 1;
  const turn = turns;
  if (!alone) view.setAttribute('aria-busy', 'true');
  const node = make(find(here()));
  node.hidden = true;
  view.append(node);
  await whole(node);
  if (turn !== turns) { node.remove(); return; }
  const old = view.firstElementChild;
  const failed = broken(node) && !broken(old);
  if (alone && (occupied() || failed)) {
    if (failed) stale(old);
    node.remove();
    return;
  }
  const active = document.activeElement;
  const inside = old.contains(active);
  const next = inside ? twinOf(old, node, active) : null;
  keep(old, node, active);
  light(old, node);
  node.hidden = false;
  put(node, window.scrollY);
  if (inside) {
    const target = view.contains(active) ? active : next && view.contains(next) ? next : view;
    target.focus({ preventScroll: true });
    if (target !== active && target.matches('input.filter')) target.setSelectionRange(active.selectionStart, active.selectionEnd);
  }
  view.removeAttribute('aria-busy');
}

// What stands for `active` in the page drawn anew: the same link, button or box, by its words and
// its place among those that are the same.
function twinOf(old, node, active) {
  const sign = (one) => [one.getAttribute('href'), one.className, one.getAttribute('aria-label'), one.matches('input, select, textarea') ? '' : one.textContent,
    one.closest('[data-key]')?.dataset.key].join('|');
  const like = (root) => [...root.querySelectorAll(active.tagName)].filter((one) => sign(one) === sign(active));
  const twins = like(node);
  return twins[like(old).indexOf(active)] || twins[0] || null;
}

// ----- the overview by itself --------------------------------------------------------------

const EVERY_MS = 15000;
let drawnAt = Date.now();

const broken = (node) => !!node.querySelector('.load[aria-busy], .load > .notice.refused');

// Whether drawing the page now would get in the way of the admin.
function occupied() {
  return document.hidden || !!document.querySelector('dialog[open], .matches:not([hidden]), button[aria-busy]') || !!String(getSelection());
}

function stale(old) {
  const line = old.querySelector('.kept-current');
  if (line) line.replaceChildren('Could not refresh. This is how it was ', when(drawnAt), '.');
}

function tick() {
  if (here().length || Date.now() - drawnAt < EVERY_MS || occupied() || view.hasAttribute('aria-busy')) return;
  const before = view.firstElementChild;
  drawnAt += EVERY_MS;
  forget();
  redraw({ alone: true }).then(() => { if (view.firstElementChild !== before) { drawnAt = Date.now(); serverLine(); } });
}

setInterval(tick, 1000);
document.addEventListener('visibilitychange', tick);

const WAIT_MS = 6000;

// Until each part of `node` that loads has loaded, or it took too long.
function whole(node) {
  const settle = async () => {
    for (;;) {
      const busy = [...node.querySelectorAll('.load[aria-busy]')];
      if (!busy.length) return;
      await Promise.all(busy.map((part) => part.ready));
    }
  };
  return Promise.race([settle(), new Promise((done) => { setTimeout(done, WAIT_MS); })]);
}

// What the admin has begun on the old page goes to the new one: forms half filled in, a code shown
// once, unfolded actions and filters.
function keep(old, node, active) {
  const all = (root, what) => [...root.querySelectorAll(what)];
  const twin = (what, key) => {
    const same = all(node, what).filter((one) => one.dataset.key === key);
    return same.length === 1 ? same[0] : null;
  };
  const begun = (form) => form.dirty || form.querySelector('.outcome .secret') || (!form.sent && form.contains(active) && active.matches('input, textarea, select'));
  for (const fold of all(old, 'details[data-key][open]')) {
    const other = twin('details[data-key]', fold.dataset.key);
    const form = fold.querySelector('form');
    if (other && !(form && form.sent)) other.open = true;
  }
  for (const button of all(old, 'button[aria-expanded="true"]')) {
    const other = all(node, 'button[aria-expanded="false"]').find((one) => one.textContent === button.textContent);
    if (other) other.click();
  }
  for (const form of all(old, 'form[data-key]').filter(begun)) {
    const other = twin('form[data-key]', form.dataset.key);
    if (!other) continue;
    for (let up = other.parentElement; up && up !== node; up = up.parentElement) up.hidden = false;
    other.replaceWith(form);
  }
  const tables = all(node, '.table');
  const place = new Map();
  for (const was of all(old, '.table')) {
    const nth = place.get(was.columns) || 0;
    place.set(was.columns, nth + 1);
    const other = tables.filter((one) => one.columns === was.columns)[nth];
    if (other) other.choose(was.chosen());
  }
}

// Lights the rows and facts the old page did not have; how long ago something was does not count.
function light(old, node) {
  const said = (part) => {
    const copy = part.cloneNode(true);
    copy.querySelectorAll('time').forEach((time) => time.remove());
    return copy.textContent.replace(/[\d,]+ (second|minute|hour|day)s?\b/g, '');
  };
  if (old.querySelector('.load[aria-busy]')) return;
  const what = 'tbody tr, .rows > li, .facts > div';
  const before = new Set([...old.querySelectorAll(what)].map(said));
  node.querySelectorAll(what).forEach((part) => part.classList.toggle('changed', !before.has(said(part))));
}

// ----- the rail ----------------------------------------------------------------------------

function areaLink(item, extra) {
  return el('a', { href: `#/${item.key}`, 'data-area': item.key, class: extra }, icon(item.icon), el('span', {}, item.label));
}

function buildNav() {
  const more = document.getElementById('more');
  document.getElementById('nav').replaceChildren(...mine.map((item, i) => areaLink(item, i >= ON_PHONE ? 'spare' : undefined)),
    el('button', { type: 'button', id: 'more-button', onclick: () => more.showModal() }, icon('more'), el('span', {}, 'More')));
  more.replaceChildren(el('nav', { 'aria-label': 'More areas' }, mine.slice(ON_PHONE).map((item) => areaLink(item)),
    el('button', { type: 'button', onclick: () => { more.close(); openActivity(); } }, icon('history'), el('span', {}, 'Activity'))));
  more.addEventListener('click', (event) => { if (event.target === more || event.target.closest('a')) more.close(); });
}

async function serverLine() {
  const line = document.getElementById('server-line');
  const reply = await api('status', undefined, { quiet: true });
  line.replaceChildren(...(reply.ok ? [`trvd ${reply.result.version}, started `, when(Date.now() - reply.result.uptime_s * 1000), me ? el('span', { class: 'who' }, `Signed in as ${me.name}, ${roleName(me.role).toLowerCase()}`) : ''] : [sentence(reply.error.message)]));
  line.classList.toggle('bad', !reply.ok);
}

// ----- activity ----------------------------------------------------------------------------

const drawer = document.getElementById('activity');

function entryNode({ at, method, params, reply }) {
  return el('details', { class: reply.ok ? 'entry' : 'entry bad' },
    el('summary', {}, el('strong', {}, method), el('span', {}, reply.ok ? 'worked' : sentence(reply.error.message)), when(at)),
    params ? el('pre', {}, JSON.stringify(params, null, 2)) : null,
    reply.ok ? el('pre', {}, JSON.stringify(reply.result, null, 2)) : null);
}

function drawActivity() {
  if (!drawer.open) return;
  document.getElementById('activity-list').replaceChildren(...(activity.length ? activity.map(entryNode) : [empty('Nothing yet.')]));
}

function openActivity() {
  drawer.showModal();
  drawActivity();
}

document.addEventListener('activity', drawActivity);
document.getElementById('open-activity').addEventListener('click', openActivity);
drawer.addEventListener('click', (event) => { if (event.target === drawer || event.target.closest('[data-close]')) drawer.close(); });

// ----- search ------------------------------------------------------------------------------

const box = document.getElementById('find');
const results = document.getElementById('find-results');
let turn = 0;

function match(text, query) {
  const lower = text.toLowerCase();
  return query.split(/\s+/).every((word) => lower.includes(word));
}

async function search() {
  const query = box.value.trim().toLowerCase();
  turn += 1;
  const asked = turn;
  if (!query) { close(); return; }
  const [all, rooms] = await Promise.all([people().catch(() => []), can('world.list') ? worlds().catch(() => []) : []]);
  if (asked !== turn) return;
  const places = mine.flatMap(({ module, label }) => module.places.filter((p) => !p.method || can(p.method)).map((p) => ({ ...p, area: label })));
  const groups = [
    ['Players', all.filter((p) => match(`${p.name} ${p.login || ''} ${p.id}`, query)).slice(0, 6)
      .map((p) => ({ title: p.name, text: p.session ? `in ${p.session.world || 'a world'}` : 'out', href: `#/players/${p.id}` }))],
    ['Worlds', rooms.filter((w) => match(w.name, query)).slice(0, 5)
      .map((w) => ({ title: w.name, text: plural(w.players, 'player'), href: `#/worlds/${w.id}` }))],
    ['Actions', places.filter((p) => match(`${p.title} ${p.words || ''} ${p.method || ''}`, query)).slice(0, 8)
      .map((p) => ({ title: p.title, text: p.where || p.area, href: p.href }))],
  ];
  show(groups, query);
  if (query.length < 3 || !can('item.search') || !can('inventory.grant')) return;
  const items = await read('item.search', { query, kind: 'any', limit: 5 }).catch(() => ({ matches: [] }));
  if (asked !== turn) return;
  groups.push(['Items', items.matches.map((m) => ({ title: m.name || m.prefab, text: 'give this', href: `#/give/item/${encodeURIComponent(m.prefab)}` }))]);
  show(groups, query);
}

function show(groups, query) {
  let n = 0;
  const leave = (href) => (event) => { event.preventDefault(); box.value = ''; close(); box.blur(); if (location.hash === href) draw(); else location.hash = href; };
  const nodes = groups.filter(([, list]) => list.length).flatMap(([title, list]) => [
    el('li', { role: 'presentation', class: 'match-head' }, title),
    ...list.map((hit) => el('li', { role: 'option', id: `find-${n++}`, 'aria-selected': 'false', onmousedown: leave(hit.href) }, el('strong', {}, hit.title), ' ', el('span', {}, hit.text))),
  ]);
  results.replaceChildren(...(nodes.length ? nodes : [el('li', { class: 'none' }, `Nothing matches "${query}".`)]));
  results.hidden = false;
  box.setAttribute('aria-expanded', 'true');
}

function close() {
  turn += 1;
  results.hidden = true;
  box.setAttribute('aria-expanded', 'false');
}

box.addEventListener('input', search);
box.addEventListener('focus', () => { if (box.value) search(); });
box.addEventListener('blur', close);
listKeys(box, results);
document.addEventListener('keydown', (event) => {
  if (event.target.closest('input, textarea, select') || document.querySelector('dialog[open]')) return;
  if (event.key === '/' || (event.key === 'k' && (event.ctrlKey || event.metaKey))) { event.preventDefault(); box.focus(); }
});

// ----- start -------------------------------------------------------------------------------

begin().then(() => {
  mine = AREAS.filter((item) => item.needs.some(can));
  buildNav();
  window.addEventListener('hashchange', draw);
  document.addEventListener('redraw', () => { redraw(); serverLine(); });
  draw();
  serverLine();
}, (error) => view.replaceChildren(page({ title: 'Not connected' }, notice('refused', error.message))));
