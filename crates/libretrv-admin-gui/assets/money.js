// The money watch: what each source gave and took, and the days that stand out.
import { el, empty, load, number, people, playerLink, plural, read, section, table, words } from './ui.js';
import { REASONS, SOURCES, named } from './players.js';

const SPANS = [[1, 'Today'], [7, '7 days'], [30, '30 days'], [90, '90 days']];
const KINDS = [
  ['play', 'Earned and spent', 'What players got and paid.'],
  ['admin', 'By admins', 'What admins gave and took.'],
  ['between', 'Between players', 'It changed hands, so there is no more or less of it, but for what the Marketplace keeps.'],
  ['account', 'Accounts put back, emptied or deleted', 'Nobody earned or spent it.'],
];
let reach = 7;

const from = (row) => (row.currency === 'flux' ? SOURCES[row.reason] : REASONS[row.reason]) || words(row.reason);
const dayText = (day) => new Date(`${day}T00:00:00Z`).toLocaleDateString('en-GB', { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });

function flowsTable(rows) {
  const amounts = [['Came', 'came'], ['Went', 'went'], ['Came before', 'came_before'], ['Went before', 'went_before']];
  return table({
    rows,
    columns: [
      { title: 'From or to', main: true, value: from },
      { title: 'Currency', value: (r) => words(r.currency) },
      ...amounts.map(([title, key]) => ({ title, end: true, value: (r) => number(r[key]), raw: (r) => r[key] })),
    ],
  });
}

function jumpsTable(jumps, all) {
  return table({
    rows: jumps, more: 20,
    columns: [
      { title: 'What', main: true, value: (j) => `${words(j.currency)} ${j.came ? 'came' : 'went'}: ${from(j)}` },
      { title: 'Day', value: (j) => dayText(j.day), raw: (j) => j.day },
      { title: 'Amount', end: true, value: (j) => number(j.amount), raw: (j) => j.amount },
      { title: 'Usual', end: true, value: (j) => number(j.usual), raw: (j) => j.usual },
      { title: 'Most by', value: (j) => (j.movers.length ? el('div', {}, j.movers.map((m) => el('div', {}, playerLink(named(all, m.account)), ` ${number(m.amount)}`))) : 'no longer kept') },
    ],
  });
}

function ruleText({ times, days, days_min: known, least }) {
  const amounts = least.map(([currency, amount]) => `${number(amount)} ${currency}`);
  return `A day stands out when a source moved at least ${times} times its usual amount and at least ${amounts.slice(0, -1).join(', ')} or ${amounts.at(-1)}. Usual is the middle of the ${days} days before, once ${plural(known, 'day')} are known. Moves between players do not count.`;
}

function draw([{ flows, jumps, rule }, all]) {
  return el('div', { class: 'page' },
    section({ title: 'Days that stand out', text: ruleText(rule) }, jumps.length ? jumpsTable(jumps, all) : empty('No day stands out.')),
    ...KINDS.map(([kind, title, text]) => {
      const rows = flows.filter((f) => f.source === kind);
      return rows.length ? section({ title, text }, flowsTable(rows)) : null;
    }),
    flows.length ? el('p', { class: 'hint' }, 'Before means as many days before these. Flux counts what came into and left the bags, so flux put into a chest went. Days are in UTC.') : empty('No money moved in this time.'));
}

export function moneyPart() {
  const holder = el('div', { class: 'page' });
  const show = () => holder.replaceChildren(load(() => Promise.all([read('economy.watch', { days: reach }), people()]), draw, { lines: 8 }));
  const pick = el('select', { 'aria-label': 'How far back', onchange: (event) => { reach = Number(event.target.value); show(); } },
    SPANS.map(([days, label]) => el('option', { value: days, selected: days === reach }, label)));
  show();
  return [el('div', { class: 'table-tools' }, pick), holder];
}
