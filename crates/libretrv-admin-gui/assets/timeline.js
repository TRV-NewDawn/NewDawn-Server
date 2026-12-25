// A player's timeline: all that is known of them, the newest first, on one page.
import { can, el, empty, notice, people, playerLink, read, section, table, toast, when, words } from './ui.js';
import { auditText } from './overview.js';
import { KINDS, author, itemName, named, nameAll, stacks } from './players.js';

const PAGE = 50;
const SHOWN = [
  ['', 'Everything'], ['sanction', 'Bans, mutes and kicks'], ['note', 'Notes'], ['report', 'Spam reports'], ['appeal', 'Appeals against bans'], ['action', 'What admins and the server did'],
  ['trade', 'Trades'], ['event', 'Rare drops, contests and signs of cheating'], ['sign_ins', 'Sign-ins and account security'],
];

const SECURITY = {
  sign_up: 'Made their account', sign_up_waiting: 'Made their account and waited for approval', signed_out: 'Signed out', disowned: 'Said that a sign-in was not theirs',
  password_changed: 'Password changed', email_changed: 'Email address changed', two_factor_changed: '2FA changed', passkey_changed: 'Passkeys',
};
const HOW = {
  page: 'on the account page', link: 'with a mailed link', code: 'with a code', back: 'the one from before was put back', removed: 'it was removed',
  app: 'on, with an app', email: 'on, with codes by mail', codes: 'new recovery codes', trusted: 'skipped by a browser for 30 days', untrusted: 'asked of a browser again', 'no-codes': 'recovery codes ended', added: 'one added', ended: 'all ended', off: 'off',
};

function happened({ what, details: d }) {
  switch (what) {
    case 'rare_drop': return el('span', {}, 'Rare drop: ', itemName(d.item));
    case 'contest_won': return `Won a contest: ${d.name || words(d.board)}, place ${d.rank}`;
    case 'cheat_signal': return `The server saw: ${d.words}`;
    case 'new_device': return `Signed in from a new device: ${d.device}`;
    case 'app_allowed': return `Let ${d.name} read their data`;
    case 'app_withdrawn': return `Withdrew ${d.name}`;
    default: {
      const how = what === 'passkey_changed' && d.now === 'removed' ? 'one removed' : HOW[d.how || d.now];
      return `${SECURITY[what] || words(what)}${d.device ? `: ${d.device}` : how ? `: ${how}` : ''}`;
    }
  }
}

function told(p, all, entry) {
  switch (entry.kind) {
    case 'sanction': return KINDS[entry.what].noun;
    case 'note': return 'Note';
    case 'appeal': return 'Appealed a ban';
    case 'report': return el('span', {}, entry.what === 'of' ? 'Reported for spam by ' : 'Reported for spam: ', playerLink(named(all, entry.other)));
    case 'action': return auditText({ action: entry.what, target: `account:${p.id}`, named: p });
    case 'trade': return el('span', {}, 'Trade with ', playerLink(named(all, entry.other)));
    case 'sign_in': return 'Signed in';
    default: return happened(entry);
  }
}

function more(entry) {
  switch (entry.kind) {
    case 'sanction': return el('span', {}, entry.text, entry.what === 'kick' ? null : entry.until ? [', until ', when(entry.until)] : ', for good');
    case 'trade': return el('div', {}, el('div', {}, 'Gave ', stacks(entry.gave)), el('div', {}, 'Got ', stacks(entry.got)));
    case 'report': return entry.text ? `Closed: ${entry.text}` : 'Still open';
    case 'appeal': return el('div', {}, el('div', {}, entry.text), el('div', {}, entry.details ? `Reply${entry.details.lifted ? ', ban lifted' : ''}: ${entry.details.reply}` : 'No reply yet'));
    case 'sign_in': return entry.text || 'Address not kept';
    default: return entry.text || null;
  }
}

// One of trvd's two lists, read page by page.
function source(method, params) {
  const held = { entries: [], next: undefined, done: false };
  held.read = async () => {
    const page = await read(method, { ...params, limit: PAGE, ...(held.next ? { before: held.next } : {}) });
    held.entries.push(...page.entries);
    held.next = page.next;
    held.done = !page.next;
  };
  return held;
}

export function timeline(p) {
  const holder = el('div', { class: 'part' });
  let turn = 0;
  const show = async (kind) => {
    turn += 1;
    const mine = turn;
    const lists = [];
    if (kind !== 'sign_ins') lists.push(source('account.timeline', { account: p.id, ...(kind ? { kinds: [kind] } : {}) }));
    if (can('account.sign_ins') && (!kind || kind === 'sign_ins')) lists.push(source('account.sign_ins', { account: p.id }));
    holder.setAttribute('aria-busy', 'true');
    // Older entries of one list may still be missing before the time the other was read to.
    const reached = () => Math.max(0, ...lists.filter((l) => !l.done).map((l) => new Date(l.next).getTime()));
    const further = async () => {
      const to = reached();
      const behind = lists.filter((l) => !l.done && (!l.next || new Date(l.next).getTime() === to));
      await Promise.all(behind.map((l) => l.read()));
    };
    const draw = async (all) => {
      const to = reached();
      const entries = lists.flatMap((l) => l.entries).filter((e) => new Date(e.at).getTime() >= to).sort((a, b) => new Date(b.at) - new Date(a.at));
      await nameAll(entries.flatMap((e) => [...(e.gave || []), ...(e.got || [])].map((s) => s.prefab).concat(e.what === 'rare_drop' ? [e.details.item] : [])));
      if (mine !== turn) return;
      const older = el('button', { type: 'button', class: 'quiet', onclick: async () => {
        older.disabled = true;
        try { await further(); await draw(all); } catch (error) { older.disabled = false; toast(error.message, 'refused'); }
      } }, 'Show older');
      holder.replaceChildren(...[
        entries.length ? table({
          rows: entries, more: Infinity, filter: true, compact: true,
          columns: [
            { title: 'What', main: true, value: (e) => told(p, all, e) },
            { title: 'More', value: more },
            { title: 'By', value: (e) => (e.by ? author(e.by, all) : { sanction: 'not known', action: 'the server' }[e.kind] || null) },
            { title: 'When', side: true, value: (e) => when(e.at), raw: (e) => new Date(e.at) },
          ],
        }) : empty('Nothing of this kind is known of them.'),
        to ? older : null,
      ].filter(Boolean));
      holder.removeAttribute('aria-busy');
    };
    try {
      const [all] = await Promise.all([people(), ...lists.map((l) => l.read())]);
      await draw(all);
    } catch (error) {
      if (mine !== turn) return;
      holder.replaceChildren(notice('refused', el('p', {}, error.message), el('button', { type: 'button', class: 'quiet', onclick: () => show(kind) }, 'Try again')));
      holder.removeAttribute('aria-busy');
    }
  };
  const pick = el('select', { 'aria-label': 'What to show', onchange: (event) => show(event.target.value) },
    SHOWN.filter(([kind]) => kind !== 'sign_ins' || can('account.sign_ins')).map(([kind, label]) => el('option', { value: kind }, label)));
  holder.append(el('div', { class: 'bars' }, el('span'), el('span'), el('span')));
  show('');
  return section({ title: 'All that happened', text: 'The newest first. A login ticket shows for a day after it ends, and most events for a year.' }, el('div', { class: 'table-tools' }, pick), holder);
}
