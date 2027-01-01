// The account web page's rules, privacy and terms, and what the launcher is told about mods, Discord and the next build.

import { can, el, form, load, quick, read, refresh, section, table, when } from './ui.js';

const PAGE_MAX = 15000;
const PAGES = [
  ['rules', 'Rules', 'What players may and may not do.'],
  ['privacy', 'Privacy', 'What you keep about players, for how long, and how they reach you.'],
  ['terms', 'Terms', 'On what terms they play here.'],
];

function editor(texts) {
  return el('div', { class: 'described' }, PAGES.map(([page, title, about]) => {
    const text = texts[page];
    return el('details', { class: 'more' }, el('summary', {}, `${title}: ${text ? 'shown' : 'not written yet'}`),
      form({
        title: `Save ${title.toLowerCase()}`, method: 'site.page_set', submit: 'Save', fixed: { page },
        fields: [{ name: 'text', type: 'long', label: title, value: text || undefined, max: PAGE_MAX, help: `${about} "# " starts a heading, "## " a smaller one, "- " a list item, and [words](address) is a link.` }],
        done: () => `Players can read it at /${page} now.`, then: refresh,
        extra: text ? quick({ title: 'Take it away', method: 'site.page_set', fixed: { page }, confirm: { title: `Take the ${title.toLowerCase()} page away?`, text: 'Its text is deleted.', button: 'Take it away' }, done: () => 'The page is gone.', then: refresh }) : null,
      }));
  }));
}

export function sitePages() {
  return can('site.pages') && can('site.page_set') ? section({ title: 'Rules, privacy and terms', text: 'Pages of the account web page, linked at its foot and where players sign up. A page without text is not shown.' }, load(() => read('site.pages'), editor)) : null;
}

const TITLE_MAX = 120;

function post(one) {
  const fixed = one ? { number: one.number } : {};
  return form({
    title: one ? 'Save the post' : 'Post', method: 'news.save', submit: one ? 'Save' : 'Post', fixed,
    fields: [
      { name: 'title', label: 'Title', value: one?.title, max: TITLE_MAX },
      { name: 'kind', type: 'select', label: 'Kind', value: one?.kind || 'news', options: [['news', 'News'], ['patch_notes', 'Patch notes']] },
      { name: 'text', type: 'long', label: 'Text', value: one?.text, max: PAGE_MAX, help: '"# " starts a heading, "## " a smaller one, "- " a list item, and [words](address) is a link.' },
    ],
    done: () => (one ? 'The post is changed.' : 'It is on the website now.'), then: refresh,
    extra: one && can('news.delete') ? quick({ title: 'Delete it', method: 'news.delete', fixed, confirm: { title: 'Delete this post?', text: `"${one.title}" goes from the website and the launcher.`, button: 'Delete it' }, done: () => 'The post is deleted.', then: refresh }) : null,
  });
}

function posts({ posts: all }) {
  return el('div', { class: 'described' },
    el('details', { class: 'more' }, el('summary', {}, 'Write a post'), post(null)),
    all.length ? all.map((one) => el('details', { class: 'more' }, el('summary', {}, `${one.title}, `, when(one.posted_at)), post(one))) : el('p', { class: 'hint' }, 'Nothing is posted.'));
}

export function news() {
  return can('news.list') && can('news.save') ? section({ title: 'News and patch notes', text: 'Players read them at /news on the website, in a feed reader and in the launcher.' }, load(() => read('news.list'), posts)) : null;
}

const PARTS = [['game', 'The game'], ['launcher', 'The launcher'], ['server', 'This server']];
const CHANGES_MAX = 20000;

// "# Added" starts a kind of change, and each line under it is one change.
function changesFrom(text) {
  const changes = {};
  let kind = null;
  for (const line of text.split('\n').map((one) => one.trim()).filter(Boolean)) {
    if (line.startsWith('# ')) kind = line.slice(2).trim();
    else if (kind) (changes[kind] ||= []).push(line.replace(/^- /, ''));
    else throw new Error('Start with a line such as "# Added".');
  }
  return changes;
}

const changesText = (changes) => Object.entries(changes).map(([kind, lines]) => [`# ${kind}`, ...lines].join('\n')).join('\n\n');

function update(one) {
  const fixed = one ? { of: one.of, version: one.version } : {};
  return form({
    title: one ? 'Save the update' : 'Add', method: 'updates.save', submit: one ? 'Save' : 'Add', fixed: {},
    fields: [
      one ? null : { name: 'of', type: 'select', label: 'What was updated', options: PARTS },
      one ? null : { name: 'version', label: 'Version', max: 40 },
      { name: 'title', label: 'Title', max: TITLE_MAX, optional: true, value: one?.title },
      { name: 'changes', type: 'long', label: 'Changes', max: CHANGES_MAX, value: one ? changesText(one.changes) : undefined, placeholder: '# Added\nA new dungeon\n\n# Fixed\nA door that stuck', help: 'A line such as "# Added" starts a kind of change, in your own words. Each line under it is one change.' },
    ],
    build: ({ title, changes, ...rest }) => ({ updates: [{ ...fixed, ...rest, title: title || '', changes: changesFrom(changes) }] }),
    done: () => 'Launchers show it within a minute.', then: refresh,
    extra: one && can('updates.delete') ? quick({ title: 'Delete it', method: 'updates.delete', fixed, confirm: { title: 'Delete this update?', text: `${one.version} goes from the update log in the launcher.`, button: 'Delete it' }, done: () => 'The update is deleted.', then: refresh }) : null,
  });
}

function updateLog({ updates: all }) {
  const name = (of) => PARTS.find(([part]) => part === of)[1];
  return el('div', { class: 'described' },
    el('details', { class: 'more' }, el('summary', {}, 'Add an update'), update(null)),
    all.length ? all.map((one) => el('details', { class: 'more' }, el('summary', {}, `${name(one.of)} ${one.version}, `, when(one.at)), update(one))) : el('p', { class: 'hint' }, 'The log is empty.'));
}

export function updates() {
  return can('updates.list') && can('updates.save') ? section({ title: 'Update log', text: 'The launcher shows it in a tab of its own. Updates of the launcher show from verified servers alone.' }, load(() => read('updates.list'), updateLog)) : null;
}

function banned({ mods }) {
  return el('div', { class: 'described' },
    table({
      rows: mods, none: 'No mod is banned.',
      columns: [
        { title: 'Mod', main: true, value: (m) => m.name },
        { title: 'Known by', value: (m) => [m.mod, m.path, m.sha256 && `SHA-256 ${m.sha256.slice(0, 12)}`].filter(Boolean).join(', ') },
        { title: 'Why', value: (m) => m.why || 'Not said' },
      ],
      buttons: can('mods.allow') ? (m) => quick({ title: 'Allow', method: 'mods.allow', fixed: { number: m.number }, done: () => `${m.name} is allowed again.`, then: refresh }) : undefined,
    }),
    can('mods.ban') ? el('details', { class: 'more' }, el('summary', {}, 'Ban a mod'),
      form({
        title: 'Ban a mod', method: 'mods.ban', submit: 'Ban',
        fields: [
          { name: 'name', label: 'Name', max: 60, help: 'Players read it in the launcher.' },
          { name: 'why', label: 'Why', max: 120, optional: true, help: 'Players read this too.' },
          { name: 'mod', label: 'Mods hub id', max: 255, optional: true, help: 'owner/name, as in its address on the Mods hub.' },
          { name: 'path', label: 'File it replaces', max: 255, optional: true, help: 'Bans every mod that has a file at this path in the game.' },
          { name: 'sha256', label: 'SHA-256', max: 64, optional: true, help: 'Of the whole mod file, or of one file inside it, so that a renamed or repacked mod is still caught.' },
        ],
        done: () => 'The launcher keeps it out from its next look at the server.', then: refresh,
      }),
      el('p', { class: 'hint' }, 'Fill in at least one of the last three. A mod has to fit all that you fill in.')) : null);
}

export function bannedMods() {
  return can('mods.banned') ? section({ title: 'Banned mods', text: 'The launcher turns these mods off before the game starts and tells the player why.' }, load(() => read('mods.banned'), banned)) : null;
}

function discord({ discord_app: app }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the application', method: 'site.discord_app', submit: 'Save',
      fields: [{ name: 'app', label: 'Application id', value: app || undefined, max: 20, help: '15 to 20 digits, from the Discord Developer Portal.' }],
      done: () => 'Players can turn it on in the launcher now.', then: refresh,
      extra: app ? quick({ title: 'Take it away', method: 'site.discord_app', fixed: {}, done: () => 'The launcher offers no Discord status now.', then: refresh }) : null,
    }));
}

export function discordApp() {
  return can('site.discord_app') && can('server.state') ? section({ title: 'Discord status', text: 'With this, players can choose in the launcher to show on Discord that they play here.' }, load(() => read('server.state'), discord)) : null;
}

function upcoming({ next_build: build }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the build', method: 'site.next_build', submit: 'Save',
      fields: [{ name: 'build', label: 'Build', value: build || undefined, max: 100, help: 'Its name on the file host, as trv-cdn list shows it. Add it there first.' }],
      done: () => 'Launchers download it ahead from their next look at the server.', then: refresh,
      extra: build ? quick({ title: 'Take it away', method: 'site.next_build', fixed: {}, done: () => 'Launchers download nothing ahead now.', then: refresh }) : null,
    }));
}

export function nextBuild() {
  return can('site.next_build') && can('server.state') ? section({ title: 'Next build', text: 'Launchers download this build ahead while their game is not running.' }, load(() => read('server.state'), upcoming)) : null;
}

function chatLinks({ chat_links: sites }) {
  return el('div', { class: 'described' },
    form({
      title: 'Save the sites', method: 'site.chat_links', submit: 'Save',
      fields: [{ name: 'sites', type: 'long', label: 'Sites', value: (sites || []).join('\n') || undefined, max: 2000, help: 'One on each line, like example.org for all of it or example.org/folder for a part.' }],
      done: () => 'Chat follows the new list in a few seconds.', then: refresh,
      extra: quick({ title: 'Use the usual sites', method: 'site.chat_links', fixed: {}, done: () => 'Chat follows the usual list in a few seconds.', then: refresh }),
    }));
}

export function linksInChat() {
  return can('site.chat_links') && can('server.state') ? section({ title: 'Links in chat', text: 'Players can only write links to these sites. Developers can write any. Put club: before a site to allow it only in club chat and club messages.' }, load(() => read('server.state'), chatLinks)) : null;
}

export const pagePlaces = [
  { title: 'Links in chat', words: 'whitelist url address website domain chat allow', href: '#/access/blocks', method: 'site.chat_links' },
  { title: 'Launcher colours', words: 'brand theme accent look launcher', href: '#/access/site', method: 'site.launcher_colours' },
  { title: 'Next build', words: 'update download ahead early launcher files', href: '#/access/site', method: 'site.next_build' },
  { title: 'Banned mods', words: 'mod tmod tpack file hash cheat block launcher', href: '#/access/blocks', method: 'mods.ban' },
  { title: 'Discord status', words: 'rich presence application launcher', href: '#/access/site', method: 'site.discord_app' },
  { title: 'News and patch notes', words: 'post announcement blog rss feed website launcher', href: '#/access/news', method: 'news.save' },
  { title: 'Update log', words: 'changelog changes version added fixed launcher', href: '#/access/news', method: 'updates.save' },
  { title: 'Rules, privacy and terms', words: 'legal policy conduct gdpr text page website footer', href: '#/access/site', method: 'site.page_set' },
];
