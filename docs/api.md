# The HTTP API

trvd answers programs with JSON at `auth.public_url`, beside the account page. It is off until you set `api.enabled`
in `trvd.yaml`, or switch it on while trvd runs:

```sh
trvctl api on
trvctl api status
```

The switch is kept over the setting. While the API is off all its addresses answer 404. The admin page has the same
under Apps and webhooks.

Each part can be off alone: `status`, `boards`, `players`, `market`, `club_list`, `winners`, `events`, and each scope
below. `api.off` in `trvd.yaml` lists the ones that are off, and `trvctl` switches them:

```sh
trvctl api off inventory currencies
trvctl api on inventory
```

A part that is off answers 404 with the error `off`, and an app cannot ask for its scope. With every scope off the API
gives general data alone.

`/api` is a page for people who write apps, and `/api/v1/openapi.json` describes every answer.

With the feature `api_try` on, the page `/api` of the site sends requests to the addresses that anyone may read, and shows
each as curl, JavaScript, Python, C# and Rust. It asks for no key or token.

## For everyone

| Address | What it gives |
|---|---|
| `/api/v1/status` | The server's name, build, players online and when it started |
| `/api/v1/status/parts` | Whether the game, signing in, downloads and mail work (`up`, `down`, or `unknown` when it could not be checked), and how many looks at each found it down on each of the last 90 days |
| `/api/v1/boards` | The leaderboards |
| `/api/v1/boards/{id}` | A leaderboard's places. `period` is `current` or `last`; `page` starts at 1 and `per_page` is at most 100 |
| `/api/v1/players/{name}` | The classes, mastery, power rank, badges, titles and primary club of a player whose profile is public, and with the collection tracker on how much of each collection it has |
| `/api/v1/players/{name}/boards` | The player's places |
| `/api/v1/players/by-id/{id}` | The same two by account number, also with `/boards` |
| `/api/v1/players?name=` | The players with a public profile whose name starts with it: at least 3 letters, and 20 players at most |
| `/api/v1/market` | What the Marketplace asks for each item in each currency: how many are listed, the lowest and the average price of one. `item` picks an item by its path and `name` those whose name holds it |
| `/api/v1/market/history?item=` | What the Marketplace asked for that item on each of the last 90 days, by currency: the lowest and the average price of one, and the most listings and pieces at once |
| `/api/v1/clubs` | The clubs with their level and number of members, the highest level first. `name` picks those whose name holds it |
| `/api/v1/clubs/{id}` | A club, with its message and the name and rank of each member whose profile is public |
| `/api/v1/winners` | The contests that ended last, with their first three |
| `/api/v1/winners/{board}` | All winners of one of those contests, by its leaderboard |
| `/api/v1/winners/past` | The first three of every contest that ended, the last one first |
| `/api/v1/winners/hall` | How often each player came first, second and third in those contests, and since when they count |
| `/api/v1/events` | The seasons, events, bonuses, merchants' visits and sales that are on or start within `days` (30, at most 90) |
| `/api/v1/news` | The news and patch notes an admin wrote, the newest first, each with its first words. There as long as the API is on |
| `/api/v1/news/{id}` | One of those with its whole text: plain text in which `# ` and `## ` start headings, `- ` list items and `[words](address)` is a link, which may lead to a page of this site |
| `/api/v1/goals` | What all players work toward together: what is counted, how much of it there is, from when until when, how many took part and who gets a gift. No player is named. With the feature `community_goals` |
| `/api/v1/live` | Rare drops, contests won and the server's state [as they happen](#live) |
| `/api/v1/scopes` | What an app may ask a player for |

The long lists take `page` and `per_page` as a leaderboard does.

```sh
curl 'https://trv.example.org/api/v1/boards/1100?per_page=10'
```

A player's profile is private until the player shows it to everyone, under Privacy on the account page. A private one
answers 404 as if there were no such player. A player who may not log in, waits for approval, is banned or has no name yet
is never there. The leaderboards list every player but these and those who chose there to be left off; the others keep the
places they have in the game. Nobody can ask whether one player is online. Answers may be a minute old and carry an
`ETag`.

The Marketplace shows a listing as the game does, once it has stood a minute, and never who sells or buys. While the API is on
and has this part, the server looks at the prices every hour and keeps them for 90 days, 100,000 rows at most. Gear counts by
its item, whatever its stats. Vault clubs are not listed. A contest has its winners a short while after it ends; the
contest of clubs is left out, since the server keeps its members' places and not the club's. Past contests are kept for good
since the update that began to keep them, and from up to four weeks before it.

### Live

With the feature `live_feed` on, `/api/v1/live` stays open and tells what happens, as
[server-sent events](https://html.spec.whatwg.org/multipage/server-sent-events.html):

```
id: 1800036000000000
event: rare_drop
data: {"at":"2027-01-15T18:00:00Z","details":{"item":"item/example","item_name":"Example","source":"..."},"kind":"rare_drop","player":{"id":7,"name":"Rick"}}
```

The kinds are `rare_drop`, `contest_won`, `server_up` and `server_down`; `?kinds=rare_drop,contest_won` picks some. Rare
drops come while the part `players` is on, contests with `winners` and the server's state with `status`. Only players whose
profile is public and who are on the leaderboards are named, and the events of others are left out.

```js
const feed = new EventSource('https://trv.example.org/api/v1/live');
feed.addEventListener('rare_drop', (event) => console.log(JSON.parse(event.data)));
```

Every 20 seconds a line with a colon alone says that the connection is alive. Who connects again with `Last-Event-ID`, as
browsers do by themselves, gets what it missed in the last hour; so `server_down` arrives once the server is up again. An
address may have 4 of them open and all together 200. The server ends one that does not read for 10 seconds, or when the feed
is switched off.

## With a player's consent

An app that you registered asks a player for named scopes. The player signs in on the account page, sees what the app
asks for, unticks what it should not get, and allows or refuses it. The account page lists the allowed apps and
withdraws them. Changing the password or signing out everywhere withdraws them all.

| Scope | Address | What it gives |
|---|---|---|
| `openid` | `/oauth/userinfo` | Account number and In-Game Name, to sign in on another website (see below) |
| `profile` | `/api/v1/me` | Name, account number, classes and levels, when the player joined and last logged in |
| `inventory` | `/api/v1/me/inventory` | The items held |
| `currencies` | `/api/v1/me/currencies` | Credits and cubits |
| `playtime` | `/api/v1/me/playtime` | Seconds played |
| `claims` | `/api/v1/me/claims` | The Claims window |
| `collections` | `/api/v1/me/collections` | Collections, recipes, badges and titles, or one collection with `kind`, such as `?kind=mount` |
| `collections` | `/api/v1/me/collections/entries` | With the collection tracker on: what each collection holds, 50 on a page, whether the player has it and where the server knows it comes from; `kind`, `group`, `name`, `have` (`yes` or `no`), `from` and `page` narrow it |
| `stats` | `/api/v1/me/stats` | The game's counters |
| `clubs` | `/api/v1/me/clubs` | Clubs and the rank in each |
| `items` | `/api/v1/me/items` | The items held, each with its rarity, level, stats and the like |
| `friends` | `/api/v1/me/friends` | The friends' names and since when |
| `trades` | `/api/v1/me/trades` | The last 100 trades: with whom, and what each side gave |
| `listings` | `/api/v1/me/listings` | The player's Marketplace listings, with price, state and what waits to be claimed |

`friends` and `trades` name other players even when their profile is private, since the player knows them. They never name
one who is banned, denied or not approved: such a friend is left out, and such a trade has null in `with`. `listings`
does not say who bought something.

Each address needs its own scope. No scope gives the login name, the email address, IP addresses, the password,
moderation notes or logs, and none changes anything.

### Registering an app

```sh
trvctl api add 'Example app' --about 'Shows your collection on a page.' \
    --redirect https://app.example.org/callback --scopes profile,collections
```

This prints its `client_id` and, this once, its `client_secret`. Add `--public` for an app that runs on players' devices
or in their browsers: it gets no secret. A redirect address is `https://`, `http://` on `localhost` or `127.0.0.1`, or a
scheme of the app's own with a dot in it (`org.example.app:/back`), and must match to the letter.

`trvctl api edit ID` changes its name, sentence, page, redirect addresses or scopes with the options that `add` takes. A
scope it loses ends in what every player allowed it, and so does a sign-in on its way to an address it loses.

`trvctl api secret ID --keep 48` gives it another secret and lets the one before work for 48 hours more, at most 168, so
that you can change it in the app without a break. Without `--keep` the old secret and every token end at once.

`trvctl api disable ID` ends an app's tokens and stops it, `enable` lets it ask again and `remove` forgets it. The admin
page has all of this under Apps and webhooks. The audit log has each of these, and each consent and withdrawal.

A player can also ask for one on `/developer` of the website: name, purpose, addresses and scopes. It waits until an admin
approves it in the panel or with `trvctl api approve ID`. The player then makes the secret on that page, where it is shown
once, and can make another there, which ends the one before. A player has one open request at a time and three in a day.
`trvctl api verify ID` marks an app whose maker the admins know; the page that asks a player for its data says so.

### Signing a player in

It is OAuth 2.0 with the authorization code flow and PKCE. `/.well-known/oauth-authorization-server` has the addresses,
which needs `auth.public_url`.

1. Send the player to `/oauth/authorize` with `response_type=code`, `client_id`, `redirect_uri`, `scope` (names with
   spaces between them), `state`, `code_challenge` and `code_challenge_method=S256`.
2. The player comes back to `redirect_uri` with `code`, `state` and `iss`, or with `error`. The code works once, for 60
   seconds.
3. Post `grant_type=authorization_code`, `code`, `redirect_uri` and `code_verifier` to `/oauth/token`, with the app's id
   and secret as HTTP Basic or as `client_id` and `client_secret`. The answer names the scopes the player allowed, which
   may be fewer than you asked for.
4. Send the access token as `Authorization: Bearer`. It works for 15 minutes.
5. Post `grant_type=refresh_token` and `refresh_token` for a new pair. Each refresh token works once, within 30 days. A
   second use ends every token of that consent, so keep the new one before you use it.
6. Post a `token` to `/oauth/revoke` to end it.

### Sign in on another website

With the feature `openid` players sign in on other websites with their account here, by OpenID Connect. It needs the API,
and `auth.public_url` with `https` and a host name:

```sh
trvctl feature on openid
trvctl api add 'Example forum' --about 'The forum of the server.' \
    --redirect https://forum.example.org/callback --scopes openid
```

Most libraries need only the address `https://trv.example.org`, the `client_id` and the `client_secret`. They read
`/.well-known/openid-configuration` and do the rest. It is the sign-in above, with these on top:

- An app that asks for the scope `openid` gets an `id_token` with the tokens of a code. It is signed with RS256 by a key
  of `/oauth/jwks` and counts for 10 minutes. A refresh token gives no other one.
- Libraries often ask for `profile` and `email` too. Beside `openid` a scope that does not exist, or that the app may not
  ask for, is left out. `profile` is this server's own scope from the table above; the name comes with `openid` alone.
- `sub` is the account number, which never changes. `name` and `preferred_username` are the In-Game Name, which can
  change and is not there while the player has none. Know a player by `sub` alone.
- `/oauth/userinfo` gives the same three to the access token. No login name or email address is ever given.
- `nonce` comes back in the `id_token`. PKCE stays required.
- `prompt=login` and `max_age` have the player sign in again. `prompt=none` always ends in `interaction_required`, since
  the player answers each sign-in on the consent page.
- An app on another device gets an `id_token` too, without `nonce` and `auth_time`.

trvd makes the key when it is first needed and keeps it in its database, so it is in the backups too. `trvctl api new-key`
makes another, and the old one stays in `/oauth/jwks` for 11 more minutes. `trvctl api new-key --drop-old` takes the old
one out at once, for a key that someone else has. A website may keep its own copy of the list for a while and take the old
key until it reads the list again, so tell those who run them. The admin page has both under Apps and webhooks.

### On a device without a browser

A program on a console, a chat bot or a command line shows the player a short code instead (RFC 8628).

1. Post `client_id` and `scope` to `/oauth/device_authorization`, with the secret when the app has one. The answer has
   `device_code`, `user_code`, `verification_uri`, `expires_in` (10 minutes) and `interval` (5 seconds).
2. Show the player `user_code` and `verification_uri`, which is `/oauth/device` on the account page.
   `verification_uri_complete` has the code filled in. The player signs in, checks the code and allows or refuses.
3. Post `grant_type=urn:ietf:params:oauth:grant-type:device_code` and `device_code` to `/oauth/token` every `interval`
   seconds. `authorization_pending` means that the player did not answer yet. `slow_down` adds 5 seconds to the interval
   for good. `access_denied` and `expired_token` end it, and tokens come once.

The code has 8 letters, without vowels and digits, and is read in any case. The page tells the player to go on only when
they started this themselves. A player who types 10 codes that do not work, or an address with 30, waits 15 minutes. An
app has at most 1000 codes waiting. An address gets 10 a minute for apps without a secret, and an app may ask for answers
600 times a minute from one address.

trvd keeps only the SHA-256 of codes, tokens and secrets.

## An app's numbers

trvd counts what each app asks on each UTC day: its requests, those answered with an error and those past its limit. It
writes them once a minute and keeps 90 days.

```sh
trvctl api usage ID --days 30
```

The app's own developer reads the same at `/api/v1/app/usage?days=30`, with the app's `client_id` and `client_secret` as
HTTP Basic. An app without a secret cannot, since anyone could ask in its name.

## What happens on the server

`/api/v1/app/events` tells one app what happened: sign-ups, reports, bans, rare drops, the server's own state. It is for
your own staff, such as the Discord bot, which has a repository of its own, and off until `api.feed` in `trvd.yaml` names the app
and the kinds it gets:

```yaml
api:
  feed:
    app: client-id-of-the-app
    kinds: [player_report, backup_failed]
```

The app sends its `client_id` and `client_secret` as HTTP Basic. Without `after` the answer has no events and `next`, where
the stream stands; `?after=` with that `next` gives the events since, the oldest first and 200 at most, and another `next`.
An `after` past `newest` is of another database. Rare drops and contests name only players whose profile is public and
who are on the leaderboards. The other kinds name any player. What players do with their own password, address, 2FA and
apps is never there.

`/api/v1/app/discord?user=` with someone's Discord number tells the same app the number (`id`) of the player who connected
that Discord account on the account page, or answers 404 when nobody did.

## Limits

An address may ask 60 times a minute, 20 of them searches for players, and an app 120 times a minute for each player. An
app may ask for tokens 120 times a minute from one address, and an address that names no app rightly 30 times. Past a
limit the answer is 429 with `Retry-After`.

`trvctl api limit ID 600` gives an app 600 requests a minute for each player, and `trvctl api limit ID` the usual limit
again. A limit over 120 holds for its token requests too; a lower one leaves them at 120.

Each answer to an app says how it stands: `RateLimit-Limit`, `RateLimit-Remaining` and `RateLimit-Reset`, the seconds
until the oldest request counts no more and another is free. A public answer has them only past the limit, since it may
come from a cache.

An error is JSON with `error`, a word for programs, and `message`, a sentence. The OAuth addresses use OAuth's own
`error` and `error_description`. Pages of any site may call the API, except for the consent page.
