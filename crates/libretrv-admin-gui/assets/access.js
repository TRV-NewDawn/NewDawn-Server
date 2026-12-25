// Who gets in: sign-ups and the players waiting, codes, blocked addresses and the logins that hold.
import {
  WHY,
  META, action, actions, activity, can, duration, el, facts, field, form, link, load, nameOf, notice, number, page, people, playerLink, plural, quick, read, refresh, secret, section, table, tag, when,
} from './ui.js';
import { openSetup, ready } from './setup.js';

// libretrv-admin's bounds that META.limits leaves out.
const CODE_USES_MAX = 1000;
const CODE_DAYS_MAX = 365;
const NOTE_MAX = 64;
const REASON_MAX = 200;
const NAME_MAX = 64;
const STACKS_MAX = 10;

const TABS = [
  ['', 'Sign-ups', 'auth.status'],
  ['codes', 'Codes', 'invite.list'],
  ['blocks', 'Blocked addresses', 'access.denied'],
  ['logins', 'Logins', 'auth.sessions'],
];

function frame(current, lead, ...parts) {
  return page({
    title: 'Access', lead,
    tabs: TABS.filter(([, , method]) => can(method)).map(([key, label]) => ({ href: key ? `#/access/${key}` : '#/access', label, current: key === current })),
  }, parts);
}

// A part of a page that can be loaded again by itself, so that a code shown once stays in sight.
function live(get, draw) {
  const node = el('div');
  const again = () => node.replaceChildren(load(get, draw));
  again();
  return { node, again };
}

// The players by id, for results that name them by a bare id. Such a list still shows, with the
// ids alone, when the names do not load.
async function names() {
  const byId = new Map((await people().catch(() => [])).map((p) => [p.id, p]));
  return (id) => byId.get(id) || { id, label: null };
}

// ----- sign-ups ----------------------------------------------------------------------------

function modes(status) {
  return [
    ['invite', 'Only with an invite code', `A new player types a new name and password in the game's login window, then the code.${status.setup.joins || (status.web_signup && ready(status)) ? ' The account web page takes the code too.' : ''}`],
    ['open', 'Anyone, without a code', `Players sign up on the account web page with their email address. The game's login window signs up nobody new.${ready(status) ? '' : ' A window opens first to set it up.'}`],
    ['off', 'Nobody', 'No new players. Setup and reset codes for existing players still work.'],
  ];
}

const NOW = {
  invite: 'New players need an invite code now.',
  open: 'Anyone can sign up now.',
  off: 'Nobody new can sign up now.',
};

function signup(status) {
  const where = 'the account web page';
  return el('div', { class: 'described' },
    status.mode === 'glyph' ? notice('plain', 'This server leaves logins to Glyph (auth.mode in trvd.yaml), so nobody signs up on it and this setting does nothing for now.') : null,
    form({
      title: 'Save', method: 'auth.signup',
      fields: [
        { name: 'mode', type: 'choice', label: 'New accounts', options: modes(status), value: status.signup },
        { name: 'approval', type: 'bool', label: 'Let each new player in myself', help: 'They wait on this page until you let them in.', value: status.approval },
      ],
      instead: ({ mode, approval }) => {
        if (mode !== 'open' || mode === status.signup || ready(status)) return false;
        openSetup(approval);
        return true;
      },
      build: ({ mode, approval }) => {
        const changed = {};
        if (mode !== status.signup) changed.mode = mode;
        if (approval !== status.approval) changed.approval = approval;
        if (!Object.keys(changed).length) throw new Error('It is set like that already.');
        return changed;
      },
      confirm: ({ mode, approval }) => {
        const checked = approval ?? status.approval;
        if (mode === 'open') {
          return {
            title: 'Let anyone sign up?', button: 'Open sign-ups', danger: false,
            text: `Anyone who finds ${where} can make an account${checked ? ', and waits until you let them in.' : ' and play. To look at each new player first, cancel and tick "Let each new player in myself".'}`,
          };
        }
        if (approval === false && (mode || status.signup) === 'open') {
          return { title: 'Stop checking new players?', button: 'Stop checking', danger: false, text: `Sign-ups are open, so anyone who finds ${where} can make an account and play.` };
        }
        return null;
      },
      done: (now) => NOW[now.signup] + (now.approval && now.signup !== 'off' ? ' Each one waits for you.' : ''),
      then: refresh,
    }),
    status.mode === 'glyph' ? null : webPage(status),
    status.switched.length ? el('p', { class: 'aside' }, `An admin set this while the server ran, so it counts over ${new Intl.ListFormat('en-GB').format(status.switched.map((name) => (name === 'web' ? 'auth.web_signup' : `auth.${name}`)))} in trvd.yaml.`) : null);
}

// What the account web page signs up with, and the way to change it.
function webPage(status) {
  const { mail, mail_proven: proven, captcha, joins, full } = status.setup;
  const stopped = status.signup === 'open' && !proven;
  return el('div', { class: 'described-part web-setup' },
    el('h3', {}, 'Sign-up on the account web page'),
    stopped ? notice('refused', 'Nobody can sign up: the mail server is not tested.') : null,
    joins && full ? notice('plain', 'It sent as many codes as it may for now, so new players have to wait.') : null,
    facts([
      ['New accounts there', joins ? 'yes' : 'no'],
      ['Codes are sent by', mail ? `${mail.host}${proven ? '' : ', not tested yet'}` : 'no mail server yet'],
      ['Human check', captcha ? 'on' : 'off'],
    ]),
    can('mail.set') ? el('div', {}, el('button', { type: 'button', class: 'quiet', onclick: () => openSetup() }, mail ? 'Change the setup' : 'Set it up')) : null);
}

const NOTICE_MAX = 500;
const ADDRESS_MAX = 300;

function siteNotice({ notice: text }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the notice', method: 'server.notice', submit: 'Save',
      fields: [{ name: 'text', type: 'long', label: 'Notice', value: text || undefined, max: NOTICE_MAX, help: `Plain text, up to 6 lines. ${text ? 'The page shows one now.' : 'The page shows none now.'}` }],
      done: () => 'The account web page shows it now.', then: refresh,
      extra: text ? quick({ title: 'Take it away', method: 'server.notice', fixed: {}, done: () => 'The notice is gone.', then: refresh }) : null,
    }));
}

function banner({ banner: picture, banner_link: opens }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the banner', method: 'server.banner', submit: 'Save',
      fields: [
        { name: 'picture', label: 'Address of the picture', value: picture || undefined, max: ADDRESS_MAX, help: 'A PNG, JPEG or WebP at a secure web address, about 1920 by 720.' },
        { name: 'link', label: 'Page that it opens', value: opens || undefined, max: ADDRESS_MAX, optional: true },
      ],
      done: () => 'The launcher shows it from its next start.', then: refresh,
      extra: picture ? quick({ title: 'Take it away', method: 'server.banner', fixed: {}, done: () => 'The banner is gone.', then: refresh }) : null,
    }));
}

function waiting(rows) {
  const glyph = rows.filter((p) => !p.account);
  return el('div', { class: 'described' },
    table({
      rows,
      none: 'Nobody is waiting. Players show up here when you let each one in yourself, or when someone the server does not know tries to log in with Glyph.',
      columns: [
        { title: 'Player', main: true, value: (p) => (p.account ? link(`#/players/${p.account}`, p.display_name) : p.display_name || 'No name yet') },
        { title: 'What they did', value: (p) => (p.account ? 'Signed up' : `Tried to log in with Glyph ${plural(p.attempts, 'time')}`) },
        { title: 'First', value: (p) => when(p.first_seen) },
        { title: 'Last', value: (p) => when(p.last_seen) },
      ],
      buttons: (p) => quick({
        title: 'Let in', kind: 'main', method: 'account.allow_pending', fixed: { token: p.token },
        done: (r) => `${p.display_name || nameOf(r)} can play now.`, then: refresh,
      }),
    }),
    glyph.length ? actions({
      title: 'Let in under a name', text: 'Lets in one of the Glyph players above and names them in these lists.', method: 'account.allow_pending', submit: 'Let in',
      fields: [
        { name: 'token', type: 'select', label: 'Player', options: glyph.map((p) => [p.token, `${p.display_name || 'No name yet'}, last tried ${duration((Date.now() - new Date(p.last_seen)) / 1000)} ago`]) },
        { name: 'display_name', label: 'Name', max: NAME_MAX },
      ],
      done: (r) => `${nameOf(r)} can play now.`, then: refresh,
    }) : null);
}

const ENCRYPTED = { off: 'no', allow: 'when the player\'s game does it', require: 'always' };

// Whoever waits comes first; with nobody waiting the settings do.
function access() {
  const get = async () => (can('account.pending') ? read('account.pending') : null);
  return frame('', 'Who gets into the server, and how.', load(get, (rows) => {
    const queue = rows && section({ title: 'Waiting to be let in' }, waiting(rows));
    const first = rows && rows.length > 0;
    return el('div', { class: 'page' }, first ? queue : null, settings(), first ? null : queue, now());
  }));
}

function settings() {
  return [
    section({ title: 'Who can sign up' }, load(() => read('auth.status'), signup, { lines: 5 })),
    can('server.notice') && can('server.state') ? section({ title: 'Notice for everyone who signs in or signs up', text: 'It stands at the top of the account web page before the forms, and in the launcher.' }, load(() => read('server.state'), siteNotice)) : null,
    can('server.banner') && can('server.state') ? section({ title: 'Banner in the launcher', text: 'The picture at the top of the launcher.' }, load(() => read('server.state'), banner)) : null,
  ];
}

function now() {
  return section({ title: 'Right now' }, load(() => read('auth.status'), (status) => facts([
      ['Players with a login', number(status.logins)],
      ['Sign-ups waiting for you', number(status.awaiting)],
      ['Logins that hold now', link('#/access/logins', number(status.live_tickets))],
      ['Passwords are checked by', status.mode === 'glyph' ? 'Glyph' : 'this server'],
      ['Game traffic is encrypted', ENCRYPTED[status.key_exchange] || status.key_exchange],
    ])));
}

// ----- codes -------------------------------------------------------------------------------

const KINDS = { invite: 'Invite', setup: 'Setup code', redeem: 'Redeem code' };

function codeTable({ rows, who }, again) {
  const spent = (c) => (c.revoked_at ? 'revoked' : c.uses_left === 0 ? 'used up' : 'ended');
  return table({
    rows: [...rows].sort((a, b) => b.live - a.live), filter: true,
    none: 'No codes yet. The invites and redeem codes you make show up here.',
    columns: [
      { title: 'For', main: true, value: (c) => (c.account ? playerLink(who(c.account)) : c.note || 'Anyone') },
      { title: 'Kind', value: (c) => (c.inviter ? el('span', {}, `${KINDS[c.kind]} from `, playerLink(who(c.inviter))) : KINDS[c.kind] || c.kind) },
      { title: 'Left', value: (c) => (c.live ? `${number(c.uses_left)} of ${number(c.uses_left + c.uses)}` : tag(spent(c))) },
      { title: 'Made', value: (c) => when(c.created_at) },
      { title: 'Ends', value: (c) => when(c.expires_at) },
    ],
    buttons: (c) => (c.live ? quick({
      title: 'Revoke', method: 'invite.revoke', fixed: { id: c.id },
      confirm: {
        title: `Revoke this ${KINDS[c.kind] ? KINDS[c.kind].toLowerCase() : 'code'}?`, button: 'Revoke',
        text: `The code${c.note ? ` for "${c.note}"` : ''} stops working at once. What it already gave stays.`,
      },
      done: () => 'The code no longer works.', then: again,
    }) : null),
  });
}

const HOW = {
  invite: 'A new player types a new name and password in the game\'s login window, then this code in the box that opens.',
  redeem: 'A player types /redeem and this code in the game\'s chat. The gift waits in their Claims window, once per player.',
};

function shownOnce(code) {
  return el('div', { class: 'described' },
    el('p', {}, `${KINDS[code.kind]} for ${plural(code.uses, 'player')}, `, code.expires_at ? el('span', {}, 'ends ', when(code.expires_at)) : 'without an end', '.'),
    secret(code.code), el('p', { class: 'hint' }, HOW[code.kind]));
}

// Rows of an item and how many of it.
function stacks() {
  const rows = [];
  const list = el('div', { class: 'stat-rows' });
  const more = el('button', { type: 'button', class: 'quiet', onclick: () => add().item.focus() }, 'Add another item');
  const add = () => {
    const row = {
      item: field({ name: 'item', type: 'item', label: rows.length ? 'And' : 'Item', optional: rows.length > 0 }),
      count: field({ name: 'count', type: 'int', label: 'How many', value: 1, min: 1, max: META.limits.grant_max }),
    };
    rows.push(row);
    list.append(el('div', { class: 'stat-row' }, row.item.node, row.count.node));
    more.disabled = rows.length >= STACKS_MAX;
    return row;
  };
  const value = (f) => {
    f.say('');
    try { return f.read(); } catch (error) { f.say(error.message); throw error; }
  };
  add();
  return {
    node: el('div', { class: 'field item' }, list, el('div', {}, more)),
    read: () => {
      const items = rows.map((row) => ({ item: value(row.item), count: value(row.count) })).filter((stack) => stack.item);
      if (!items.length) throw new Error('Choose at least one item.');
      if (items.some((stack) => stack.count === undefined)) throw new Error('Say how many of each item.');
      return items;
    },
  };
}

// The notes the game has for a gift.
const GIFT_TEXTS = [
  ['SpecialCampaignItem', 'Special campaign item'], ['GiftFromTrove', 'Gift from Trove'], ['GiftFromOperationsTeam', 'Gift from the operations team'],
  ['ThankYouForYourPatience', 'Thank you for your patience'], ['ApologyForTheBugs', 'Apology for the bugs'], ['Enjoy', 'Enjoy'],
];

const redeemFields = () => [
  { name: 'uses', type: 'int', label: 'Players', value: 1, min: 1, max: CODE_USES_MAX, help: 'Each can use it once.' },
  { name: 'days', type: 'int', label: 'Days it works', value: 14, min: 1, max: CODE_DAYS_MAX, optional: true, help: 'Empty for no end.' },
  { name: 'code', label: 'Your own code', optional: true, max: 40, placeholder: 'Made for you', help: '4 to 24 letters and digits.' },
  { name: 'note', label: 'What it is for', optional: true, max: NOTE_MAX, help: 'Only admins see this.' },
];

function itemCode(then) {
  const gift = stacks();
  const node = action({
    title: 'For items', text: 'A code for up to 10 kinds of item that you choose.', method: 'redeem.create', submit: 'Make the code',
    fields: [{ name: 'text', type: 'select', label: 'Note on the gift', options: GIFT_TEXTS, value: 'SpecialCampaignItem' }, ...redeemFields()],
    build: (values) => ({ ...values, items: gift.read() }),
    done: shownOnce, then,
  });
  if (node) node.querySelector('form').prepend(gift.node);
  return node;
}

function codes() {
  const list = live(async () => ({ rows: await read('invite.list'), who: await names() }), (data) => codeTable(data, () => list.again()));
  const hint = el('div', { hidden: true });
  read('auth.status').then(({ signup: mode }) => {
    if (mode === 'invite') return;
    hint.replaceChildren(notice('plain', el('p', {}, mode === 'open' ? 'Sign-ups are open, so new players need no code right now. ' : 'Sign-ups are off, so an invite works only once you turn them on again. ', link('#/access', 'Who can sign up'))));
    hint.hidden = false;
  }, () => {});
  return frame('codes', 'Invites let new players sign up, setup codes give an existing player a new password, and redeem codes give a gift.',
    section({ title: 'Codes' }, list.node),
    can('invite.create') ? section({ title: 'Make an invite', text: 'A code that lets new players sign up.' }, hint, form({
      title: 'Make an invite', method: 'invite.create',
      fields: [
        { name: 'uses', type: 'int', label: 'New players', value: 1, min: 1, max: CODE_USES_MAX, help: 'How many can use it.' },
        { name: 'days', type: 'int', label: 'Days it works', value: 7, min: 1, max: CODE_DAYS_MAX, optional: true, help: 'Empty for no end.' },
        { name: 'note', label: 'Who it is for', optional: true, max: NOTE_MAX, help: 'Only admins see this.' },
        { name: 'inviter', type: 'account', label: 'Invited by', optional: true, placeholder: 'Nobody', help: 'It counts toward this player\'s badge for bringing friends.' },
      ],
      done: shownOnce, then: () => list.again(),
    })) : null,
    can('redeem.create') ? section({ title: 'Make a redeem code', text: 'A code that players type in the game\'s chat to get a gift.' }, actions(
      itemCode(() => list.again()),
      {
        title: 'For a ready-made gift', text: 'A code for one of the gifts that the game itself defines.', method: 'redeem.create', submit: 'Make the code',
        fields: [{ name: 'template', label: 'Gift', names: 'gift', placeholder: 'tome_flux', help: 'Its key in the game\'s own list of claims.' }, ...redeemFields()],
        done: shownOnce, then: () => list.again(),
      })) : null);
}

// ----- blocked addresses -------------------------------------------------------------------

const LASTS = [['60', 'An hour'], ['1440', 'A day'], ['10080', 'A week'], ['43200', '30 days'], ['always', 'Until I lift it']];

const denyFields = () => [
  { name: 'reason', label: 'Why', recall: 'reason', options: WHY, max: REASON_MAX, help: 'Only admins see this.' },
  { name: 'lasts', type: 'select', label: 'For how long', options: LASTS, value: 'always' },
];

const denied = ({ lasts, ...values }) => (lasts === 'always' ? values : { ...values, minutes: Number(lasts) });

function blocked(result) {
  const which = result.bans.length > 3 ? plural(result.bans.length, 'address', 'addresses') : result.bans.map((b) => b.network).join(', ');
  return `Blocked ${which}. ${result.ended ? `${plural(result.ended, 'player')} left the game.` : 'Nobody was in from there.'}`;
}

function blockTable(bans, all) {
  const columns = [
    { title: 'Address', main: true, whole: true, value: (b) => b.network },
    { title: 'Player', value: (b) => (b.account ? playerLink(b.account) : null) },
    { title: 'Why', value: (b) => b.reason },
    { title: 'Blocked', value: (b) => when(b.created_at) },
    { title: 'Ends', value: (b) => when(b.ends_at, 'when you lift it') },
  ];
  if (all) columns.push({ title: 'State', value: (b) => (b.in_force ? tag('blocked', 'bad') : b.lifted_at ? el('span', {}, 'lifted ', when(b.lifted_at)) : 'ended') });
  return table({
    rows: [...bans].reverse(), columns, filter: true,
    none: all ? 'No address was ever blocked.' : 'No address is blocked. Blocked ones show up here with a button to lift the block.',
    buttons: (b) => (b.in_force ? quick({
      title: 'Lift', method: 'access.undeny', fixed: { id: b.id }, done: () => `${b.network} can connect again.`, then: refresh,
    }) : null),
  });
}

function blocks() {
  let all = false;
  const list = live(() => read('access.denied', { all }), (bans) => blockTable(bans, all));
  const button = el('button', { type: 'button', class: 'quiet', onclick: () => {
    all = !all;
    button.textContent = all ? 'Show only those that hold' : 'Show lifted and ended ones too';
    list.again();
  } }, 'Show lifted and ended ones too');
  const until = (params) => (params.minutes ? `for ${duration(params.minutes * 60)}` : 'until you lift it');
  return frame('blocks', 'Internet addresses that nobody can play or sign up from.',
    section({ title: 'Blocked addresses', actions: [button] }, list.node),
    can('access.deny') ? section({ title: 'Block an address', text: 'To keep one player out, ban them as well: their address can change, and others in the same house share it.' }, actions(
      {
        title: 'Block an address', text: 'One address, or a whole network of them.', method: 'access.deny', submit: 'Block',
        fields: [{ name: 'network', label: 'Address', placeholder: '192.0.2.7 or 192.0.2.0/24', help: 'With /24 or the like at the end it is a network.' }, ...denyFields()],
        build: denied,
        confirm: (params) => ({ title: `Block ${params.network}?`, text: `Players who are in from there leave at once, and nobody can connect from there ${until(params)}.`, button: 'Block' }),
        done: blocked, then: refresh,
      },
      {
        title: 'Block a player\'s addresses', text: 'Every address they logged in from that the server still remembers.', method: 'access.deny', submit: 'Block',
        fields: [{ name: 'account', type: 'account', label: 'Player' }, ...denyFields()],
        build: denied,
        confirm: (params) => ({ title: 'Block every address this player used?', text: `They leave at once if they are in, and so does anyone else at those addresses. Nobody can connect from there ${until(params)}.`, button: 'Block' }),
        done: blocked, then: refresh,
      })) : null);
}

// ----- logins ------------------------------------------------------------------------------

function loginTable({ rows, who }) {
  return table({
    rows, filter: true, none: 'Nobody is logged in. Each login shows up here until it ends.',
    columns: [
      { title: 'Player', main: true, value: (t) => playerLink(who(t.account)) },
      { title: 'State', value: (t) => (who(t.account).session ? tag('in', 'in') : 'out') },
      { title: 'Address', whole: true, value: (t) => t.address || 'any address' },
      { title: 'Logged in', value: (t) => el('span', {}, when(t.issued_at), t.first_used_at ? null : ', not used yet') },
      { title: 'Ends', value: (t) => when(t.expires_at) },
    ],
    buttons: (t) => {
      const name = nameOf(who(t.account));
      return quick({
        title: 'Sign out', method: 'auth.revoke', fixed: { account: t.account },
        confirm: { title: `Sign ${name} out?`, text: 'All their logins end, in the game and on the account web page, and they leave the game if they are in. They can log in again with their password.', button: 'Sign out', danger: false },
        done: () => `Signed ${name} out.`, then: refresh,
      });
    },
  });
}

function logins() {
  return frame('logins', 'A login lets a player\'s game connect without asking for the password again, until it ends.',
    section({ title: 'Logins that hold now' }, load(async () => ({ rows: await read('auth.sessions', {}), who: await names() }), loginTable)),
    can('account.allow') ? section({ title: 'Players from Glyph' }, actions({
      title: 'Let in a Glyph account', text: 'Lets in a player by their account number at Glyph, the official launcher.', method: 'account.allow', submit: 'Let in',
      fields: [
        { name: 'glyph_account_id', label: 'Glyph account number', help: 'It is private, so this page never shows it again.' },
        { name: 'display_name', label: 'Name', optional: true, max: NAME_MAX, help: 'What these lists call them.' },
      ],
      done: (r) => `${nameOf(r)} can log in now.`, then: refresh,
    })) : null);
}

export const routes = { access, 'access/codes': codes, 'access/blocks': blocks, 'access/logins': logins };

export const places = [
  { title: 'Who can sign up', words: 'signup sign-ups register registration open invite only close new players approval approve account web page', href: '#/access', method: 'auth.signup' },
  { title: 'Mail server for sign-up codes', words: 'email smtp verification code turnstile cloudflare captcha human check setup', href: '#/access', method: 'mail.set' },
  { title: 'Notice on the account page', words: 'banner warning message login sign up test phase wipe', href: '#/access', method: 'server.notice' },
  { title: 'Banner in the launcher', words: 'picture image launcher news', href: '#/access', method: 'server.banner' },
  { title: 'Let in a waiting player', words: 'approve pending allow queue sign-up', href: '#/access', method: 'account.allow_pending' },
  { title: 'Make an invite', words: 'invite code new player sign up friend referral', href: '#/access/codes', method: 'invite.create' },
  { title: 'Make a redeem code', words: 'gift code promo coupon claim items', href: '#/access/codes', method: 'redeem.create' },
  { title: 'Codes and revoking them', words: 'invite list setup reset redeem revoke cancel', href: '#/access/codes', method: 'invite.list' },
  { title: 'Block an address', words: 'ip ban network deny range firewall', href: '#/access/blocks', method: 'access.deny' },
  { title: 'Lift an address block', words: 'ip unban undeny blocked addresses', href: '#/access/blocks', method: 'access.undeny' },
  { title: 'Sign a player out', words: 'logout log out revoke tickets sessions logins', href: '#/access/logins', method: 'auth.revoke' },
  { title: 'Let in a Glyph account', words: 'allow list whitelist add account', href: '#/access/logins', method: 'account.allow' },
];
