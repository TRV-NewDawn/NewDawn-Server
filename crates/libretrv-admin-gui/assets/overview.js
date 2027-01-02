// The first page: who is in and where, what waits for the admin, and what was done lately.
import {
  can, columns, duration, el, empty, form, link, load, me, nameOf, page, people, plate, plural, quick, read, refresh, section, when, words, worlds,
} from './ui.js';
import { endingSpec, lockSpecs, reloadSpec } from './controls.js';
import { ask, canGive, openGive } from './give.js';

const KINDS = {
  hub: 'Meeting place', run: 'Made for one run or match', tower_lobby: 'Shadow Tower lobby', club: 'Club world', sky_realm: 'Sky Realm',
  geode_hub: 'Geode hub', tutorial: 'Where new players begin', geode_cave: 'Geode cave',
};

export function kindOf(world) {
  if (world.kind === 'adventure') return Number.isInteger(world.tier) ? `Adventure, tier ${world.tier}` : 'Adventure';
  return KINDS[world.kind] || words(world.kind);
}

// Each world with players in it as a room, the hub always; those out along the foot.
function board([all, rooms]) {
  const byName = new Map(rooms.map((w) => [w.name, { world: w, inside: [] }]));
  const between = [];
  for (const p of all.filter((x) => x.session)) {
    const room = byName.get(p.session.world);
    if (room) room.inside.push(p); else between.push(p);
  }
  // An empty hub keeps its place only while no other hub has players.
  const hubs = [...byName.values()].filter((r) => r.world.kind === 'hub');
  const main = hubs.find((r) => r.inside.length) || hubs[0];
  const shown = [...byName.values()].filter((r) => r.inside.length || r === main)
    .sort((a, b) => (b.world.kind === 'hub') - (a.world.kind === 'hub') || b.inside.length - a.inside.length);
  const here = (p) => plate(p, { detail: duration((Date.now() - new Date(p.session.connected_since)) / 1000) });
  const out = all.filter((p) => !p.session);
  return el('div', { class: 'board' },
    el('div', { class: 'rooms' }, shown.map(({ world, inside }) => el('section', { class: 'room' },
      el('h2', {}, link(`#/worlds/${world.id}`, world.name)), el('p', {}, kindOf(world)),
      inside.length ? inside.map(here) : el('p', { class: 'peg' }, 'No one here'))),
    between.length ? el('section', { class: 'room' }, el('h2', {}, 'On the way'), el('p', {}, 'Logging in or changing worlds'), between.map(here)) : null),
    out.length ? el('div', { class: 'outside' }, el('span', {}, 'Out'), out.slice(0, 12).map((p) => link(`#/players/${p.id}`, nameOf(p))),
      out.length > 12 ? link('#/players', `and ${out.length - 12} more`) : null) : null);
}

async function waiting() {
  const [state, pending, reports, appeals, wanted, money, access, watch, asked, bugs] = await Promise.all([
    read('server.state').catch(() => null),
    can('account.pending') ? read('account.pending') : [],
    can('reports.list') ? read('reports.list', { all: false }) : [],
    can('appeals.list') ? read('appeals.list', { all: false }) : [],
    can('api.requests') ? read('api.requests', { all: false }).catch(() => []) : [],
    can('economy.watch') ? read('economy.watch', { days: 2 }).catch(() => null) : null,
    can('auth.status') ? read('auth.status').catch(() => null) : null,
    can('watch.list') ? read('watch.list', { days: 7, all: false }).catch(() => null) : null,
    can('approvals.list') ? read('approvals.list') : [],
    can('bugs.list') ? read('bugs.list', { all: false }) : [],
  ]);
  const rows = [];
  if (state && state.shutdown) {
    rows.push(['bad', `The server ${state.shutdown.restart ? 'restarts' : 'stops'} in ${duration(state.shutdown.seconds_left)}`, quick({ title: 'Call off the shutdown', label: 'Call it off', method: 'server.shutdown', fixed: { cancel: true }, confirm: () => null, done: () => 'The shutdown is off.', then: refresh })]);
  }
  if (state && state.backup_failure) rows.push(['bad', `The last backup failed: ${state.backup_failure}`, link('#/server/backups', 'Look')]);
  if (state && state.locked) rows.push(['wait', 'Logins are locked, only staff can come in', quick({ title: 'Open logins', method: 'server.lock', fixed: { on: false }, done: () => 'Logins are open.', then: refresh })]);
  const mine = asked.filter((one) => me && one.asked_by === me.id).length;
  if (asked.length > mine) rows.push(['wait', `${plural(asked.length - mine, 'action')} of another admin waiting for you to agree`, link('#/server/admins', 'Look')]);
  if (mine) rows.push(['', `${plural(mine, 'action')} of yours waiting for another admin`, link('#/server/admins', 'Look')]);
  if (pending.length) rows.push(['wait', `${plural(pending.length, 'player')} waiting to be let in`, link('#/access', 'Review')]);
  if (access && access.mode !== 'glyph' && access.signup === 'open') {
    if (!access.setup.mail_proven) rows.push(['bad', 'Nobody can sign up: the mail server is not tested', link('#/access', 'Set it up')]);
    else if (access.setup.full) rows.push(['wait', 'New players have to wait, as many sign-up codes as allowed were sent', link('#/access', 'Look')]);
  }
  if (appeals.length) rows.push(['wait', `${plural(appeals.length, 'appeal')} against a ban waiting for a reply`, link('#/players/reports', 'Read')]);
  if (reports.length) rows.push(['wait', `${plural(reports.length, 'spam report')} open`, link('#/players/reports', 'Read')]);
  if (bugs.length) rows.push(['wait', `${plural(bugs.length, 'bug report')} open`, link('#/players/bugs', 'Read')]);
  if (wanted.length) rows.push(['wait', `${plural(wanted.length, 'request')} for an app waiting for an answer`, link('#/access/apps', 'Look')]);
  if (money && money.jumps.length) rows.push(['wait', 'Far more money than usual moved today or yesterday', link('#/server/money', 'Look')]);
  const odd = watch ? watch.accounts.filter((w) => !w.banned && (w.beside_banned.length || w.signals.some((s) => s.strength === 'strong' || s.strength === 'medium'))) : [];
  if (odd.length) rows.push(['wait', `${plural(odd.length, 'player')} to look at, for what the server saw them do`, link('#/players/watch', 'Look')]);
  return { rows, motd: state && state.motd };
}

function needs({ rows, motd }) {
  return [
    rows.length ? el('ul', { class: 'rows' }, rows.map(([tone, text, act]) => el('li', { class: tone }, el('span', {}, text), act))) : empty('Nothing is waiting for you.'),
    motd ? el('p', { class: 'aside' }, 'Message of the day: ', el('q', {}, motd), ' ', can('server.motd') ? link('#/server', 'Change it') : null) : null,
  ];
}

// What the audit log calls an action, as a person says it; '@' stands for whom or what it was
// done to.
const DONE = {
  'admins.add': 'Added an admin', 'admins.set': 'Changed an admin', 'admins.remove': 'Removed an admin', 'admins.second': 'Switched whether a second admin has to agree', 'approvals.ask': 'Asked for a second admin', 'approvals.agree': 'Agreed to an action', 'approvals.refuse': 'Called off an action',
  'account.allow': 'Let @ in', 'account.ban': 'Banned @', 'account.delete_asked': '@ asked to delete the account', 'account.kept': '@ kept the account after all', 'account.collections': 'Switched all collections for @', 'account.delete': 'Deleted @',
  'account.deny': 'Took @ off the allow list', 'account.export': 'Exported the data of @', 'account.mute': 'Muted @', 'account.name': '@ chose a name', 'account.name_style_set': 'Changed how the name of @ looks',
  'account.note': 'Wrote a note on @', 'account.privilege': 'Changed the rank of @', 'account.reclaim_name': 'Freed the unused name of @', 'account.rename': 'Renamed @',
  'account.setup_code': 'Made a password code for @', 'account.reset_profile': 'Reset the profile of @', 'account.restore': 'Restored a snapshot of @', 'account.trade_block': 'Blocked @ from trading',
  'account.trade_unblock': 'Let @ trade again', 'account.unban': 'Lifted the ban of @', 'account.unmute': 'Lifted the mute of @', 'access.deny': 'Blocked an address',
  'access.undeny': 'Unblocked an address', 'auth.password': '@ set a new password', 'auth.approve': 'Let @ in', 'auth.revoke': 'Signed @ out', 'auth.ticket': 'Made a test ticket for @', 'auth.setup': '@ set up a login', 'auth.signup': '@ signed up',
  'auth.signup_mode': 'Changed who can sign up', 'auth.signup_web': 'Switched sign-up on the web page', 'auth.email': '@ set an email address', 'auth.two_factor': 'Switched 2FA', 'auth.two_factor_set': '@ turned on 2FA', 'auth.recovery_codes': '@ got new recovery codes', 'auth.trust': '@ changed which browsers skip the 2FA code', 'auth.passkey': '@ changed their passkeys', 'account.two_factor_off': 'Turned off the 2FA of @',
  'mail.set': 'Changed the mail server', 'mail.test': 'Sent a test mail', 'mail.confirm': 'Tested the mail server', 'mail.write': 'Mailed @', 'mail.send': 'Mailed news to the players who agreed', 'mail.stop': 'Stopped a mailing', 'captcha.set': 'Changed the human check for sign-ups', 'api.set': 'Switched the API', 'feature.set': 'Switched a feature', 'schedule.save': 'Planned a task', 'schedule.pause': 'Paused a planned task', 'schedule.resume': 'Let a planned task go on', 'schedule.delete': 'Deleted a planned task', 'webhook.add': 'Added a webhook', 'webhook.edit': 'Changed a webhook', 'webhook.secret': 'Gave a webhook a new secret', 'webhook.on': 'Turned a webhook on', 'webhook.off': 'Turned a webhook off', 'webhook.gave_up': 'Turned a webhook off that kept failing', 'webhook.delete': 'Deleted a webhook', 'api.app_add': 'Registered an app', 'api.app_edit': 'Changed an app', 'api.app_switch': 'Switched an app', 'api.app_limit': 'Changed the limit of an app', 'api.app_secret': 'Gave an app a new secret',
  'api.app_remove': 'Removed an app', 'api.request_answer': 'Answered the request of @ for an app', 'api.app_verify': 'Changed whether an app is verified', 'api.openid_key': 'Made a new key for sign-ins on other websites', 'api.allow': '@ allowed an app', 'api.withdraw': '@ withdrew an app', 'claims.grant': 'Sent @ a gift', 'claims.grant_all': 'Sent everyone a gift', 'club.create': 'Club @ was founded',
  'club.chest_remove': 'Took an item from a chest of club @', 'club.disband': 'Club @ was disbanded', 'club.purge': 'Purged club @', 'club.restore': 'Restored club @', 'collection.grant': 'Gave @ collectables', 'collection.remove': 'Took collectables from @',
  'import.arm': 'Held @ for an import', 'import.apply': 'Brought over the official profile of @', 'import.apply_first': 'Brought over the official profile of @', 'import.cancel': 'Called off the import of @',
  'import.skip': 'Let @ in without an import', 'import.stage': 'Read the official profile of @',
  'adventures.grant': 'Gave @ an adventure', 'adventures.complete': 'Completed an adventure of @', 'badges.grant': 'Changed the badges of @', 'boards.clear': 'Cleared a leaderboard',
  'challenge.start': 'Started a challenge', 'challenge.stop': 'Stopped the challenge', 'cornerstone.import': 'Loaded a cornerstone for @', 'cornerstone.pocket': 'Moved the other cornerstones of @', 'crafting.skill': 'Set the crafting skill of @', 'daily.set': 'Set the Star Bar of @',
  'garden.age': 'Aged the garden of @', 'goldenthread.set': 'Moved the story of @', 'goldenthread.reset': 'Reset the story of @', 'inventory.clear': 'Emptied the bags of @', 'market.cancel': 'Took down a listing of @',
  'metrics.set': 'Set a counter of @', 'mob.despawn': 'Removed creatures', 'mob.kill': 'Killed creatures', 'mob.titan': 'Brought a Titan to @', 'player.command': 'Ran a chat command as @', 'progression.set': 'Set the Star Chart of @',
  'puppet.add': 'Added a puppet', 'puppet.remove': 'Removed a puppet', 'puppet.act': 'Moved a puppet', 'pvp.open': 'Opened a PvP match', 'rested.set': 'Set the rested time of @', 'subclass.set': 'Set the subclass of @', 'tome.set': 'Charged a tome of @',
  'tower.run': 'Sent @ on a test run', 'world.assign': 'Chose where @ starts', 'world.dungeon_place': 'Placed a dungeon in @', 'world.place_objects': 'Placed objects in @', 'world.remove_objects': 'Removed objects from @',
  'goals.save': 'Set a community goal', 'goals.delete': 'Deleted a community goal', 'goals.gift': '@ got the gift of a community goal', 'showcase.open': 'Opened a round of the showcase', 'showcase.close': 'Closed a round of the showcase', 'showcase.decide': 'Decided on a build of @',
  'gear.grant': 'Gave @ gear', 'gem.grant': 'Gave @ a gem', 'inventory.grant': 'Gave @ an item', 'inventory.remove': 'Took an item from @', 'invite.create': 'Made an invite code', 'invite.link': '@ made an invite link', 'invite.reward': '@ got the reward for a friend', 'invite.reward_set': 'Changed the reward for invited friends',
  'invite.revoke': 'Revoked a code', 'level.set': 'Set a class level of @', 'mastery.grant': 'Gave @ mastery', 'mastery.set': 'Set the mastery of @', 'mob.spawn': 'Spawned creatures beside @',
  'redeem.create': 'Made a redeem code', 'redeem.use': '@ redeemed a code', 'reports.resolve': 'Closed a spam report', 'bugs.set': 'Answered a bug report', 'bugs.delete': 'Deleted a bug report', 'appeals.answer': 'Replied to the appeal of @', 'watch.review': 'Reviewed what was seen of @', 'server.backup': 'Backed up the server', 'backups.open': 'Downloaded a backup', 'server.lock': 'Switched the login lock',
  'server.motd': 'Changed the message of the day', 'server.welcome': 'Changed the welcome screen', 'server.notice': 'Changed the notice on the account page', 'site.page_set': 'Changed the rules, privacy or terms page', 'site.theme': 'Changed the theme', 'site.discord_app': 'Changed the Discord status of the launcher', 'site.launcher_colours': 'Changed the launcher\'s colours', 'network.set': 'Changed how the server list shows the server', 'site.next_build': 'Changed the build that players download ahead', 'site.chat_links': 'Changed the sites that links in chat can go to', 'mods.ban': 'Banned a mod', 'mods.allow': 'Allowed a banned mod again', 'news.save': 'Wrote news for the website', 'news.delete': 'Deleted news from the website', 'updates.save': 'Wrote in the update log', 'updates.delete': 'Deleted from the update log', 'bench.set': 'Ran a load test', 'bench.stop': 'Stopped the load test', 'server.banner': 'Changed the launcher\'s banner', 'server.reload': 'Reloaded the settings', 'data.save': 'Changed the data file @', 'data.restore': 'Took back changes to the data file @', 'server.say': 'Said something in chat', 'server.shutdown': 'Set or called off a shutdown', 'session.kick': 'Kicked @',
  'store.grant': 'Gave @ a store product', 'titles.grant': 'Changed the titles of @', 'wallet.grant': 'Changed the wallet of @', 'world.create': 'Made the world @', 'world.delete': 'Removed the world @',
  'world.protect': 'Protected an area of @', 'world.unprotect': 'Unprotected an area of @', 'world.pvp': 'Switched PvP in @', 'world.protection': 'Switched protection in @', 'world.regenerate': 'Made the ground of @ anew',
  'world.reset': 'Discarded the block edits of @', 'world.import': 'Put a recorded world in place of @', 'world.tp': 'Moved @ to another place', 'xp.grant': 'Gave @ experience',
};

// The audit log's newest entries first, each with the name its target has now.
export async function auditEntries(params) {
  const [entries, all, rooms, clubs] = await Promise.all([read('audit.tail', params), people().catch(() => []), can('world.list') ? worlds().catch(() => []) : [], can('club.list') ? read('club.list').catch(() => []) : []]);
  const names = new Map([...all.map((p) => [`account:${p.id}`, p]), ...rooms.map((w) => [`world:${w.id}`, w]), ...clubs.map((c) => [`club:${c.id}`, c])]);
  return entries.reverse().map((entry) => ({ ...entry, named: names.get(entry.target) }));
}

export function auditText({ action, target, named, note }) {
  const [kind, id] = String(target || '').split(':');
  const who = kind === 'account' ? link(`#/players/${id}`, named ? nameOf(named) : `account ${id}`)
    : kind === 'world' ? (named ? link(`#/worlds/${id}`, named.name) : `world ${id}`)
      : kind === 'club' ? (named ? link(`#/clubs/${id}`, named.name) : `number ${id}`) : id || kind || 'someone';
  const failed = action === 'server.backup' && String(note || '').startsWith('failed');
  const said = failed ? 'Could not back up the server' : DONE[action];
  if (!said) return el('span', {}, words(action), id ? [', ', who] : null);
  const [before, after] = said.split('@');
  return el('span', {}, before, after === undefined ? null : [who, after]);
}

export function lately(entries) {
  if (!entries.length) return empty('Nothing has been done yet.');
  return el('ul', { class: 'rows' }, entries.map((entry) => el('li', {}, el('span', {}, auditText(entry), entry.actor_name ? `, by ${entry.actor_name}` : null), when(entry.ts))));
}

// `open`: with the chat line's form open.
function overview({ open = false } = {}) {
  const title = el('span', {}, 'Who is in');
  const get = async () => {
    const both = await Promise.all([people(), worlds()]);
    const count = both[0].filter((p) => p.session).length;
    title.textContent = count === 0 ? 'Nobody is in' : count === 1 ? '1 player is in' : `${count} players are in`;
    return both;
  };
  const say = form({
    title: 'Say in chat', method: 'server.say', submit: 'Say it',
    fields: [{ name: 'text', type: 'long', label: 'Line', placeholder: 'Everyone in reads it at once' }, { name: 'world', type: 'world', optional: true, placeholder: 'Everywhere', label: 'Where' }],
    done: () => 'Said.', then: refresh,
  });
  const line = say && el('div', { hidden: !open }, section({ title: 'Say in chat', text: 'Puts a line in the chat of everyone who is in, or of one world.' }, say));
  const type = () => line.querySelector('textarea').focus();
  const speak = say && el('button', { type: 'button', class: 'main', 'aria-expanded': String(open), onclick: () => {
    line.hidden = !line.hidden;
    speak.setAttribute('aria-expanded', String(!line.hidden));
    if (!line.hidden) type();
  } }, 'Say in chat');
  if (line && open) setTimeout(type);
  const view = page({
    title: 'Overview', lead: el('span', { class: 'kept-current', role: 'status' }, 'Refreshes by itself.'),
    actions: [el('button', { type: 'button', class: 'quiet', onclick: refresh }, 'Refresh'), canGive() ? el('button', { type: 'button', class: 'quiet', onclick: () => openGive() }, 'Give') : null, speak],
  }, line,
  load(get, (both) => el('div', { class: 'page' }, board(both), can('server.lock') ? section({ title: 'Controls' }, load(() => read('server.state'), controls, { lines: 1 })) : null, columns(
    section({ title: 'Needs you' }, load(waiting, needs)),
    can('audit.tail') ? section({ title: 'Lately', actions: [link('#/server/audit', 'All of it')] }, load(() => auditEntries({ n: 7 }), lately)) : null)), { lines: 6 }));
  view.querySelector('h1').replaceChildren(title);
  return view;
}

// The everyday switches of the server, each at once or after one question.
function controls(state) {
  const open = (label, spec) => (can(spec.method) ? el('button', { type: 'button', class: 'quiet', onclick: () => ask({ then: refresh, ...spec }) }, label) : null);
  const [lock] = lockSpecs(state);
  const buttons = [
    quick({ ...lock, confirm: state.locked ? undefined : { title: 'Lock logins?', text: lock.text, button: 'Lock', danger: false } }),
    quick({ title: 'Back up now', method: 'server.backup', done: () => 'Backed up.', then: refresh }),
    open('Reload settings', reloadSpec()),
    open('Restart', endingSpec(true)),
    can('challenge.start') ? link('#/worlds/events', 'Start a challenge') : null,
    can('server.motd') ? link('#/server', 'All controls') : null,
  ].filter(Boolean);
  return el('div', { class: 'controls' }, buttons);
}

export const routes = { '': overview, say: () => overview({ open: true }) };

export const places = [
  { title: 'Say in chat', words: 'announce broadcast message', href: '#/say', method: 'server.say' },
];
