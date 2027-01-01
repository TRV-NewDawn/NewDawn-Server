// The menu: the areas of the page in their groups, and the pages of each with the methods that
// they need. A page keeps its address wherever it stands in the menu.
import { can, el, page, refresh } from './ui.js';

// Each page is [address, label, method or methods, one of which trvd has to serve].
const GROUPS = [
  ['', [
    { key: 'overview', label: 'Overview', icon: 'overview', pages: [['#/', 'Overview', 'status']] },
    { key: 'players', label: 'Players', icon: 'players', pages: [['#/players', 'Everyone', 'account.list'], ['#/players/trades', 'Trades and market', ['trade.list', 'trade.history', 'market.list']]] },
    { key: 'moderation', label: 'Moderation', icon: 'moderation', pages: [
      ['#/players/reports', 'Inbox', ['appeals.list', 'reports.list']],
      ['#/players/held', 'Bans and mutes', 'sanctions.list'],
      ['#/players/bugs', 'Bug reports', 'bugs.list'],
      ['#/players/watch', 'Watch', 'watch.list'],
      ['#/players/links', 'Links', 'watch.links'],
    ] },
    { key: 'give', label: 'Give', icon: 'give', pages: [['#/give', 'Give', ['inventory.grant', 'gear.grant', 'gem.grant', 'wallet.grant', 'store.grant', 'claims.grant', 'claims.grant_all']]] },
  ]],
  ['Game', [
    { key: 'worlds', label: 'Worlds', icon: 'worlds', pages: [['#/worlds', 'Worlds', 'world.list']] },
    { key: 'events', label: 'Events', icon: 'events', pages: [
      ['#/worlds/events', 'Challenge and PvP', ['challenge.show', 'pvp.show']],
      ['#/worlds/goals', 'Goals', 'goals.list'],
      ['#/worlds/showcase', 'Showcase', 'showcase.list'],
      ['#/worlds/boards', 'Leaderboards', 'boards.show'],
    ] },
    { key: 'clubs', label: 'Clubs', icon: 'clubs', pages: [['#/clubs', 'Clubs', 'club.list']] },
    { key: 'data', label: 'Drops and rules', icon: 'data', pages: [['#/data', 'Drops and rules', 'data.files']] },
  ]],
  ['Server', [
    { key: 'server', label: 'Server', icon: 'server', pages: [
      ['#/server', 'Server', 'server.state'],
      ['#/server/features', 'Features', 'feature.list'],
      ['#/server/schedule', 'Schedule', 'schedule.list'],
      ['#/server/backups', 'Backups', 'backups.list'],
    ] },
    { key: 'monitor', label: 'Monitoring', icon: 'monitor', pages: [
      ['#/server/health', 'Health', 'server.metrics'],
      ['#/server/charts', 'Charts', 'server.history'],
      ['#/server/money', 'Money', 'economy.watch'],
      ['#/server/telemetry', 'Telemetry', 'telemetry.report'],
    ] },
    { key: 'staff', label: 'Staff', icon: 'staff', pages: [
      ['#/server/admins', 'Admins', 'admins.list'],
      ['#/server/audit', 'Audit log', 'audit.tail'],
    ] },
  ]],
  ['Outside the game', [
    { key: 'access', label: 'Access', icon: 'access', pages: [
      ['#/access', 'Sign-ups', 'auth.status'],
      ['#/access/codes', 'Codes', 'invite.list'],
      ['#/access/blocks', 'Blocks', ['access.denied', 'mods.banned', 'site.chat_links']],
      ['#/access/logins', 'Logins', 'auth.sessions'],
    ] },
    { key: 'site', label: 'Website', icon: 'site', pages: [
      ['#/access/site', 'Looks and texts', ['server.notice', 'server.banner', 'site.theme', 'site.pages']],
      ['#/access/news', 'News', ['news.list', 'updates.list']],
      ['#/access/mail', 'Mail', 'mail.mailings'],
      ['#/server/network', 'Server list', 'network.show'],
    ] },
    { key: 'links', label: 'Apps and webhooks', icon: 'links', pages: [
      ['#/access/apps', 'Apps', 'api.status'],
      ['#/server/webhooks', 'Webhooks', 'webhook.list'],
    ] },
  ]],
  ['Testing', [
    { key: 'tools', label: 'Test tools', icon: 'tools', pages: [['#/tools', 'Test tools', 'puppet.list']] },
  ]],
];

const served = ([, , methods]) => [methods].flat().some(can);

// The groups with what trvd serves to this page alone: [title, [area with its `href`]].
export function menu() {
  return GROUPS.map(([title, areas]) => [title, areas.filter((area) => area.pages.some(served))
    .map((area) => ({ ...area, href: area.pages.find(served)[0] }))]).filter(([, areas]) => areas.length);
}

const partsOf = (href) => href.replace(/^#\/?/, '').split('/').filter(Boolean);

// The area that the address of `parts` belongs to: the one with the page closest above it.
export function areaAt(parts) {
  let best = null;
  for (const area of GROUPS.flatMap(([, areas]) => areas)) {
    for (const [href] of area.pages) {
      const own = partsOf(href);
      if (own.every((part, i) => part === parts[i]) && (!best || own.length > best.length)) best = { area, length: own.length };
    }
  }
  return best && best.area;
}

// The tabs of the area that `href` is a page of; none when it is alone there.
export function tabsAt(href) {
  const pages = areaAt(partsOf(href)).pages.filter(served);
  return pages.length > 1 ? pages.map(([at, label]) => ({ href: at, label, current: at === href })) : [];
}

// The page `href` of an area, under the area's name.
export function areaPage(href, lead, ...parts) {
  return page({
    title: areaAt(partsOf(href)).label, lead, tabs: tabsAt(href),
    actions: [el('button', { type: 'button', class: 'quiet', onclick: refresh }, 'Refresh')],
  }, parts);
}
