// Who gets in: sign-ups and the players waiting, codes, blocked addresses and the logins that hold.
import {
  WHY,
  META, action, actions, activity, can, duration, el, empty, facts, field, form, link, load, nameOf, notice, number, page, people, playerLink, plural, quick, read, refresh, secret, section, table, tag, when, words,
} from './ui.js';
import { launcherColours } from './network.js';
import { bannedMods, discordApp, linksInChat, news, nextBuild, pagePlaces, sitePages, updates } from './pages.js';
import { openSetup, ready } from './setup.js';
import { mailPart } from './mail.js';

// libretrv-admin's bounds that META.limits leaves out.
const CODE_USES_MAX = 1000;
const CODE_DAYS_MAX = 365;
const NOTE_MAX = 64;
const REASON_MAX = 200;
const REPLY_MAX = 300;
const NAME_MAX = 64;
const STACKS_MAX = 10;

const TABS = [
  ['', 'Sign-ups', 'auth.status'],
  ['codes', 'Codes', 'invite.list'],
  ['blocks', 'Blocked addresses', 'access.denied'],
  ['logins', 'Logins', 'auth.sessions'],
  ['apps', 'Apps', 'api.status'],
  ['mail', 'Mail', 'mail.mailings'],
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
    status.mode === 'glyph' || !can('auth.two_factor') ? null : twoFactor(status),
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

// The switch of the second step, which each player sets up on the account web page.
function twoFactor({ two_factor: on, two_factor_accounts: count }) {
  return el('div', { class: 'described-part web-setup' },
    el('h3', {}, 'Two-factor sign-in (2FA)'),
    el('p', {}, 'Each player can choose to type a code after the password, from an authenticator app or from their mail.'),
    facts([['2FA', on ? 'on' : 'off'], ['Players who set it up', number(count)]]),
    el('div', {}, quick({
      title: on ? 'Turn it off' : 'Let players use it', method: 'auth.two_factor', fixed: { on: !on },
      confirm: on && count ? { title: 'Turn off 2FA?', text: `${plural(count, 'player')} will sign in with the password alone until you turn it on again.`, button: 'Turn it off' } : undefined,
      done: (now) => (now.two_factor ? 'Players can set up 2FA on their account page now.' : '2FA is off.'), then: refresh,
    })));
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

const THEMES = [
  ['winter', 'Winter'], ['spring', 'Spring'], ['summer', 'Summer'], ['autumn', 'Autumn'], ['renewus', 'Renewus'],
  ['lunar', 'Lunar New Year'], ['hearts', 'Heckbugs In Love'], ['qubeslick', 'St. Qubeslick'], ['bunfest', 'Bunfest'],
  ['splendid', 'Splendid Summer'], ['sunfest', 'Sunfest'], ['shadowseve', "Shadow's Eve"], ['turkeytopia', 'Turkeytopia'], ['snowfest', 'Snowfest'],
];

function siteTheme({ theme }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the theme', method: 'site.theme', submit: 'Save',
      fields: [{ name: 'theme', type: 'select', label: 'Theme', options: THEMES, value: theme || undefined, optional: true, placeholder: 'Follow the event or the season' }],
      done: (now) => (now.theme ? 'The theme is set.' : 'The theme follows the event or the season.'), then: refresh,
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
    return el('div', { class: 'page' }, first ? queue : null, settings(), first ? null : queue, now(),
      can('signups.numbers') ? section({ title: 'Sign-ups by week' }, load(() => read('signups.numbers'), numbers, { lines: 5 })) : null);
  }));
}

function settings() {
  return [
    section({ title: 'Who can sign up' }, load(() => read('auth.status'), signup, { lines: 5 })),
    can('server.notice') && can('server.state') ? section({ title: 'Notice for everyone who signs in or signs up', text: 'It stands at the top of the account web page before the forms, and in the launcher.' }, load(() => read('server.state'), siteNotice)) : null,
    can('server.banner') && can('server.state') ? section({ title: 'Banner in the launcher', text: 'The picture at the top of the launcher.' }, load(() => read('server.state'), banner)) : null,
    can('site.theme') && can('server.state') ? section({ title: 'Theme', text: 'The colours of the account web page and the launcher. Each player can choose another one.' }, load(() => read('server.state'), siteTheme)) : null,
    news(),
    updates(),
    bannedMods(),
    launcherColours(),
    discordApp(),
    nextBuild(),
    linksInChat(),
    sitePages(),
  ];
}

function numbers({ counted_since: since, weeks }) {
  return [
    table({
      rows: weeks, none: 'Nothing yet.',
      columns: [
        { title: 'Week from', main: true, value: (w) => new Date(`${w.from}T12:00:00Z`).toLocaleDateString(undefined, { day: 'numeric', month: 'long', timeZone: 'UTC' }), raw: (w) => w.from },
        { title: 'Asked for a code', end: true, value: (w) => number(w.started) },
        { title: 'Typed it', end: true, value: (w) => number(w.proven) },
        { title: 'New logins', end: true, value: (w) => number(w.joined) },
        { title: 'Came into the game', end: true, value: (w) => number(w.played) },
        { title: 'Played a week later', end: true, value: (w) => (w.stayed === null ? 'too early' : number(w.stayed)), raw: (w) => w.stayed },
      ],
    }),
    el('p', { class: 'hint' }, `${since ? `Codes are counted since ${since}.` : 'No code was mailed since they are counted.'} New logins count those made in the game too.`),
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
  ['SpecialCampaignItem', 'Special campaign item'], ['GiftFromTrove', 'Gift from New Dawn'], ['GiftFromOperationsTeam', 'Gift from the operations team'],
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
  const reward = can('invite.reward') ? live(() => read('invite.reward'), (status) => inviteReward(status, () => reward.again())) : null;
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
    can('redeem.create') ? section({ title: 'Make a redeem code', text: 'A code that players type in the game\'s chat or on the account page to get a gift.' }, actions(
      itemCode(() => list.again()),
      {
        title: 'For a ready-made gift', text: 'A code for one of the gifts that the game itself defines.', method: 'redeem.create', submit: 'Make the code',
        fields: [{ name: 'template', label: 'Gift', names: 'gift', placeholder: 'tome_flux', help: 'Its key in the game\'s own list of claims.' }, ...redeemFields()],
        done: shownOnce, then: () => list.again(),
      })) : null,
    can('invite.reward') ? section({ title: 'Reward for invited friends', text: 'What a player gets for each friend who signs up with their link and plays. Friends who share an address bring nothing.' }, reward.node) : null);
}

// ----- the reward for friends --------------------------------------------------------------

const rewardFields = (now) => [
  { name: 'minutes', type: 'int', label: 'Minutes the friend plays first', value: now?.minutes || 300, min: 10, max: 60000 },
  { name: 'mastery', type: 'int', label: 'Mastery rank the friend reaches first', value: now?.mastery || 0, min: 0, max: 1000, help: '0 for none.' },
  { name: 'most', type: 'int', label: 'Most rewards for one player', value: now?.most || 10, min: 1, max: 1000 },
];

function inviteReward({ reward: now, open, paid, shared }, then) {
  const gift = stacks();
  const set = { method: 'invite.reward_set', submit: 'Save', done: () => 'The reward is set.', then };
  const ofItems = action({
    ...set, title: 'Give items', text: 'Up to 10 kinds of item that you choose.',
    fields: [{ name: 'text', type: 'select', label: 'Note on the gift', options: GIFT_TEXTS, value: now?.text || 'SpecialCampaignItem' }, ...rewardFields(now)],
    build: (values) => ({ reward: { ...values, items: gift.read() } }),
  });
  if (ofItems) ofItems.querySelector('form').prepend(gift.node);
  const given = !now ? 'Nothing yet' : now.template ? now.template : now.items.map((s) => `${number(s.count)} x ${s.item}`).join(', ');
  return el('div', { class: 'described' },
    facts([
      ['Reward', given],
      ['A friend first plays', now ? `${plural(now.minutes, 'minute')}${now.mastery ? ` and reaches mastery rank ${now.mastery}` : ''}` : 'No reward is set'],
      ['Most for one player', now ? number(now.most) : 'No reward is set'],
      ['Friends still to play', number(open)],
      ['Friends rewarded', number(paid)],
      ['Friends on the same connection', number(shared)],
    ]),
    actions(ofItems, {
      ...set, title: 'Give a ready-made gift', text: 'One of the gifts that the game itself defines.',
      fields: [{ name: 'template', label: 'Gift', names: 'gift', placeholder: 'tome_flux', help: 'Its key in the game\'s own list of claims.' }, ...rewardFields(now)],
      build: (values) => ({ reward: values }),
    }),
    now ? quick({ title: 'Give nothing', method: 'invite.reward_set', fixed: { reward: null }, done: () => 'No reward is given.', then }) : null);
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

// ----- apps --------------------------------------------------------------------------------

const APP_NAME_MAX = 50;
const APP_ABOUT_MAX = 300;
const REDIRECTS_MAX = 10;
const PER_MINUTE_MAX = 6000;

function apiSwitch({ on, switched, address }, again) {
  return el('div', { class: 'described' },
    el('p', {}, tag(on ? 'on' : 'off', on ? 'in' : 'quiet'), on
      ? ' Anyone can read the server status, the leaderboards and what players see of each other. Apps can ask players for more.'
      : ' No program can read data from this server.'),
    on && address ? facts([['Address', link(address, address)]]) : null,
    switched ? null : el('p', { class: 'hint' }, 'As trvd.yaml says (api.enabled). A switch here is kept over it.'),
    el('div', {}, quick({
      title: on ? 'Turn the API off' : 'Turn the API on', method: 'api.set', fixed: { on: !on }, kind: on ? 'quiet' : 'main',
      confirm: on ? { title: 'Turn the API off?', text: 'Every app stops reading at once. What players allowed is kept for when you turn it on again.', button: 'Turn off', danger: false } : undefined,
      done: () => (on ? 'The API is off.' : 'The API is on.'), then: again,
    })));
}

function partTable({ parts }, again) {
  return table({
    rows: parts, none: 'No parts.',
    columns: [
      { title: 'Part', main: true, value: (p) => p.name },
      { title: 'State', value: (p) => (p.on ? tag('on', 'in') : tag('off')) },
      { title: 'Who reads it', value: (p) => (p.scope ? 'Apps the player allows' : 'Anyone') },
      { title: 'What it gives', value: (p) => p.text },
    ],
    buttons: (p) => [quick({
      title: p.on ? 'Turn off' : 'Turn on', method: 'api.set', fixed: { on: !p.on, parts: [p.name] },
      done: () => `${p.name} is ${p.on ? 'off' : 'on'}.`, then: again,
    })],
  });
}

function appTable({ apps }, again, change, nameOfId) {
  return table({
    rows: apps, filter: true, none: 'No apps yet. The ones you register show up here.',
    columns: [
      { title: 'App', main: true, value: (a) => a.name },
      { title: 'State', value: (a) => el('span', {}, a.on ? tag('on', 'in') : tag('off'), a.verified ? ' verified' : null) },
      { title: 'Made by', value: (a) => (a.owner ? playerLink(nameOfId(a.owner)) : 'the admins') },
      { title: 'client_id', whole: true, value: (a) => el('code', {}, a.client_id) },
      { title: 'May ask for', value: (a) => a.scopes.join(', ') },
      { title: 'Players', value: (a) => number(a.players) },
      apps.some((a) => a.per_minute) ? { title: 'Limit', value: (a) => (a.per_minute ? `${number(a.per_minute)} a minute` : 'usual') } : null,
      apps.some((a) => a.old_secret_until) ? { title: 'Old secret works until', value: (a) => (a.old_secret_until ? when(a.old_secret_until) : 'no old one') } : null,
    ].filter(Boolean),
    buttons: (a) => [
      can('api.app_edit') ? el('button', { type: 'button', class: 'quiet', onclick: () => change(a) }, 'Change') : null,
      quick({
        title: a.on ? 'Turn off' : 'Turn on', method: 'api.app_switch', fixed: { id: a.id, on: !a.on },
        done: () => (a.on ? `${a.name} can read nothing now.` : `${a.name} can ask players again.`), then: again,
      }),
      quick({
        title: 'Remove', method: 'api.app_remove', fixed: { id: a.id },
        confirm: { title: `Remove ${a.name}?`, text: 'It can read nothing any more, and what players allowed it is forgotten.', button: 'Remove' },
        done: () => `${a.name} is removed.`, then: again,
      }),
    ],
  });
}

const KEEP = [['0', 'Not at all'], ['1', '1 hour'], ['24', '1 day'], ['72', '3 days'], ['168', '7 days']];

function appChange(a, scopes, again) {
  const old = a.old_secret_until;
  return section({ title: `Change ${a.name}` }, actions(
    { ...appForm(scopes, again, a), open: true },
    {
      title: 'Its limit', text: 'How often it may ask for one player\'s data.', method: 'api.app_limit', fixed: { id: a.id }, submit: 'Save',
      fields: [{ name: 'per_minute', type: 'int', label: 'Requests a minute', optional: true, min: 1, max: PER_MINUTE_MAX, value: a.per_minute || undefined, help: 'Leave it empty for the usual limit.' }],
      done: () => `The limit of ${a.name} is saved.`, then: again,
    },
    {
      title: a.verified ? 'Take back verified' : 'Verify', method: 'api.app_verify', fixed: { id: a.id, verified: !a.verified },
      text: a.verified ? 'Players no longer read that you know who makes it.' : 'Players read that you know who makes it, when it asks for their data.',
      done: () => (a.verified ? `${a.name} is no longer verified.` : `${a.name} is verified.`), then: again,
    },
    a.public ? null : {
      title: 'New secret', text: old ? 'Makes another secret. The one before the last still works for now.' : 'Makes another secret.', method: 'api.app_secret', fixed: { id: a.id }, submit: 'Make a new secret',
      fields: [{ name: 'keep_hours', type: 'select', label: 'The secret it has now works for', value: '0', options: KEEP, indexed: true, help: 'With a time, its players stay signed in. Without one, it and all tokens stop working at once.' }],
      confirm: ({ keep_hours: keep }) => ({
        title: `Make a new secret for ${a.name}?`, button: 'Make a new secret',
        text: keep ? 'Put the new one into the app before the time is over.' : 'The secret it has now and all its tokens stop working at once. Its players have to allow it again.',
      }),
      done: appShown, then: again,
    },
  ), can('api.app_usage') ? load(() => read('api.app_usage', { id: a.id }), appDays) : null);
}

function appDays({ days }) {
  return table({
    rows: days, caption: 'What it asked in the last 30 days', none: 'It asked nothing in the last 30 days.',
    columns: [
      { title: 'Day (UTC)', main: true, value: (d) => d.day },
      { title: 'Requests', end: true, value: (d) => number(d.requests) },
      { title: 'Errors', end: true, value: (d) => number(d.errors) },
      { title: 'Past its limit', end: true, value: (d) => number(d.limited) },
    ],
  });
}

function appShown({ app, secret: made }) {
  return el('div', { class: 'described' },
    facts([['App', app.name], ['client_id', el('code', {}, app.client_id)]]),
    made ? el('p', {}, 'client_secret') : el('p', { class: 'hint' }, 'It has no secret, as it runs on players\' devices.'),
    made ? secret(made) : null);
}

// Registers an app, or changes `now`.
function appForm(scopes, again, now) {
  return {
    ...(now
      ? { title: 'Name, addresses and scopes', text: 'What players see of it and what it may ask for.', method: 'api.app_edit', submit: 'Save', fixed: { id: now.id } }
      : { title: 'Register an app', method: 'api.app_add', submit: 'Register' }),
    fields: [
      { name: 'name', label: 'Name', max: APP_NAME_MAX, value: now?.name, help: 'Players see it.' },
      { name: 'about', label: 'What it is for', max: APP_ABOUT_MAX, value: now?.about, help: 'One sentence. Players see it.' },
      { name: 'homepage', label: 'Its page', optional: true, max: ADDRESS_MAX, value: now?.homepage, placeholder: 'app.example.org, with https in front' },
      { name: 'redirects', type: 'long', value: now?.redirects.join('\n'), label: 'Where players go back to', max: 5000, placeholder: 'app.example.org/callback, with https in front', help: `The app's redirect_uri, to the letter. Up to ${REDIRECTS_MAX}, one a line.` },
      ...scopes.map((scope) => ({ name: `see_${scope.name}`, type: 'bool', label: `May ask for ${scope.name}`, help: `Players read: ${scope.text}`, optional: true, value: now?.scopes.includes(scope.name) })),
      now ? null : { name: 'public', type: 'bool', label: 'It runs on players\' devices or in their browsers, so it can keep no secret', optional: true },
    ],
    build: ({ name, about, homepage, redirects, public: open, ...ticked }) => {
      const unseen = (now?.scopes || []).filter((held) => !scopes.some((scope) => scope.name === held));
      const asked = [...unseen, ...scopes.map((scope) => scope.name).filter((scope) => ticked[`see_${scope}`])];
      if (!asked.length) throw new Error('Tick at least one thing it may ask for.');
      const facts = { name, about, homepage, redirects: redirects.split(/\s+/).filter(Boolean), scopes: asked };
      return now ? { ...facts, no_homepage: !homepage } : { ...facts, public: !!open };
    },
    confirm: now ? ({ scopes: kept }) => {
      const lost = now.scopes.filter((scope) => !kept.includes(scope));
      return lost.length ? { title: `Take scopes from ${now.name}?`, text: `It can read no player's ${lost.join(', ')} any more, whoever allowed it.`, button: 'Save' } : null;
    } : undefined,
    done: now ? (a) => `${a.name} is saved.` : appShown, then: again,
  };
}

function openIdKey() {
  return {
    title: 'New key', method: 'api.openid_key', submit: 'Make a new key',
    text: 'Makes another key that signs players in. Websites take it by themselves.',
    fields: [{ name: 'drop_old', type: 'bool', label: 'Someone else has the old key, so take it off the list at once', optional: true, help: 'A website may keep its own copy of the list for a while.' }],
    build: ({ drop_old: drop }) => ({ drop_old: !!drop }),
    confirm: ({ drop_old: drop }) => (drop ? { title: 'Drop the old key?', text: 'Sign-ins that are under way fail and have to start again.', button: 'Make a new key' } : null),
    done: ({ key, old_until: until }) => facts([['New key', el('code', {}, key)], ['The old one is on the list until', until ? when(until) : 'it is off the list']]),
  };
}

function openRequest(r, nameOfId, again) {
  const owner = nameOfId(r.account.id);
  const answer = (approve, title, text, kind) => ({
    title, text, method: 'api.request_answer', fixed: { id: r.id, approve }, kind,
    fields: [{ name: 'text', label: 'What they read', optional: true, max: REPLY_MAX, help: 'On the developer page of the website. Your name is not shown.' }],
    done: () => (approve ? `${r.name} is registered.` : `${r.name} is refused.`), then: again,
  });
  return section({ title: r.name, text: r.about }, facts([
    ['Asked by', playerLink(owner)], ['When', when(r.created_at)], ['Its page', r.homepage || 'none'], ['Goes back to', r.redirects.join(', ')],
    ['Asks for', r.scopes.join(', ')], ['Keeps a secret', r.public ? 'no, it runs on players\' devices' : 'yes, which its player makes on the website'],
  ]), actions(
    answer(true, 'Approve', 'Registers it as asked. It can ask players for their data at once.'),
    answer(false, 'Refuse', 'They can ask again.', 'quiet')));
}

function doneRequests(rows, nameOfId) {
  return table({
    rows, filter: true, none: 'No request has an answer yet.',
    columns: [
      { title: 'App', main: true, value: (r) => r.name },
      { title: 'By', value: (r) => playerLink(nameOfId(r.account.id)) },
      { title: 'Asked', value: (r) => when(r.created_at) },
      { title: 'Answer', value: (r) => words(r.state) },
      { title: 'They read', value: (r) => r.reply || null },
      { title: 'Answered by', value: (r) => (r.answered_by || '').replace(/^admin /, '') || null },
    ],
  });
}

function requestList([rows, nameOfId], again) {
  const open = rows.filter((r) => r.state === 'open');
  const done = rows.filter((r) => r.state !== 'open').reverse();
  return el('div', { class: 'page' },
    open.length ? open.map((r) => openRequest(r, nameOfId, again)) : empty('No request is open. Players ask on the developer page of the website.'),
    done.length ? doneRequests(done, nameOfId) : null);
}

function apps() {
  const state = live(() => read('api.status'), (status) => apiSwitch(status, () => state.again()));
  const parts = live(() => read('api.status'), (status) => partTable(status, () => parts.again()));
  const editor = el('div');
  const list = live(() => Promise.all([read('api.status'), names()]), ([status, nameOfId]) => appTable(status, () => list.again(), (app) => {
    editor.replaceChildren(appChange(app, status.parts.filter((part) => part.scope), () => list.again()));
    editor.scrollIntoView({ block: 'nearest' });
    editor.querySelector('input')?.focus();
  }, nameOfId));
  const requests = can('api.requests') ? live(() => Promise.all([read('api.requests', { all: true }), names()]), (got) => requestList(got, () => { requests.again(); list.again(); })) : null;
  return frame('apps', 'Programs can read data from this server, and a player\'s own data once that player allows it.',
    section({ title: 'API' }, state.node),
    section({ title: 'Parts', text: 'Each part can be off alone while the API is on.' }, parts.node),
    section({ title: 'Apps', text: 'Only an app registered here can ask players for their data.' }, list.node),
    editor,
    can('api.requests') ? section({ title: 'Requests', text: 'Apps that players asked for on the website.' }, requests.node) : null,
    can('api.openid_key') ? section({ title: 'Sign-in for other websites', text: 'An app that may ask for openid lets players sign in on its website with their account here.' }, actions(openIdKey())) : null,
    can('api.app_add') ? section({ title: 'Register an app' }, load(() => read('api.status'), ({ parts: all }) => form(appForm(all.filter((part) => part.scope), () => list.again())))) : null);
}

const mail = () => frame('mail', 'News to the players who agreed to it on their account page. Write to one player from their own page.', mailPart());

export const routes = { 'access/mail': mail, access, 'access/codes': codes, 'access/blocks': blocks, 'access/logins': logins, 'access/apps': apps };

export const places = [
  { title: 'Who can sign up', words: 'signup sign-ups register registration open invite only close new players approval approve account web page', href: '#/access', method: 'auth.signup' },
  { title: 'Mail server for sign-up codes', words: 'email smtp verification code turnstile cloudflare captcha human check setup', href: '#/access', method: 'mail.set' },
  { title: 'Mail to players', words: 'news newsletter email write send mailing', href: '#/access/mail', method: 'mail.mailings' },
  { title: 'Notice on the account page', words: 'banner warning message login sign up test phase wipe', href: '#/access', method: 'server.notice' },
  { title: 'Banner in the launcher', words: 'picture image launcher news', href: '#/access', method: 'server.banner' },
  ...pagePlaces,
  { title: 'Let in a waiting player', words: 'approve pending allow queue sign-up', href: '#/access', method: 'account.allow_pending' },
  { title: 'Sign-ups by week', words: 'numbers statistics funnel new players stay retention', href: '#/access', method: 'signups.numbers' },
  { title: 'Make an invite', words: 'invite code new player sign up friend referral', href: '#/access/codes', method: 'invite.create' },
  { title: 'Reward for invited friends', words: 'invite link refer a friend referral gift', href: '#/access/codes', method: 'invite.reward' },
  { title: 'Make a redeem code', words: 'gift code promo coupon claim items', href: '#/access/codes', method: 'redeem.create' },
  { title: 'Codes and revoking them', words: 'invite list setup reset redeem revoke cancel', href: '#/access/codes', method: 'invite.list' },
  { title: 'Block an address', words: 'ip ban network deny range firewall', href: '#/access/blocks', method: 'access.deny' },
  { title: 'Lift an address block', words: 'ip unban undeny blocked addresses', href: '#/access/blocks', method: 'access.undeny' },
  { title: 'Sign a player out', words: 'logout log out revoke tickets sessions logins', href: '#/access/logins', method: 'auth.revoke' },
  { title: 'Let in a Glyph account', words: 'allow list whitelist add account', href: '#/access/logins', method: 'account.allow' },
  { title: 'Turn the API on or off', words: 'http json data leaderboards developers', href: '#/access/apps', method: 'api.set' },
  { title: 'Requests for an app', words: 'developer ask approve refuse oauth api third party', href: '#/access/apps', method: 'api.requests' },
  { title: 'Answer a request for an app', words: 'developer approve refuse', href: '#/access/apps', method: 'api.request_answer' },
  { title: 'Verify an app', words: 'developer trusted mark known maker', href: '#/access/apps', method: 'api.app_verify' },
  { title: 'Make a new key for sign-ins on other websites', words: 'openid connect oidc rotate signing jwks login', href: '#/access/apps', method: 'api.openid_key' },
  { title: 'Register an app', words: 'oauth api client id secret developer third party', href: '#/access/apps', method: 'api.app_add' },
];
