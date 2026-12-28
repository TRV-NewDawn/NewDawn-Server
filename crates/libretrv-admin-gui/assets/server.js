// The server itself: its state and switches, how it is doing, its telemetry and the audit log.
import {
  META, actions, api, bytes, can, describe, duration, el, facts, field, form, icon, learnFeatures, link, load, me, notice, number, page, playerLink, plural, quick, read, refresh, section, sentence, table, tag, toast, when, words,
} from './ui.js';
import { chart } from './chart.js';
import { moneyPart } from './money.js';
import { adminsPart } from './admins.js';
import { schedulePart } from './schedule.js';
import { webhooksPart } from './webhooks.js';
import { networkPart } from './network.js';
import { auditEntries, auditText, kindOf } from './overview.js';

const CHAT_LINE_MAX = 200;

const TABS = [
  ['', 'Server', 'server.state'],
  ['features', 'Features', 'feature.list'],
  ['schedule', 'Schedule', 'schedule.list'],
  ['webhooks', 'Webhooks', 'webhook.list'],
  ['network', 'Server list', 'network.show'],
  ['health', 'Health', 'server.metrics'],
  ['charts', 'Charts', 'server.history'],
  ['money', 'Money', 'economy.watch'],
  ['backups', 'Backups', 'backups.list'],
  ['telemetry', 'Telemetry', 'telemetry.report'],
  ['audit', 'Audit log', 'audit.tail'],
  ['admins', 'Admins', 'admins.list'],
];

const again = () => el('button', { type: 'button', class: 'quiet', onclick: refresh }, 'Refresh');

function frame(current, lead, ...parts) {
  return page({
    title: 'Server', lead, actions: [again()],
    tabs: TABS.filter(([, , method]) => can(method)).map(([key, label]) => ({ href: key ? `#/server/${key}` : '#/server', label, current: key === current })),
  }, parts);
}

// ----- the server --------------------------------------------------------------------------

const clock = (seconds) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;

// The running countdown. Not a notice(), which a screen reader would say again every second.
function countdown({ seconds_left, restart }) {
  const ends = Date.now() + seconds_left * 1000;
  const text = el('p');
  const tick = () => {
    const left = Math.max(0, Math.round((ends - Date.now()) / 1000));
    text.textContent = left ? `The server ${restart ? 'restarts' : 'stops'} in ${clock(left)}.` : `The server ${restart ? 'restarts' : 'stops'} now.`;
    return left;
  };
  tick();
  const timer = setInterval(() => { if (!text.isConnected || !tick()) clearInterval(timer); }, 1000);
  return el('div', { class: 'notice refused' }, el('span', { class: 'lamp', 'aria-hidden': 'true' }), el('div', {}, text,
    quick({ title: 'Call off the shutdown', label: 'Call it off', method: 'server.shutdown', fixed: { cancel: true }, confirm: () => null, done: () => 'The shutdown is off.', then: refresh })));
}

function present([status, state]) {
  const count = status.sessions.length;
  return el('div', { class: 'described' },
    state.shutdown ? countdown(state.shutdown) : null,
    facts([
      ['Version', status.version],
      ['Up since', when(Date.now() - status.uptime_s * 1000)],
      ['Players in', state.max_players ? `${number(count)} of ${number(state.max_players)}` : number(count)],
      ['Waiting for a free place', state.login_queue ? number(state.login_queue) : null],
      ['Logins', state.locked ? 'locked, only staff can come in' : 'open'],
      ['Message of the day', state.motd || 'none'],
    ]));
}

function reloaded(report) {
  const list = (title, things) => (things.length ? el('div', { class: 'described-part' }, el('h3', {}, title), el('ul', { class: 'plain-list' }, things.map((thing) => el('li', {}, thing)))) : null);
  const files = report.data_files.length;
  return el('div', { class: 'described' },
    el('p', {}, report.applied.length || files || report.build_changed ? 'The settings are read again.' : 'The settings are read again, and nothing that can change now had changed.'),
    list('In effect now', report.applied), list('Needs a restart', report.restart),
    list('Changed data files, for worlds made from now on', report.data_files),
    report.build_changed ? el('p', {}, `The server now lets in game version ${report.build}.`) : null,
    list('Notes', report.notes),
    files && report.worlds_kept ? el('p', { class: 'hint' }, `${plural(report.worlds_kept, 'world')} that already run keep the old data.`) : null);
}

function everyday(state) {
  const motd = state ? state.motd : '';
  const lock = {
    title: 'Lock logins', text: 'Only staff can come in. Players who are in stay, and it holds after a restart too.', method: 'server.lock',
    fixed: { on: true }, done: () => 'Logins are locked.', then: refresh,
  };
  const open = { title: 'Open logins', text: 'Lets everyone come in again.', method: 'server.lock', fixed: { on: false }, done: () => 'Logins are open.', then: refresh };
  const clear = motd ? quick({ title: 'Take it away', method: 'server.motd', fixed: {}, done: () => 'There is no message of the day now.', then: refresh }) : null;
  const list = actions(
    {
      title: 'Say in chat', text: 'Puts a line in the chat of everyone who is in, or of one world.', method: 'server.say', submit: 'Say it',
      fields: [{ name: 'text', type: 'long', label: 'Line', max: CHAT_LINE_MAX }, { name: 'world', type: 'world', label: 'Where', optional: true, placeholder: 'Everywhere' }],
      done: (r) => (r.players ? `Said to ${plural(r.players, 'player')}.` : 'Said, but nobody was there to read it.'),
    },
    {
      title: 'Message of the day', text: 'What each player reads in chat when they come in.', method: 'server.motd', submit: 'Save',
      fields: [{ name: 'text', type: 'long', label: 'Message', value: motd || undefined, max: CHAT_LINE_MAX }],
      done: () => 'Players read the new message when they come in.', then: refresh,
    },
    state ? (state.locked ? open : lock) : [lock, open],
    {
      title: 'Reload the settings', text: 'Reads trvd.yaml and the data files again, without a restart.', method: 'server.reload', submit: 'Reload',
      done: reloaded,
    });
  const buttons = list && list.querySelector('[data-method="server.motd"] .form-end');
  if (buttons && clear) {
    buttons.classList.add('part-actions');
    buttons.append(clear);
  }
  return list;
}

function welcome({ welcome: shown, welcome_set: own }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the welcome screen', method: 'server.welcome', submit: 'Save',
      fields: [
        { name: 'title', label: 'Title', value: shown.title, max: 60 },
        { name: 'subtitle', label: 'Second line', value: shown.subtitle || undefined, max: 80, optional: true },
        { name: 'text', type: 'long', label: 'Text', value: shown.text, max: 400, help: 'On one line, without line breaks.' },
      ],
      done: () => 'Players see it from the next time they come in.', then: refresh,
      extra: own ? quick({ title: 'Use the usual texts', method: 'server.welcome', fixed: {}, done: () => 'The usual texts are back.', then: refresh }) : null,
    }));
}

const SPANS = [['0', 'At once'], ['60', 'In 1 minute'], ['300', 'In 5 minutes'], ['900', 'In 15 minutes'], ['1800', 'In 30 minutes'], ['3600', 'In 1 hour']];
const soon = (seconds) => SPANS.find(([span]) => span === String(seconds))[1].toLowerCase();

function ending(restart) {
  const verb = restart ? 'Restart' : 'Stop';
  return {
    title: `${verb} the server`, method: 'server.shutdown', submit: verb,
    text: restart ? 'Everyone leaves the game, and they can come back once it runs again.' : 'Everyone leaves the game, and nobody can play until someone starts it on the host.',
    fields: [{ name: 'seconds', type: 'select', label: 'When', options: SPANS, value: '60', help: 'Players read a countdown in chat. It takes the place of one that runs.' }],
    fixed: restart ? { restart: true } : {},
    build: ({ seconds }) => ({ seconds: Number(seconds) }),
    confirm: ({ seconds }) => ({
      title: `${verb} the server ${soon(seconds)}?`, button: verb,
      text: `${seconds ? 'Players read a countdown in chat, and all of them leave the game when it ends.' : 'All players leave the game with no warning.'} ${restart ? 'It starts again by itself where a service runs it.' : 'This page cannot start it again.'}`,
    }),
    done: (r, { seconds }) => `The server ${restart ? 'restarts' : 'stops'} ${soon(seconds)}.`, then: refresh,
  };
}

function server() {
  return frame('', 'How the server stands, and what you do with it day to day.',
    section({}, load(() => Promise.all([read('status'), read('server.state')]), present)),
    can('server.say') ? section({ title: 'Everyday' }, load(() => read('server.state').catch(() => null), everyday, { lines: 5 })) : null,
    can('server.welcome') && can('server.state') ? section({ title: 'Welcome screen', text: 'What the Welcome screen says when a player comes into the game.' }, load(() => read('server.state'), welcome)) : null,
    can('server.shutdown') ? section({ title: 'Restart or stop' }, actions(ending(true), ending(false))) : null);
}

// ----- backups -----------------------------------------------------------------------------

function fetchBackup({ handle }) {
  el('a', { href: `/api/backup/${handle}`, download: '' }).click();
  return 'The download has started.';
}

function backups({ dir, keep, every_h, backups: kept, last_failure: failure }) {
  const newest = kept.length ? new Date(kept[0].written_at) : null;
  const since = failure && (!newest || new Date(failure.at) > newest);
  return el('div', { class: 'described' },
    since ? notice('refused', el('p', {}, 'The last backup failed ', when(failure.at), `: ${failure.why}`)) : null,
    facts([
      ['Newest', newest ? when(kept[0].written_at) : 'none yet'],
      ['By itself', every_h ? `every ${plural(every_h, 'hour')}` : 'never, only when someone asks'],
      ['Kept', `the newest ${number(keep)}`],
      ['Folder on the host', dir],
      ['Last failure', failure ? (since ? null : el('span', {}, when(failure.at), `: ${failure.why}`)) : 'none on record'],
    ]),
    quick({
      title: 'Back up now', method: 'server.backup', then: refresh,
      done: (r) => `Backed up ${bytes(r.bytes)}. ${plural(r.kept, 'backup')} kept${r.removed ? `, ${plural(r.removed, 'old one')} removed` : ''}.`,
    }),
    table({
      rows: kept, none: 'There is no backup yet.',
      columns: [
        { title: 'File', main: true, value: (b) => b.name },
        { title: 'Made', value: (b) => when(b.written_at) },
        { title: 'Size', end: true, value: (b) => bytes(b.bytes), raw: (b) => b.bytes, unit: 'bytes' },
      ],
      buttons: me && can('backups.open') ? (b) => quick({
        title: `Download ${b.name}`, label: 'Download', method: 'backups.open', fixed: { name: b.name },
        confirm: { text: `It holds everything of every player: mail addresses, password hashes and the password of the mail server. The audit log keeps that you took it.`, button: 'Download' },
        done: fetchBackup,
      }) : null,
    }),
    me ? null : el('p', { class: 'hint' }, 'Backups can be downloaded here once this page knows who uses it.'));
}

function backupsPage() {
  return frame('backups', 'Copies of everything the server keeps, written while it runs.',
    section({}, load(() => read('backups.list'), backups, { lines: 6 })));
}

// ----- health ------------------------------------------------------------------------------

// A time histogram's percentile: counts by bucket, eight of them to each doubling.
function percentile({ count, max, buckets }, p) {
  if (!count) return null;
  const rank = Math.min(Math.max(Math.ceil((p / 100) * count), 1), count);
  let seen = 0;
  for (const [bucket, n] of buckets) {
    seen += n;
    if (seen < rank) continue;
    if (bucket < 8) return Math.min(bucket, max);
    const width = 2 ** (Math.floor(bucket / 8) - 1);
    return Math.min((8 + (bucket % 8)) * width + width - 1, max);
  }
  return max;
}

function ms(ns) {
  if (ns === null || ns === undefined) return null;
  return ns > 0 && ns < 1e4 ? 'under 0.01 ms' : `${number(ns / 1e6, ns < 1e7 ? 2 : 0)} ms`;
}

const inMs = (ns) => (ns === null || ns === undefined ? null : ns / 1e6);

function shareOf(thread) {
  const spent = [thread.job, thread.tick, thread.think, thread.flush].reduce((sum, kind) => sum + kind.sum, 0);
  return (spent * 100) / Math.max(thread.at_ns, 1);
}

function busy(thread) {
  const share = shareOf(thread);
  return share > 0 && share < 0.1 ? 'under 0.1 %' : `${number(share, 1)} %`;
}

const perSecond = (count) => `${bytes(count)} per second`;

// More rows folded under a sentence, looking like the kit's folded actions.
const folded = (title, text, ...inside) => el('div', { class: 'actions' }, el('details', { class: 'action' },
  el('summary', {}, el('span', { class: 'action-title' }, title), el('span', { class: 'action-text' }, text), icon('open')),
  el('div', { class: 'form' }, el('div', { class: 'outcome' }, inside))));

function timesTable(rows, title) {
  return table({
    rows: rows.filter(([, times]) => times.count), none: 'Nothing yet.',
    columns: [
      { title, main: true, value: ([name]) => name },
      { title: 'Times', end: true, value: ([, t]) => number(t.count) },
      { title: 'In all', end: true, value: ([, t]) => `${number(t.sum / 1e9, t.sum < 1e10 ? 2 : 0)} s`, raw: ([, t]) => t.sum / 1e9, unit: 's' },
      { title: 'Usual', end: true, value: ([, t]) => ms(percentile(t, 50)), raw: ([, t]) => inMs(percentile(t, 50)), unit: 'ms' },
      { title: 'Slow', end: true, value: ([, t]) => ms(percentile(t, 99)), raw: ([, t]) => inMs(percentile(t, 99)), unit: 'ms' },
      { title: 'Slowest', end: true, value: ([, t]) => ms(t.max), raw: ([, t]) => inMs(t.max), unit: 'ms' },
    ],
  });
}

const TOP_JOBS = 12;

function work(thread) {
  const phases = thread.think_phases;
  const jobs = Object.entries(thread.jobs).sort(([, a], [, b]) => b.sum - a.sum).slice(0, TOP_JOBS).map(([name, times]) => [name.replace(/(::\{\{closure\}\})+$/, ''), times]);
  return [
    timesTable([
      ['Jobs, such as saves and players coming in', thread.job], ['Player movement', thread.tick], ['World steps', thread.think], ['Writing block edits', thread.flush],
      ['In a step: what players did', phases.inbox], ['In a step: creatures and abilities', phases.worlds], ['In a step: events for each player', phases.route], ['In a step: sending to players', phases.flush],
      ['Movement waiting its turn', thread.tick_wait], ['World steps starting late', thread.think_late],
    ], 'Work'),
    jobs.length ? folded('Jobs that take the most time', 'By their names in the server\'s code.', timesTable(jobs, 'Job')) : null,
  ];
}

function threadsPart({ store, threads }) {
  const list = [['Saves, logins and shared work', store], ...threads.filter((t) => t.worlds.length).map((t) => [t.worlds.join(', '), t.thread])];
  const holder = el('div', { class: 'described' });
  const draw = (at) => holder.replaceChildren(...work(list[at][1]).filter(Boolean));
  draw(0);
  if (list.length === 1) return holder;
  const pick = el('select', { 'aria-label': 'Whose time', onchange: () => draw(Number(pick.value)) }, list.map(([name], i) => el('option', { value: String(i) }, name)));
  return el('div', { class: 'described' }, el('div', { class: 'field' }, pick), holder);
}

function health(metrics) {
  const { store, worlds, threads } = metrics;
  const threadOf = (world) => { const found = threads.find((t) => t.worlds.includes(world.name)); return found ? found.thread : null; };
  const sent = (world, count) => number(world.traffic.world[count] + world.traffic.map[count]);
  const stuck = [store, ...threads.map((t) => t.thread)].reduce((most, t) => Math.max(most, t.age_ms), 0);
  return el('div', { class: 'page' },
    section({},
      stuck > 2000 ? notice('refused', `One job has held the server up for ${duration(stuck / 1000)}, so some numbers here are that old.`) : null,
      facts([
        ['Busy with saves and shared work', busy(store)],
        ['Waiting to be done', plural(store.queue_depth, 'job')],
        ['Most waiting in the last second', plural(store.queue_max, 'job')],
        ['World steps over 40 ms late', number([store, ...threads.map((t) => t.thread)].reduce((sum, t) => sum + t.think_overruns, 0))],
        ['Map data there and back', metrics.map_echoes ? ms(metrics.map_round_trip_ns / metrics.map_echoes) : null],
        ['Ground waiting to be made', plural(metrics.ground_queued, 'column')],
        ['Movement not sent to slow players', number([store, ...threads.map((t) => t.thread)].reduce((sum, t) => sum + t.ticks_dropped + t.relays_dropped, 0))],
      ])),
    section({ title: 'Each world', text: 'A world takes a step 25 times a second, so a step should stay well under 40 ms.' }, table({
      rows: worlds, filter: true, none: 'No world runs now. One starts when a player enters it.',
      columns: [
        { title: 'World', main: true, value: (w) => w.name },
        { title: 'Kind', value: kindOf },
        { title: 'Players', end: true, value: (w) => number(w.players) },
        { title: 'Creatures awake', end: true, value: (w) => `${number(w.mobs_awake)} of ${number(w.mobs)}`, raw: (w) => w.mobs_awake },
        { title: 'A step takes', end: true, value: (w) => (w.ticks ? ms(w.tick_ns / w.ticks) : null), raw: (w) => (w.ticks ? inMs(w.tick_ns / w.ticks) : null), unit: 'ms' },
        ...(threads.length ? [{ title: 'Busy', end: true, value: (w) => { const thread = threadOf(w); return thread ? busy(thread) : 'not known'; }, raw: (w) => { const thread = threadOf(w); return thread ? shareOf(thread) : null; }, unit: '%' }] : []),
      ],
    }),
    worlds.length ? folded('What each world sent', 'Messages, with movement among them, and map data to its players since it started.', table({
      rows: worlds,
      columns: [
        { title: 'World', main: true, value: (w) => w.name },
        { title: 'Messages', end: true, value: (w) => sent(w, 'frames') },
        { title: 'Movement', end: true, value: (w) => number(w.traffic.relays) },
        { title: 'Replaced', end: true, value: (w) => sent(w, 'replaced') },
        { title: 'Dropped', end: true, value: (w) => sent(w, 'dropped') },
        { title: 'Cut off', end: true, value: (w) => sent(w, 'closed') },
        { title: 'Map columns', value: (w) => `${number(w.traffic.columns)}, ${number(w.columns_made)} made new`, raw: (w) => w.traffic.columns },
      ],
    })) : null),
    section({ title: 'Where the time goes', text: 'Since the server started. Half of the times were at or under the usual one, and 99 in 100 at or under the slow one.' }, threadsPart(metrics)));
}

function network(report) {
  const { budget } = report;
  const share = (count) => `${bytes(count)}, ${number((count * 100) / Math.max(budget.bytes, 1))} %`;
  return el('div', { class: 'described' },
    facts([
      ['Sent now', perSecond(report.rate.outbound)], ['Received now', perSecond(report.rate.inbound)],
      ['Sent today', bytes(report.today.outbound)], ['Received today', bytes(report.today.inbound)],
      ['Sent since the start', bytes(report.total.outbound)], ['Received since the start', bytes(report.total.inbound)],
      ['Connections not logged in', number(report.anonymous)],
      ...(budget ? [[`Allowed this ${budget.period}`, bytes(budget.bytes)], ['Used of it', share(budget.used)], ['At this pace', el('span', {}, share(budget.projected), ' when it ends ', when(budget.ends))]] : []),
    ]),
    table({
      rows: report.players, filter: true, none: 'Nobody is in. Each player\'s connection shows up here while they play.',
      columns: [
        { title: 'Player', main: true, value: (p) => playerLink(p.account) },
        { title: 'World', value: (p) => p.world || 'on the way' },
        { title: 'Each second', value: (p) => `${bytes(p.rate.outbound)} sent, ${bytes(p.rate.inbound)} received`, raw: (p) => p.rate.outbound + p.rate.inbound, unit: 'bytes' },
        { title: 'In all', value: (p) => `${bytes(p.bytes.outbound)} sent, ${bytes(p.bytes.inbound)} received`, raw: (p) => p.bytes.outbound + p.bytes.inbound, unit: 'bytes' },
        { title: 'Ping', end: true, value: (p) => (p.rtt_ms === null || p.rtt_ms === undefined ? null : `${number(p.rtt_ms)}${p.rttvar_ms ? ` ± ${number(p.rttvar_ms)}` : ''} ms`) },
        { title: 'Sent again', end: true, value: (p) => (p.retransmit_percent === null || p.retransmit_percent === undefined ? null : `${number(p.retransmit_percent, 1)} %`) },
      ],
    }));
}

// ----- the services it stands on -----------------------------------------------------------

const SERVICES = { mail: 'Mail', human_check: 'Human check at sign-up', file_host: 'File host of the launcher', disk: 'Disk space', certificate: 'Certificate of the web address' };
const STATES = { good: ['Works', 'quiet'], soon: ['Look soon', 'wait'], bad: ['Does not work', 'bad'], unknown: ['Could not tell', 'wait'], off: ['Not set up', 'quiet'] };

function services(report) {
  const again = el('button', { type: 'button', class: 'quiet' }, 'Check again');
  const part = el('div', { class: 'described' },
    table({
      rows: report.checks, none: 'Nothing was checked.',
      columns: [
        { title: 'What', main: true, value: (c) => SERVICES[c.part] },
        { title: 'State', value: (c) => { const [text, kind] = STATES[c.state]; return tag(text, kind); }, raw: (c) => STATES[c.state][0] },
        { title: 'Seen', value: (c) => c.detail },
        { title: 'Checked', value: (c) => when(c.checked_at) },
      ],
    }), again);
  again.onclick = async () => {
    again.disabled = true;
    again.textContent = 'Checking';
    const reply = await api('server.health', { again: true });
    if (!reply.ok) { toast(sentence(reply.error.message), 'refused'); again.disabled = false; again.textContent = 'Check again'; return; }
    toast('Checked. It looks at most twice a minute.');
    part.replaceWith(services(reply.result));
  };
  return part;
}

function healthPage() {
  return frame('health', 'Whether what the server needs works, and whether it keeps up.',
    can('server.health') ? section({ title: 'Services', text: 'What the server checks itself, from where it runs.' }, load(() => read('server.health', { again: false }), services, { lines: 5 })) : null,
    load(() => read('server.metrics'), health, { lines: 8 }),
    can('server.net') ? section({ title: 'Network' }, load(() => read('server.net'), network, { lines: 5 })) : null);
}

// ----- charts ------------------------------------------------------------------------------

const REACHES = [['1', 'Last 24 hours'], ['7', 'Last 7 days'], ['30', 'Last 30 days'], ['90', 'Last 90 days'], ['365', 'Last year']];
const MONEY = [
  ['credits', 'Credits', 'What the store and the game gave and took.'],
  ['cubits', 'Cubits', 'What the store and the game gave and took.'],
  ['flux', 'Flux', 'What came into and left the bags of players. Put into a chest, it left.'],
];
let reach = '30';

function charts({ step_s: step, load: looks, days, money }) {
  const daily = (values) => days.map((d) => ({ at: `${d.day}T00:00:00Z`, values: values(d) }));
  const moved = new Map(money.map((m) => [`${m.day} ${m.currency}`, m]));
  const loads = [
    chart({ title: 'Players in the game', step, series: ['Most at once', 'On average'], digits: 1, points: looks.map((l) => ({ at: l.at, values: [l.players_max, l.players] })) }),
    chart({ title: 'Server load', text: 'How much of its time the busiest part of the server worked. Near 100 %, the game lags.', step, series: ['Busiest minute', 'On average'], unit: ' %', digits: 1, points: looks.map((l) => ({ at: l.at, values: [l.busy_max, l.busy] })) }),
  ];
  if (days.length < 2) return [el('div', { class: 'charts' }, loads), el('p', { class: 'hint' }, 'Sign-ups, returning players and money are counted by day: pick a longer time to see them.')];
  return [
    el('div', { class: 'charts' }, loads,
      chart({ title: 'Sign-ups', text: 'New logins that still exist.', step: 86400, series: ['Sign-ups'], points: daily((d) => [d.sign_ups]) }),
      chart({ title: 'Players by day', text: 'Returning players joined on an earlier day.', step: 86400, series: ['Players', 'Returning'], points: daily((d) => [d.players, d.returning]) }),
      MONEY.map(([key, title, text]) => chart({
        title, text, step: 86400, series: ['Came', 'Went'], none: 'None moved in this time.',
        points: money.some((m) => m.currency === key) ? daily((d) => { const m = moved.get(`${d.day} ${key}`); return m ? [m.came, m.went] : [0, 0]; }) : [],
      }))),
    el('p', { class: 'hint' }, 'Days are in UTC, and today is not over yet. Money leaves out trades, the marketplace, and accounts put back, emptied or erased. Load tests do not count.'),
  ];
}

function chartsPage() {
  const holder = el('div', { class: 'page' });
  const draw = () => holder.replaceChildren(load(() => read('server.history', { days: Number(reach) }), charts, { lines: 8 }));
  const pick = el('select', { 'aria-label': 'Time shown', onchange: (event) => { reach = event.target.value; draw(); } },
    REACHES.map(([value, text]) => el('option', { value, selected: value === reach }, text)));
  draw();
  return frame('charts', 'Players, sign-ups, money and load over time.', el('div', { class: 'table-tools' }, pick), holder);
}

// ----- telemetry ---------------------------------------------------------------------------

const WINDOWS = [['1h', 'Last hour'], ['24h', 'Last 24 hours'], ['7d', 'Last 7 days'], ['30d', 'Last 30 days'], ['all', 'All of it']];
const SECTIONS = [['summary', 'Summary'], ['calls', 'Calls'], ['issues', 'Issues'], ['usage', 'Use']];

let span = '24h';
const calls = { unanswered: false, all: false };

const CONNECTIONS = { as: 'account', world: 'world', map: 'map' };
const EXPECTS = { answer: 'yes', none: 'no', unknown: 'not known' };
const OUTCOMES = {
  handled: 'handled', before_entry: 'before the player was in', unhandled: 'not known to the server', undecodable: 'not readable', not_served: 'not served',
};

function outcome(key, n) {
  const [kind, reason] = key.split(':');
  return `${number(n)} ${kind === 'ignored' && reason ? `ignored (${words(reason).toLowerCase()})` : OUTCOMES[kind] || words(kind).toLowerCase()}`;
}

const ISSUES = {
  refused: 'Refused', misuse: 'Too much asked', pressure: 'Server under load', handler_error: 'Error in the server', panic: 'Crash in the server', undecodable: 'Unreadable message',
  data_miss: 'Missing game data', desync: 'Game and server out of step', disconnect: 'Connection ended', crash_risk: 'Game may have crashed', slow_think: 'Slow world step', outbox: 'Messages piled up',
};

function issue(name) {
  const [kind, detail] = String(name).split('/');
  return `${ISSUES[kind] || words(kind)}${detail ? `, ${words(detail).toLowerCase()}` : ''}`;
}

function callsTable(rows, none) {
  const ignored = rows.flatMap((c) => Object.entries(c.reasons || {}).map(([reason, n]) => ({ name: c.name, reason, n })));
  return [
    table({
      rows, none, filter: true,
      columns: [
        { title: 'Call', main: true, value: (c) => c.name },
        { title: 'Part of the game', value: (c) => `${words(c.area)}, ${c.kind}${c.f4 === undefined || c.f4 === null ? '' : ` ${c.f4}`} on the ${CONNECTIONS[c.role] || c.role} connection` },
        { title: 'Game waits', value: (c) => `${EXPECTS[c.expects] || c.expects}${c.officially_answered ? ', and officially answered' : ''}` },
        { title: 'Times', end: true, value: (c) => number(c.n) },
        { title: 'What came of it', value: (c) => el('span', {}, Object.entries(c.out).map(([key, n]) => outcome(key, n)).join(', ')) },
        { title: 'Last', end: true, value: (c) => when(c.last) },
      ],
    }),
    ignored.length ? folded('Why the server ignored some', 'Its own reason for each.', table({
      rows: ignored, columns: [{ title: 'Call', main: true, value: (r) => r.name }, { title: 'Reason', value: (r) => r.reason }, { title: 'Times', end: true, value: (r) => number(r.n) }],
    })) : null,
  ];
}

function issuesTable(rows) {
  return table({
    rows, none: 'No issues in this time.', filter: true,
    columns: [
      { title: 'Issue', main: true, value: (i) => issue(i.class) },
      { title: 'Where', value: (i) => i.key },
      { title: 'Times', end: true, value: (i) => number(i.n) },
      { title: 'First', value: (i) => when(i.first) },
      { title: 'Last', value: (i) => when(i.last) },
    ],
  });
}

const peaks = (title, size, rows, unit) => (rows.length ? table({
  rows, columns: [{ title, main: true, value: (r) => r.key }, { title: size, end: true, value: (r) => unit(r.peak), raw: (r) => r.peak }],
}) : null);

function summaryPart({ summary, from, to, skipped_lines }) {
  const most = Object.entries(summary.peak_players);
  return el('div', { class: 'page' },
    facts([
      ['From', from ? when(from) : 'the first record'], ['To', when(to)],
      ['Covered', plural(summary.minutes, 'minute')],
      ['Times the server started', number(summary.runs)],
      ['Visits', number(summary.sessions)],
      ['A usual visit', summary.session_p50_s === null || summary.session_p50_s === undefined ? null : duration(summary.session_p50_s)],
      ['1 in 10 stayed over', summary.session_p90_s === null || summary.session_p90_s === undefined ? null : duration(summary.session_p90_s)],
      ['Slow world step', ms(summary.think_p99_ns)],
      ['In the slowest world', ms(summary.think_p99_worst_ns)],
      ['Game may have crashed', plural(summary.crash_suspects, 'time')],
      ['Game out of step', plural(summary.desyncs, 'time')],
      ['Game stood still', plural(summary.stalls, 'time')],
      ['Records that did not read', skipped_lines ? number(skipped_lines) : null],
    ]),
    section({ title: 'Calls left without an answer', text: summary.unanswered ? `${plural(summary.unanswered, 'kind')} of call from the game, the most telling first.` : undefined },
      callsTable(summary.top_unanswered, 'No call was left without an answer in this time.')),
    section({ title: 'Most common issues' }, issuesTable(summary.top_issues)),
    most.length ? section({ title: 'Most players at once in one world' }, table({
      rows: most, columns: [{ title: 'Kind of world', main: true, value: ([kind]) => words(kind) }, { title: 'Players', end: true, value: ([, n]) => number(n) }],
    })) : null,
    summary.largest_frames.length || summary.longest_lists.length ? section({ title: 'Largest things sent' },
      peaks('Message', 'Size', summary.largest_frames, bytes), peaks('List', 'Entries', summary.longest_lists, number)) : null);
}

function callsPart(report) {
  return el('div', { class: 'page' },
    section({ title: 'What the game asked' }, callsTable(report.calls, 'No such calls in this time.')),
    report.replies.length ? section({ title: 'How soon the server answered', text: 'Half of the answers took the usual time or less, and 99 in 100 the slow time or less.' }, table({
      rows: report.replies, filter: true,
      columns: [
        { title: 'Asked', main: true, value: (r) => r.ask },
        { title: 'Answered', end: true, value: (r) => number(r.answered) },
        { title: 'Refused', end: true, value: (r) => number(r.refused) },
        { title: 'Late', end: true, value: (r) => number(r.late) },
        { title: 'Never', end: true, value: (r) => number(r.never) },
        { title: 'Usual', end: true, value: (r) => (r.ms.count ? `${number(percentile(r.ms, 50))} ms` : null) },
        { title: 'Slow', end: true, value: (r) => (r.ms.count ? `${number(percentile(r.ms, 99))} ms` : null) },
      ],
    })) : null,
    calls.all ? section({ title: 'Never seen in this time', text: 'Calls the game can make.' }, table({
      rows: report.unseen, filter: true, none: 'The game made every call it can.', columns: [{ title: 'Call', main: true, value: (name) => name }],
    })) : null);
}

function issuesPart(report) {
  const flat = (sample) => sample && typeof sample === 'object' && Object.values(sample).every((v) => v === null || typeof v !== 'object');
  return el('div', { class: 'page' },
    section({ title: 'All issues' }, issuesTable(report.issues)),
    Object.entries(report.samples).map(([kind, samples]) => section({ title: `Examples: ${words(kind).toLowerCase()}` },
      samples.every(flat) ? describe(samples) : samples.map((sample) => describe(sample)))));
}

function used(row) {
  return row.what.endsWith('_s') ? duration(row.n) : number(row.n);
}

function highest(row) {
  if (!row.peak) return null;
  if (row.what === 'frame_max') return bytes(row.peak);
  return /_ns$/.test(row.what) || /_ns$/.test(row.key) ? ms(row.peak) : number(row.peak);
}

const HISTOGRAMS = { session_s: 'Length of a visit', think_ns: 'World step', think_late_ns: 'World step starting late', tick_wait_ns: 'Movement waiting its turn', slow_think_ms: 'Slow world step', map_rtt_ms: 'Map data there and back' };

function usagePart(report) {
  const unit = (name) => (/_ns$/.test(name) ? ms : /_ms$/.test(name) ? (v) => `${number(v)} ms` : /_s$/.test(name) ? duration : number);
  const hist = Object.entries(report.hist).filter(([, h]) => h.count);
  const at = (p) => ([name, h]) => unit(name)(percentile(h, p));
  const peak = (p) => ([, h]) => percentile(h, p);
  return el('div', { class: 'page' },
    section({ title: 'What players used' }, table({
      rows: report.usage, filter: true, none: 'Nothing was counted in this time.',
      columns: [
        { title: 'What', value: (u) => words(u.what.replace(/_s$/, '_time')) },
        { title: 'Which', main: true, value: (u) => u.key },
        { title: 'Kind of world', value: (u) => u.world || 'any' },
        { title: 'Times or how long', end: true, value: used, raw: (row) => row.n, unit: 'a number or seconds' },
        { title: 'Highest', end: true, value: highest, raw: (row) => row.peak },
      ],
    })),
    hist.length ? section({ title: 'Measured', text: 'Half were at or under the usual value, 9 in 10 under the high one, and 99 in 100 under the very high one.' }, table({
      rows: hist,
      columns: [
        { title: 'What', main: true, value: ([name]) => HISTOGRAMS[name] || words(name.replace(/_(ns|ms|s)$/, '')) },
        { title: 'Times', end: true, value: ([, h]) => number(h.count) },
        { title: 'Usual', end: true, value: at(50), raw: peak(50) }, { title: 'High', end: true, value: at(90), raw: peak(90) }, { title: 'Very high', end: true, value: at(99), raw: peak(99) },
        { title: 'Highest', end: true, value: ([name, h]) => unit(name)(h.max), raw: ([, h]) => h.max },
      ],
    })) : null);
}

const PARTS = { summary: summaryPart, calls: callsPart, issues: issuesPart, usage: usagePart };

// Gives the export to the browser as a file; it is too long to read on a page.
async function save(button) {
  button.disabled = true;
  try {
    const report = await read('telemetry.export', { window: span });
    const file = URL.createObjectURL(new Blob([JSON.stringify(report, null, 2)], { type: 'application/json' }));
    const name = `trv-telemetry-${span}-${new Date().toISOString().slice(0, 10)}.json`;
    el('a', { href: file, download: name }).click();
    setTimeout(() => URL.revokeObjectURL(file), 60000);
    toast(`Downloaded ${name}.`);
  } catch (error) {
    toast(error.message, 'refused');
  }
  button.disabled = false;
}

function telemetry({ section: asked = 'summary' }) {
  const current = PARTS[asked] ? asked : 'summary';
  const holder = el('div');
  const draw = () => holder.replaceChildren(load(() => read('telemetry.report', {
    section: current, window: span, ...(current === 'calls' ? calls : {}),
  }), PARTS[current], { lines: 8 }));
  const pick = el('select', { 'aria-label': 'How far back', onchange: () => { span = pick.value; draw(); } },
    WINDOWS.map(([value, text]) => el('option', { value, selected: value === span }, text)));
  const button = can('telemetry.export') ? el('button', { type: 'button', class: 'quiet', onclick: () => save(button) }, 'Download it as a file') : null;
  const box = (name, label) => {
    const f = field({ name, type: 'bool', label, value: calls[name] });
    f.node.addEventListener('change', async () => { calls[name] = !!await f.read(); draw(); });
    return f.node;
  };
  draw();
  return page({
    title: 'Telemetry', lead: 'What the game asked of the server and what went wrong. It holds no player, account or address.',
    back: { href: '#/server', label: 'Server' }, actions: [el('div', {}, pick), button],
    tabs: SECTIONS.map(([key, label]) => ({ href: `#/server/telemetry/${key}`, label, current: key === current })),
  }, current === 'calls' ? el('div', { class: 'form' }, box('unanswered', 'Only calls left without an answer'), box('all', 'Also those never seen')) : null, holder);
}

// ----- audit log ---------------------------------------------------------------------------

const KINDS = [
  ['', 'Everything'], ['account.', 'Accounts, bans and mutes'], ['session.', 'Kicks'], ['auth.', 'Logins and sign-ups'], ['invite.', 'Invites'], ['redeem.', 'Redeem codes'], ['api.', 'API and apps'],
  ['access.', 'Blocked addresses'], ['inventory.', 'Items'], ['gear.', 'Gear'], ['gem.', 'Gems'], ['collection.', 'Collections'], ['claims.', 'Gifts'], ['wallet.', 'Wallets'],
  ['store.', 'Store'], ['market.', 'Marketplace'], ['trade.', 'Trades'], ['xp.', 'Experience'], ['level.', 'Class levels'], ['mastery.', 'Mastery'], ['world.', 'Worlds'], ['mob.', 'Creatures'],
  ['club.', 'Clubs'], ['server.', 'The server itself'], ['backups.', 'Downloaded backups'], ['admins.', 'Admins'], ['approvals.', 'What a second admin agreed to'], ['chat.', 'Chat commands and reports'], ['reports.', 'Closed reports'], ['appeals.', 'Replies to appeals'], ['feature.', 'Features'], ['schedule.', 'Planned tasks'], ['goals.', 'Community goals'], ['showcase.', 'Build showcase'], ['webhook.', 'Webhooks'], ['bugs.', 'Bug reports'], ['import.', 'Imports'], ['puppet.', 'Test players'], ['tower.', 'Shadow Tower'],
];
const AUDIT_FIRST = 50;

function audit() {
  let prefix = '';
  let n = AUDIT_FIRST;
  const most = META.limits.audit_tail_max;
  const holder = el('div');
  const get = () => auditEntries({ n, ...(prefix ? { action_prefix: prefix } : {}) });
  const draw = (entries) => {
    const older = el('button', { type: 'button', class: 'quiet', onclick: async () => {
      older.disabled = true;
      n = Math.min(n * 4, most);
      try { holder.replaceChildren(draw(await get())); } catch (error) { toast(error.message, 'refused'); older.disabled = false; }
    } }, 'Show older ones');
    return el('div', { class: 'described' }, table({
      rows: entries, filter: true, more: n, none: prefix ? 'Nothing of this kind has been done yet.' : 'Nothing has been done yet.',
      columns: [
        { title: 'What', main: true, value: auditText },
        { title: 'Details', value: (e) => e.note && e.note.replace(/(\d+) minute\(s\)/, (_, n) => duration(n * 60)) },
        { title: 'When', value: (e) => when(e.ts) },
        { title: 'By', value: (e) => e.actor_name || (e.actor_uid === 0 ? 'root' : `host user ${e.actor_uid}`) },
      ],
    }), entries.length >= n && n < most ? el('div', {}, older) : null);
  };
  const again = () => holder.replaceChildren(load(get, draw, { lines: 8 }));
  const pick = el('select', { 'aria-label': 'Kind of action', onchange: () => { prefix = pick.value; n = AUDIT_FIRST; again(); } }, KINDS.map(([value, text]) => el('option', { value }, text)));
  again();
  return frame('audit', 'Everything that was changed on the server, newest first.',
    section({ text: 'By an admin\'s name when this page was told it, else by the user on the host that the admin tool ran as. What players and the server did by themselves has the server\'s own.' }, el('div', { class: 'field' }, pick), holder));
}

const SWITCHED_AT = { web_signup: '#/access', two_factor: '#/access', api: '#/access/apps' };

function featureState(f) {
  if (!f.on) return tag('off');
  if (f.works) return tag('on', 'in');
  const lacks = f.needs.filter((need) => !need.met).map((need) => need.text);
  return el('span', {}, tag('waits', 'wait'), lacks.length ? ` for ${lacks.join(' and ')}` : null);
}

function featureTable({ features }) {
  const needed = (f) => f.needs.map((need) => need.text).join(', ') || 'Nothing';
  return table({
    rows: features, none: 'No features.',
    columns: [
      { title: 'Feature', main: true, value: (f) => f.title },
      { title: 'State', value: featureState },
      { title: 'What it does', value: (f) => f.text },
      { title: 'Needs', value: needed },
    ],
    buttons: (f) => {
      if (f.switch) return [link(SWITCHED_AT[f.name], 'Set it up')];
      return can('feature.set') ? [quick({
        title: f.on ? 'Turn off' : 'Turn on', method: 'feature.set', fixed: { on: !f.on, features: [f.name] },
        done: () => `${f.title} is ${f.on ? 'off' : 'on'}.`, then: () => learnFeatures().then(refresh),
      })] : [];
    },
  });
}

const featuresPage = () => frame('features', 'Each part of the server can be off alone. A switch here is kept over trvd.yaml.',
  section({ title: 'Features', text: 'What a feature needs has to work before you can turn it on. What it kept stays while it is off.' }, load(() => read('feature.list'), featureTable)));

export const routes = { server, 'server/schedule/:id?': ({ id }) => frame('schedule', 'What the server does later by itself.', schedulePart(id)), 'server/webhooks/:id?': ({ id }) => frame('webhooks', 'Which other programs are told what happens.', webhooksPart(id)), 'server/network': () => frame('network', 'How launchers show this server in their list.', networkPart()), 'server/features': featuresPage, 'server/health': healthPage, 'server/charts': chartsPage, 'server/money': () => frame('money', 'Where credits, cubits and flux come from and go.', moneyPart()), 'server/backups': backupsPage, 'server/telemetry/:section?': telemetry, 'server/audit': audit, 'server/admins': () => frame('admins', 'Who may use this page, and what each may do.', adminsPart()) };

export const places = [
  { title: 'Turn a feature on or off', words: 'switch module enable disable part themes devices bug reports discord bot load test', href: '#/server/features', method: 'feature.set' },
  { title: 'Server state', words: 'version uptime status motd locked', href: '#/server', method: 'server.state' },
  { title: 'Welcome screen', words: 'greeting title text news', href: '#/server', method: 'server.welcome' },
  { title: 'Message of the day', words: 'motd welcome greeting', href: '#/server', method: 'server.motd' },
  { title: 'Lock or open logins', words: 'maintenance close door whitelist staff only', href: '#/server', method: 'server.lock' },
  { title: 'Back up now', words: 'backup save copy database', href: '#/server/backups', method: 'server.backup' },
  { title: 'Backups', words: 'copies database download restore age', href: '#/server/backups', method: 'backups.list' },
  { title: 'Plan something for later', words: 'schedule scheduler timer automatic daily weekly announcement event restart gift sign-ups', href: '#/server/schedule', method: 'schedule.save' },
  { title: 'Webhooks', words: 'discord channel tell other programs events https secret signature rare drop', href: '#/server/webhooks', method: 'webhook.list' },
  { title: 'Server list', words: 'network launcher listed description tags region verified logo banner', href: '#/server/network', method: 'network.show' },
  { title: 'What is planned', words: 'schedule scheduler tasks log ran skipped', href: '#/server/schedule', method: 'schedule.list' },
  { title: 'Reload the settings', words: 'config trvd.yaml apply', href: '#/server', method: 'server.reload' },
  { title: 'Restart the server', words: 'reboot shutdown countdown maintenance', href: '#/server', method: 'server.shutdown' },
  { title: 'Stop the server', words: 'shutdown turn off halt countdown', href: '#/server', method: 'server.shutdown' },
  { title: 'Services', words: 'mail captcha human check file host cdn disk space certificate days check', href: '#/server/health', method: 'server.health' },
  { title: 'Server health', words: 'lag slow performance metrics busy tick threads', href: '#/server/health', method: 'server.metrics' },
  { title: 'Money watch', words: 'economy currency credits cubits flux inflation sources sinks jumps warning odd', href: '#/server/money', method: 'economy.watch' },
  { title: 'Charts', words: 'graph statistics history players online sign-ups returning retention money economy load over time', href: '#/server/charts', method: 'server.history' },
  { title: 'Network per player', words: 'ping latency bandwidth traffic data', href: '#/server/health', method: 'server.net' },
  { title: 'Telemetry', words: 'calls issues usage crashes statistics', href: '#/server/telemetry', method: 'telemetry.report' },
  { title: 'Download the telemetry', words: 'export json file', href: '#/server/telemetry', method: 'telemetry.export' },
  { title: 'Agree to another admin\'s action', words: 'approve approval second waiting refuse', href: '#/server/admins', method: 'approvals.list' },
  { title: 'Admins', words: 'roles owner moderator event host read only rights people names', href: '#/server/admins', method: 'admins.list' },
  { title: 'Audit log', words: 'history who did what log changes', href: '#/server/audit', method: 'audit.tail' },
];
