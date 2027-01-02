# Admin GUI

`trv-admin-gui` is a local web page for every admin method of trvd. Like trvctl, it talks to trvd only through
the admin socket, so trvd checks, refuses or audits every change the same way. It never opens the database or speaks the game protocol.

## Start it

Build it once in the checkout. Then start it on the host where trvd runs, as a user who may use the admin socket
(root, trvd's user or the `trvd-admin` group; for a `./libretrv` server, the user who runs it):

```sh
cargo build --release -p libretrv-admin-gui
target/release/trv-admin-gui --socket /run/trvd/admin.sock     # a ./libretrv server: --socket server/admin.sock
```

It prints a link, `http://127.0.0.1:8790/?token=...`. Open that link in a browser on the same host. Ctrl-C stops it.
The token is new at every start unless `--token` gives one.

- `--socket PATH`: trvd's admin socket (also `TRVD_ADMIN_SOCK`; default `/run/trvd/admin.sock`).
- `--listen ADDR`: where the page is served, `127.0.0.1:8790` by default. A non-loopback address is refused.
- `--allow-remote`: take a non-loopback address. The page is plain HTTP, so the token can be seen on the network.
  An SSH tunnel to the loopback address is the safer way to reach it from another machine.
- `--token HEX`: a fixed token of 64 hex digits, for a reverse proxy that presents it (better as `TRV_ADMIN_TOKEN`,
  which other users of the host cannot read). It is not printed.
- `--user-header NAME`: the request header in which that proxy names its signed-in user, for the log (also
  `TRV_ADMIN_USER_HEADER`). The proxy must set it on every request, or a browser could.
- `--proxy ADDRESS`: the address that proxy comes from, as the GUI sees it (also `TRV_ADMIN_PROXY`; several with commas).
  It turns [names and roles](#names-and-roles) on.

## Names and roles

Without `--proxy`, whoever opens the page has every right, and the audit log shows the GUI's own user on the host. With
`--user-header` and `--proxy`, each call is made in the name of the person the proxy signed in, and trvd looks them up in
its list of admins: the audit log shows their name, and trvd refuses what their role does not allow.

Before you turn it on:

1. Have the proxy sign everyone in and **overwrite** the header on every request, also when a browser sent one itself
   (nginx: `proxy_set_header Remote-User $signed_in_user;`). A header the proxy only passes on proves nothing.
2. Find the address the GUI sees the proxy at. Behind Docker this can be the network's gateway, which other programs on
   the host share; then give the proxy and the GUI a network of their own. `--proxy` must name the proxy and nothing else.
3. Add yourself as an owner, on the host: `trvctl admin add rick --name Rick --role owner`, `rick` being the name the
   header holds. Capital letters do not matter in it.

Then start the GUI with both. It answers no other address, and refuses a call whose header is missing, empty or there
twice. A signed-in person who is not on the list gets nothing but the reason.

| Role | What they may do |
|---|---|
| `owner` | Everything, and the only one who downloads a backup. There is always at least one |
| `admin` | Everything but managing the admins and downloading a backup |
| `moderator` | What the moderators' socket allows: bans, mutes, kicks, reports, notes, watching |
| `event_host` | Challenges, PvP matches, creatures, moving players, talking to everyone. They give nothing |
| `read_only` | Looks at players, their login names too, worlds, the audit log and the server's health. No player's mail or internet address, no codes or sign-ins that hold, no change |

Under Server, Admins, an owner can also ask for a second admin (off by default; it takes two owners or admins). Deleting,
resetting or restoring an account, resetting or regenerating a world, purging a club, clearing a leaderboard, freeing
unused names and gifts to everyone then wait up to 24 hours until another owner or admin agrees; whoever asked cannot
agree themselves. It holds for calls made in someone's name, so it does nothing without `--proxy`.

Owners change the list under Server, Admins. `trvctl` on the host needs no name and keeps every right, which is also the
way back in when nobody can sign in.

## Log

Every change writes one line on stdout, whether trvd took it or not. Whoever runs the GUI stamps and keeps it:

```
admin=aallyn method=account.ban account=3 done
admin=aallyn method=account.unban account=9 refused="not found"
```

It names the admin, the method and the target, never a text, a code or an outside account id. Reads are not logged.
trvd's audit log has every change it took, whichever tool it came from.

## What is where

The areas are in the rail at the left, in groups: players first, then the game, the server and what lies outside the game. On a phone the first four are at the foot of the screen and the rest under More.
Each opens on what is true now, with the actions below it and those that cannot be undone last. An action asks for its
values with lists of players, worlds and items, so no id has to be known. The page leaves out what trvd does not serve
on its socket (`admin.role`): on the moderator socket it shows moderation alone.

| Area | Page | What is there |
|---|---|---|
| Overview | | Who is in and where, what needs an admin, the last changes, and the server's everyday switches: lock logins, back up, reload the settings, restart; `status`, `server.state`, `server.say`, `server.lock`, `server.backup`, `server.reload`, `server.shutdown`. The Give button opens the window described [below](#giving) |
| Players | Everyone | Everyone, in or out, or only those in now, banned, new or long away: `account.list`, `account.reclaim_names`. Each row has a button that gives that player something |
| | Trades and market | `trade.list`, `trade.history`, `market.list`, `market.cancel` |
| Moderation | Inbox | `appeals.list`, `appeals.answer`, `reports.list`, `reports.resolve`: what banned players wrote about their bans and the spam reports, with ready-made replies |
| | Bans and mutes | Every ban, mute and trade block in force, who made it, and a button that ends it: `sanctions.list`, `sanctions.lift` |
| | Bug reports | What players sent from the launcher: `bugs.list`, `bugs.show`, `bugs.set` (open, fixed or closed, and an answer that the player reads), `bugs.delete` |
| | Watch | `watch.list` (what players' clients did that a fair one does not), `watch.gains` (the largest gains of an item from play) |
| | Links | `watch.links`: a map of players who logged in from the same address, invited one another, or gave another something for nothing in 3 trades or more in 90 days without getting anything back, with the same as a table. At most 60 players, the strongest links first, or those within two steps of one player. An address that more than 8 players used is passed over. It is a hint, not proof, and no address is shown |
| One player | Timeline | `account.timeline`: bans, mutes, trade blocks, kicks, notes, spam reports, what admins did, trades, rare drops, contests and signals of cheating in one list by time, for moderators and read-only admins too; `account.sign_ins`: login tickets with their addresses, new devices and changes to the account's security, for admins alone |
| | Summary | `account.record`, `account.about`, `player.where`, `world.tp`, `economy.flow` |
| | Moderation | `account.sanctions`, `account.ban`, `account.unban`, `account.mute`, `account.unmute`, `account.trade_block`, `account.trade_unblock`, `account.note`, `account.rename`, `session.kick`, `access.deny` for their addresses; `watch.show` and `watch.review` |
| | Items | `inventory.list`, `inventory.remove`, `claims.list`, `collection.list`, `collection.grant`, `collection.remove`, `account.collections` (the all-collections test switch), and a way to give them something |
| | Progress | Classes, mastery and the Star Chart: `xp.grant`, `level.set`, `subclass.set`, `mastery.grant`, `mastery.set`, `progression.show`, `progression.set`. Badges, titles, adventures and the story: `badges.list`, `badges.grant`, `titles.list`, `titles.grant`, `adventures.show`, `adventures.grant`, `adventures.complete`, `goldenthread.show`, `goldenthread.set`, `goldenthread.reset`. Star Bar, tomes, rested time, garden, crafting, cornerstone and counters: `daily.set`, `tome.set`, `rested.set`, `garden.list`, `garden.age`, `crafting.skill`, `cornerstone.import` (a file the page reads), `metrics.show`, `metrics.set` |
| | Logins | `account.setup_code` (a setup or password-reset code), `auth.ticket` (a signed ticket for a test client), their `auth.sessions` and `auth.revoke` |
| | Account | `account.email` (the address the player proved, and its 2FA), `account.two_factor_off`, `account.privilege`, `account.name_style`, `account.name_style_check` and `account.name_style_set` (the look of the name, with the feature `name_styles`), `world.assign`, `player.command`, `account.snapshots`, `account.restore`, `import.status`, `import.arm`, `import.apply`, `import.cancel`, `import.skip`, `account.export` (a downloaded file), `account.deny`, `account.reset_profile`, `account.delete` |
| Give | | One tab per kind: `inventory.grant`, `gear.grant`, `gem.grant`, `wallet.grant`, `store.grant`, `claims.grant`, `claims.grant_all`; `item.search` fills the item lists and `name.search` the other names (titles, badges, counters, kits, costumes and more); `gear.restat` shows what it would change before it does. Items go to up to 20 players and up to 10 kinds at a time. `claims.grant_all` gives one player, or everyone, several items or a full set of the highest gear and gems |
| Worlds | | `world.list`, `world.create` |
| Events | Challenge and PvP | `challenge.show`, `challenge.start`, `challenge.stop` (the hourly challenge, in every world), `pvp.show`, `pvp.open` (a PvP match) |
| | Goals | `goals.list`, `goals.save`, `goals.delete`: what all players work toward together, such as 10 million ore, from when until when, and the gift that those who took part, or every player, get in their Claims window when it is reached. A goal with a gift asks for a second admin where that is on |
| | Showcase | `showcase.list`, `showcase.picture`, `showcase.open`, `showcase.close`, `showcase.decide`: the rounds in which players show a cornerstone or a club world on the website and vote, one vote per account that has played long enough. Admins open and close a round; admins and moderators look at each build with the picture the server drew of it, and show it to everyone or refuse it with a reason that its player reads |
| | Leaderboards | `boards.show`, `boards.clear` |
| One world | Summary | Who is there, `world.tp`, `world.assign`, `world.pvp`, `world.protection` |
| | Map | `world.map`, `world.map_links`, `world.map_link`, `world.map_end`: the biomes, dungeons and players of an open world, drawn anew every few seconds, and the [public links](world-map.md) to it |
| | Build | `world.areas`, `world.protect`, `world.unprotect`, `world.place_object`, `world.dungeons`, `world.dungeon_place`, `world.zone`, `world.reset`, `world.regen` |
| | Creatures | `mob.spawn`, `mob.titan`, `mob.kill`, `mob.despawn`, beside someone who is there |
| Clubs | | `club.list`, `club.detached`, `club.restore`, `club.purge`; on a club's own page `club.show`, `club.disband` and `club.import`, which puts a recorded world in place of the club's |
| Drops and rules | | `data.files`, `data.show`, `data.check`, `data.save`, `data.restore`: the files of [world data](#drops-and-rules) behind drops, rewards, mobs and prices, with the feature `data_files`. An owner changes, checks and saves them here |
| Server | Server | `status`, `server.state`, `server.say`, `server.motd`, `server.welcome` (the texts of the game's Welcome screen, for players who come in from then on), `server.lock`, `server.backup`, `server.reload` (what took effect and what waits for a restart), `server.shutdown` with a countdown that can be called off |
| | Features | `feature.list`, `feature.set`: what each feature does and needs, and its switch. Sign-up on the account page, 2FA and the HTTP API are listed too, with a link to where they are set up |
| | Schedule | `schedule.list`, `schedule.save`, `schedule.pause`, `schedule.delete`: announcements, challenges, PvP, gifts to everyone, sign-ups and restarts at a time, once, daily or weekly, by the clock of a time zone. A task runs with the rights that its author has at that time; who saves it becomes its author, and one may save, pause or delete only what one may do. A gift waits for a second admin when `admins.second` is on. A task whose time passed while trvd was down is skipped, and the log says so |
| | Backups | The copies kept, the last failure and one made now: `backups.list`, `server.backup`. An owner in their own name downloads one (`backups.open`, `backups.read`), which the audit log records |
| Monitoring | Health | `server.metrics`, `server.net`. Mail, human check, file host, disk space and certificate, each with when it was checked: `server.health`. No mail is sent |
| | Charts | `server.history`: players in the game, sign-ups, returning players, credits, cubits and flux, and the server's load, over the last 24 hours to the last year. trvd looks once a minute and keeps steps of 5 minutes for 3 days, and hours and days for 400 days, none of them with a player's name. Each chart has its numbers as a table |
| | Money | `economy.watch`: what each source gave the players and took from them, beside as many days before, and the days that stand out: at least 5 times the median of the 28 days before and at least 1,000 credits, 5,000 cubits or 100,000 flux, once 7 days are known. Each names the five players who moved the most |
| | Telemetry | `telemetry.report` in four parts (summary, calls, issues, use) over 1h, 24h, 7d, 30d or all, and `telemetry.export` as a downloaded file. Telemetry holds no player, account, address or health |
| Staff | Admins | Who may use the page and their [roles](#names-and-roles): `admins.list`, `admins.add`, `admins.set`, `admins.remove`; `admins.second`, and what waits for a second admin: `approvals.list`, `approvals.agree`, `approvals.refuse` |
| | Audit log | `audit.tail`, by kind of change, with who made it |
| Access | Sign-ups | `auth.status`, `auth.signup`, `account.pending`, `account.allow_pending`; the setup of sign-up on the account web page: `mail.set`, `mail.test`, `mail.confirm`, `captcha.set`; `auth.two_factor` (whether players may set up 2FA); `signups.numbers`, by week |
| | Codes | `invite.list`, `invite.create` (the code shown once; an inviter counts its sign-ups as referrals), `invite.revoke` (setup and redeem codes too), `redeem.create` (a code whose claim each of N players redeems once with `/redeem` or, with the feature `redeem_page`, on the account page), `invite.reward` and `invite.reward_set` (what a player gets for a friend who came by its invite link and played; feature `invite_links`) |
| | Blocks | `access.denied`, `access.deny`, `access.undeny`; `mods.banned`, `mods.ban`, `mods.allow` (mods that the launcher keeps out of the game, by their Mods hub id, the SHA-256 of the mod or of a file inside it, or the path that such a file replaces); `site.chat_links` (the sites that links in chat can go to) |
| | Logins | `auth.sessions` (live tickets), `auth.revoke`, `account.allow` |
| Website | Looks and texts | `server.notice` (the notice on the account site's sign-in and sign-up pages), `server.banner` (the launcher's picture); `site.theme` (the colours of the account site and the launcher); `site.pages` and `site.page_set` (the account site's rules, privacy and terms); `site.launcher_colours`; `site.discord_app` (the application that players may show they play under) and `site.next_build` (the build that launchers download ahead), which `/launcher.json` tells the launcher |
| | News | `news.list`, `news.save` and `news.delete` (the news and patch notes at `/news`, `/news.rss` and `/api/v1/news`, whose last five `/launcher.json` tells the launcher); `updates.list`, `updates.save` and `updates.delete` |
| | Mail | `mail.mailings`, `mail.preview`, `mail.send`, `mail.stop`: news to the players who ticked it on the account page and have a confirmed address. It shows the mail and how many get it, then asks; the send is refused when that number changed. One mail goes out every 30 seconds, at most 500 in 24 hours, each with a link and a `List-Unsubscribe` header that end it. No address is shown. A player's Account tab writes to that player alone through the same methods, at most 5 a day for one player and 30 an hour in all, without the agreement to news. The mail server signs these headers (DKIM), or big mail providers show no button for them |
| | Server list | `network.show`, `network.set`: how launchers list this server, and what the Network last said of it ([how it works](network.md)) |
| Apps and webhooks | Apps | `api.status`, `api.set` (the [HTTP API](api.md) or parts of it), `api.app_add` and `api.app_secret` (the secret shown once), `api.app_edit`, `api.app_limit`, `api.app_switch`, `api.app_usage`, `api.app_verify` (players read that the admins know its maker), `api.app_remove`; `api.openid_key` (another key that signs players in on other websites, with the feature `openid`); `api.requests` and `api.request_answer` for the apps that players ask for on `/developer` of the website. An app approved there gets a secret that nobody sees: its player makes one on that page |
| | Webhooks | `webhook.list`, `webhook.save`, `webhook.secret`, `webhook.switch`, `webhook.test`, `webhook.delete`: the https addresses that are told of the events an admin picked ([how they are told](webhooks.md)). The secret is shown once, and the address never again |
| Test tools | Puppets | `puppet.list`, `puppet.add`, `puppet.status`, `puppet.act` (every action), `puppet.remove` |
| | Creatures | `mob.list`, and the creature actions of a world beside anyone |
| | Shadow Tower | `tower.run` (the dungeon sweep's run of one kit's room) |
| | Load test | `bench.set`, `bench.show`, `bench.stop` ([runbook](runbooks/benchmark.md)) |

A click on a column's title sorts a table by it, on a phone the list above it does. "Save as CSV" writes the rows shown to a
file; a text that a spreadsheet would run as a formula gets a quote in front. The overview refreshes itself every 15
seconds while its tab is seen, and keeps what is typed, the focus and the scroll position.

The search box at the top (`/` or Ctrl+K) finds players, worlds, items to give and every action by what it does or by
its method name.

Activity, at the foot of the rail or under More, lists what the page changed or asked for since it was opened, newest
first, each with its method, parameters and trvd's JSON result. Reads that only draw a page are left out. The list is in
the browser alone and empties on a reload; the audit log is the lasting record.

### Giving

The Give button stands on the overview, in each row of the player list and on a player's page. It opens one window for
items, gear, a gem, a full set, credits and cubits, a store product or a gift to claim, and stays open for the next one.
When something goes to several players, each player and item is a call of its own (`inventory.grant`,
`claims.grant_all`), and the window lists which ones trvd refused and why.

### Drops and rules

Each file is a YAML text. trvd has its own copy of every one built in, and reads a file of the same name in
`world.data_dir` in its place. The page lists them by when a change shows:

- **At once**, in open worlds too: what mobs, chests, boxes, delves and stashes drop, the forge, gear values and the
  rewards of play.
- **In new worlds**: mobs, biomes, traps, loot by zone level, tuning and the like. Open worlds keep theirs until they end.
- **After a restart**: events, challenges, merchants, five-star dungeons, subclasses, new accounts and the delves' plan.

"Check it" (`data.check`) says whether trvd could run with a text and saves nothing. Saving (`data.save`, owners only)
checks it again, refuses it when someone else saved the file meanwhile, and keeps the text before it, which
`data.restore` brings back; it also goes back to the built-in one. A file of yours hides later changes of the built-in
one: the page marks such files after an update, and shows the difference.

The folder has to be one that trvd may write to, such as `/var/lib/trvd/data`. In a terminal: `trvctl data list`,
`show`, `check`, `save` and `restore`.

### Who can sign up

Access opens on this choice. It is `auth.signup`, takes effect at once and is kept over trvd.yaml; the page says when
the two differ.

- **Only with an invite code**, the default: a new player types a new name and password in the game's login window, then
  the code. The account web page takes the code too once it is on and its setup is done.
- **Anyone, without a code**: new players sign up by themselves on the account web page with an email address, and the
  game's login window signs up nobody new; it takes only existing logins and setup codes. The first time, saving this
  choice opens the setup.
- **Nobody**: no new players. Setup and reset codes for existing ones still work.

With "Let each new player in myself" (`auth.approval`) every sign-up waits on the same page until an admin lets it in,
which is worth ticking when anyone can sign up.

The setup is a window of four steps. Each saves at once, so it can be closed and gone on with; "Change the setup" opens
it again.

1. **Mail server** (`mail.set`): where the sign-up codes go out, with STARTTLS or TLS and a user name if it asks for one.
2. **Test mail** (`mail.test`, `mail.confirm`): a code goes to an address of yours, and typing it back proves the server.
   Another host, port, user or from address has to be proven again, and nobody new signs up on the page until it is.
3. **Human check** (`captcha.set`), which can be left out: the two keys of a Cloudflare Turnstile widget whose hostname
   is the one the step names. trvd asks Cloudflare whether it knows the secret key before it keeps it.
4. **Sign-ups** (`auth.signup`): turns the page and open sign-up on.

The mail server's password and the widget's secret key are never shown again. They are in trvd's database, and so in its
backups. trvd has to reach the mail server, and Cloudflare on port 443 with the human check on.

The admin methods `mob.list`, `mob.spawn`, `mob.despawn` and `player.where` do for an account's player what the
player's `!spawn`, `!despawn` and `!where` chat commands do. trvd audits spawns and despawns.

`!drop` (loot on the ground), `!probe`, `!stamp`, `!unstamp`, `!pickup` and `!blueprints` have no method of their own:
the Players tab's "Run a ! command" card runs them, and any other `!` line, for a player who is online.
`trvd check-config` is a trvd command, not an admin method.

## Safety

- Every request needs the token. The printed link sets it as an `HttpOnly`, `SameSite=Strict` cookie for the
  page, and every API call also carries it in a header that another site's page cannot send, so no other web page can
  drive the GUI (CSRF). A `Host` header that does not name the loopback address and the GUI's port is refused (DNS
  rebinding), and so is an `Origin` other than the page's.
- The page loads nothing from elsewhere; its script and style are built into the binary and run under a strict
  content security policy.
- Destructive calls (such as regenerate, reset, delete, remove, ban, kick, block, unprotect, disband, purge, shut down
  or an import that is not a dry run) ask first, and the GUI refuses them unless the page says the admin agreed.
- Results are trvd's admin results: a player's health only as a percentage, outside account ids masked. The activity
  list hides the outside id of `account.allow`, chat lines, codes and tickets.
