// The inbox: what players sent the admins, the appeals against bans and the spam reports.
import {
  action, actions, can, el, empty, facts, link, load, nameOf, number, people, playerLink, plural, read, refresh, section, table, tag, when,
} from './ui.js';
import { areaPage, author, named } from './players.js';

const OUTCOME_MAX = 200;
const REPLY_MAX = 1000;
const DATED = 'The ban ends on its day';
// Each with whether it lifts the ban.
const REPLIES = [
  ['The ban was a mistake', true, 'We looked at your ban again. It was a mistake, and we lifted it. We are sorry.'],
  ['The ban was long enough', true, 'We looked at your ban again and lifted it. Please keep to the rules from now on.'],
  [DATED, false, 'We looked at your ban again. It stays until the day shown on your account page.'],
  ['The ban stays', false, 'We looked at your ban again. What we saw broke the rules, so it stays.'],
];
const OUTCOMES = ['Warned in chat', 'Muted for a day', 'Kept from trading', 'Banned', 'Nothing wrong found'];

const written = (text) => el('blockquote', { class: 'written' }, text);
const ends = (ban) => (ban.ends_at ? el('span', {}, 'ends ', when(ban.ends_at)) : 'for good');

function about(appeal, all) {
  const { ban } = appeal;
  return el('div', { class: 'part' }, written(appeal.text), facts([
    ['Ban', ban.in_force ? ends(ban) : ban.lifted_at ? el('span', {}, 'lifted ', when(ban.lifted_at)) : 'over'],
    ['Why, for admins', ban.reason],
    ['Why, as they read it', ban.told || 'no reason given'],
    ['By', ban.author ? author(ban.author, all) : 'not known'],
    ['More', link(`#/players/${appeal.account.id}/moderation`, 'Moderation page')],
  ]));
}

function openAppeal(appeal, all) {
  const name = nameOf(named(all, appeal.account));
  const node = action({
    title: name, method: 'appeals.answer', fixed: { id: appeal.id }, submit: 'Send reply', danger: false,
    text: ['Appeal sent ', when(appeal.created_at), '.'],
    fields: [
      { name: 'text', label: 'Reply', type: 'long', max: REPLY_MAX, help: 'They read it on the website, and by mail when mails are on. Your name is not shown.' },
      { name: 'lift', label: 'The ban', type: 'select', placeholder: 'Choose', options: [['no', 'Stays as it is'], ['yes', 'Ends now']] },
    ],
    build: ({ text, lift }) => ({ text, lift: lift === 'yes' }),
    done: ({ mailed }) => `${name} can read the reply on the website${mailed ? ', and a mail is on its way' : ''}.`, then: refresh,
  });
  const form = node.querySelector('form');
  const [text, lift] = [form.querySelector('textarea'), form.querySelector('select')];
  const ready = el('div', { class: 'ready', role: 'group', 'aria-label': 'Ready-made replies' }, REPLIES.filter(([label]) => appeal.ban.ends_at || label !== DATED).map(([label, lifts, reply]) => el('button', { type: 'button', class: 'quiet', onclick: () => {
    text.value = reply;
    lift.value = lifts ? 'yes' : 'no';
    for (const field of [text, lift]) field.dispatchEvent(new Event('input', { bubbles: true }));
    text.focus();
  } }, label)));
  form.prepend(el('div', { class: 'form-note part' }, about(appeal, all), ready));
  return node;
}

function openReport(report, all) {
  const reported = nameOf(named(all, report.reported));
  const reporter = named(all, report.reporter);
  const node = action({
    title: reported, method: 'reports.resolve', fixed: { id: report.id }, submit: 'Resolve',
    text: [`Reported for spam by ${nameOf(reporter)} `, when(report.created_at), `. ${plural(report.against_open, 'report')} open against them.`],
    fields: [{ name: 'outcome', label: 'What came of it', recall: 'outcome', options: OUTCOMES, placeholder: 'Muted for a day', max: OUTCOME_MAX, help: 'Kept with the report, for the other admins and moderators.' }],
    done: () => `The report on ${reported} is resolved.`, then: refresh,
  });
  node.querySelector('form').prepend(el('p', { class: 'form-note' }, 'Mute or ban them on ', link(`#/players/${report.reported.id}/moderation`, `${reported}'s moderation page`), '. ', playerLink(reporter), ' reported them.'));
  return node;
}

function appealsTable(rows, all, none) {
  return table({
    rows, none, filter: true, open: (a) => `#/players/${a.account.id}/moderation`,
    columns: [
      { title: 'Player', main: true, value: (a) => nameOf(named(all, a.account)) },
      { title: 'Appeal', value: (a) => written(a.text) },
      { title: 'Sent', value: (a) => when(a.created_at) },
      { title: 'Reply', value: (a) => (a.reply ? written(a.reply.text) : 'none yet') },
      { title: 'Ban', value: (a) => (a.reply ? tag(a.reply.lifted ? 'Lifted' : 'Kept') : ends(a.ban)) },
      { title: 'By', value: (a) => (a.reply && a.reply.by ? author(a.reply.by, all) : null) },
    ],
  });
}

function reportsTable(rows, all, none) {
  return table({
    rows, none, filter: true, open: (r) => `#/players/${r.reported.id}/moderation`,
    columns: [
      { title: 'Reported', main: true, value: (r) => nameOf(named(all, r.reported)) },
      { title: 'By', value: (r) => playerLink(named(all, r.reporter)) },
      { title: 'When', value: (r) => when(r.created_at) },
      { title: 'Open against them', end: true, value: (r) => number(r.against_open) },
      { title: 'What came of it', value: (r) => r.outcome || 'still open' },
    ],
  });
}

const sent = (row) => new Date(row.created_at).getTime();

export function inboxPage({ show }) {
  const all = show === 'all';
  const get = (params) => Promise.all([
    can('appeals.list') ? read('appeals.list', params) : [], can('reports.list') ? read('reports.list', params) : [], people(),
  ]);
  const drawOpen = ([appeals, reports, players]) => {
    if (!appeals.length && !reports.length) return empty('Nothing is open. Banned players write an appeal on the website, and players report spam from the chat menu.');
    const rows = [
      ...appeals.map((a) => [sent(a), can('appeals.answer') ? () => openAppeal(a, players) : null]),
      ...reports.map((r) => [sent(r), can('reports.resolve') ? () => openReport(r, players) : null]),
    ].filter(([, draw]) => draw).sort(([a], [b]) => a - b).map(([, draw]) => draw());
    return el('div', { class: 'part' }, actions(...rows),
      appeals.length && !can('appeals.answer') ? appealsTable(appeals, players) : null,
      reports.length && !can('reports.resolve') ? reportsTable(reports, players) : null);
  };
  const drawDone = ([appeals, reports, players]) => el('div', { class: 'part' },
    el('h3', {}, 'Appeals'), appealsTable(appeals.filter((a) => a.reply), players, 'No appeal has a reply yet.'),
    el('h3', {}, 'Spam reports'), reportsTable(reports.filter((r) => r.resolved_at), players, 'No report has been resolved yet.'));
  return areaPage('Inbox', 'Appeals against bans and spam reports from the chat menu, the oldest first. The reported chat line is not kept.', '#/players/reports',
    section({ title: 'Open', actions: [link(all ? '#/players/reports' : '#/players/reports/all', all ? 'Hide closed ones' : 'Show closed ones too')] },
      load(() => get({ all: false }), drawOpen)),
    all ? section({ title: 'Closed' }, load(() => get({ all: true }), drawDone)) : null);
}
