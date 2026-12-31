# The Discord bot

`trv-discord` answers slash commands in your Discord server and tells the staff what happens on the game server. It is a
program of its own (`crates/libretrv-discord`) and reads everything over the [HTTP API](../api.md): it has no way into
trvd's database, admin socket or files.

| Command | What it answers |
|---|---|
| `/player name` | A player whose profile is public; without a name your own, once linked |
| `/price item` | What the Marketplace asks for an item |
| `/event` | The events that are on or start within a week |
| `/top board` | A leaderboard, ten places on a page |
| `/status` | Whether the server's parts work, and how many play |
| `/link`, `/unlink` | Links your Discord account to your player, or ends that |

A player who connected their Discord account on the website (`discord_connect`, see [players](players.md)) needs no `/link`
for `/player`, when `api.feed.app` in `trvd.yaml` is this bot's app.

It suggests names while one types, and long answers have buttons for the next page.

It can also [guard the Discord server](#the-guard) against spammers and raids, and has [commands for its
staff](#moderation). Both are off until `bot.yaml` turns them on.

It can also work [without a game server](#without-a-game-server), and then only looks after the Discord server.

It connects to Discord's gateway itself, so it needs no open port and no address of its own on the internet. It never sees
what people write unless the guard looks for invites; the guard also lets it see who writes where, and who joins.

## Setting it up

1. In Discord's developer portal make an application with a bot. Leave every privileged intent off, but
   the one for server members when the guard looks at who joins. Copy the
   application's id, and put the bot's token alone in a file, `discord_token`.
2. Invite it with `https://discord.com/oauth2/authorize?client_id=APPLICATION_ID&scope=bot%20applications.commands&permissions=0`.
   Then let it see and send messages in the staff channel, in that channel's permissions.
3. Turn the API on (`trvctl api on`) and register the bot's app:

   ```sh
   trvctl api add 'Discord bot' --about 'Links your Discord account to your player.' \
       --redirect https://trv.example.org/ --scopes profile,clubs
   ```

   Nobody is sent to the redirect address, since the bot uses the sign-in for devices. Put the `client_secret` that this
   prints alone in a file, `trove_secret`.
4. For the alerts, name the app and the kinds of events it may read in `trvd.yaml`, restart trvd, and switch
   the feature on with `trvctl feature on discord_bot` (`off` stops the alerts at once):

   ```yaml
   api:
     feed:
       app: client-id-of-the-app
       kinds: [sign_up_waiting, player_report, cheat_signal, backup_failed, server_up, server_down]
   ```

5. In a folder outside the repository, next to the two secret files, copy `deploy/discord-bot/bot.example.yaml` to
   `bot.yaml` and `compose.example.yaml` to `compose.yaml`, and fill them in. `trove.address` is trvd's `listen.auth` as the
   bot reaches it, not the public address.
6. Build the image from the repository's root, then start it from that folder:

   ```sh
   docker build -f deploy/discord-bot/Dockerfile -t trv-discord .
   docker compose up -d
   ```

   The container runs as user 10700, without capabilities, on a read-only disk. Make both secret files readable to that
   user alone (`chown 10700:10700`, `chmod 0400`). Its only volume of its own is `/state`.

`docker logs` says "the slash commands are set" and "the bot is connected". `RUST_LOG=debug` says more. The bot stops when
Discord refuses its token; it tries again after any other failure.

## Without a game server

Leave `trove` out of `bot.yaml`, and the bot asks no server and needs no `trove_secret`. The guard, the staff's commands,
arrivals, departures, tickets and protected users work as before. Leave out `alerts` and `roles` and set
`discord.commands: []`, since the player commands need a server too; the bot does not start with one of them and says
which. Skip steps 3 and 4 above, and the `trvd` network and the `trove_secret` mount in `compose.yaml`.

Links that players made before stay in the state, unused.

## Alerts

An event goes to the channel when its kind is in both lists: `api.feed.kinds` in `trvd.yaml`, which decides what the bot
may know, and `alerts.kinds` in `bot.yaml`, which turns each kind on or off.

| Kind | When |
|---|---|
| `sign_up`, `sign_up_waiting` | A new account, or one that waits for approval |
| `new_device`, `disowned` | A sign-in from a device not seen before; a player who says that one was not theirs |
| `banned`, `muted`, `trade_blocked`, `denied` | A moderator's or an admin's doing |
| `player_report`, `cheat_signal` | A report, or a strong signal of `trvctl mod watch` |
| `appeal` | A banned player wrote about its ban |
| `rare_drop`, `contest_won` | Only of players whose profile is public and who are on the leaderboards |
| `backup_failed`, `server_up`, `server_down` | The server itself |
| `app_request` | A player asked for an API app on the website |

The first start tells nothing of the past. After a pause the bot goes on where it stopped. With `server_down` on it also
says when the server does not answer three times in a row.

Everyone who reads the channel sees the players' names and what they are banned or watched for, so keep it to the staff.

## Roles

Off until `roles` in `bot.yaml` has a rule. Then a player who used `/link` gets the role of the highest mastery level it
reached, and those of its clubs. The bot looks again every `every_hours` and takes a role that is no longer earned. It
touches only the roles in the rules.

Give the bot the permission Manage Roles, and put its own role above those it gives.

- Without rules the bot keeps the account number of a linked player and no sign-in.
- With rules it keeps the player's sign-in in `/state/state.json`. Treat that file as a secret.
- A player who withdraws the bot on the account page, changes the password or signs out everywhere is unlinked at the
  next look, and links again with `/link`.
- Players who linked before there were rules have to use `/link` once more.

## Protected users

`discord.protected` in `bot.yaml` lists users by id. Neither the guard nor a command of the staff warns, times out, kicks or
bans them or removes their messages; the staff is still told when one writes in the trap. It binds the bot only: a moderator
can still act on them with Discord's own menus.

## Arrivals

Off until `arrivals` in `bot.yaml` names a channel. Everyone who joins, but bots, is told of there with a picture: avatar,
name, how many members there are now, and since when the account exists. `arrivals.text` is what stands above it; the
mention in it notifies nobody. `arrivals.picture` is a PNG of 1000 by 320 to draw on in place of the bot's own; with one
that is missing or of another size, the bot does not start.

- It needs the Server Members intent in Discord's developer portal, and in the channel the permissions to see it, send
  messages and attach files.
- During a raid that the guard stopped it tells of nobody.
- Turn off Discord's own welcome messages in the server's settings, under System Messages, or both show.
- To see one without anybody joining, run it once for a user's id:
  `docker exec CONTAINER trv-discord /etc/trv-discord.yaml arrival USER_ID`.

## Tickets

Off until `tickets` in `bot.yaml` names a channel. Each button there opens a form, and the bot makes a private thread of
what was typed: its user sees it, and so does everyone who has Manage Threads in that channel. `tickets.alerts` is told, and
the roles of `tickets.ping` are notified. The button in the thread closes it, for its user and for the staff; closed
threads stay in Discord, locked.

- In the channel the bot needs to see it, send messages, make private threads, write in them and manage them. Everyone
  else needs to see it and write in threads, and nothing more.
- Post the buttons once with `docker exec CONTAINER trv-discord /etc/trv-discord.yaml tickets`, and again after a
  change of `tickets.kinds`; remove the old message by hand.
- The bot keeps the user and the kind of each open ticket in its state, not what was written.

## Closing posts

Off until `posts.close` in `bot.yaml` lists ids of forum tags, such as the one for a fix that was confirmed. The bot looks
every `posts.every_seconds` and closes each open post that has one of them, also those that got it while the bot was off.
It does not lock them: when someone writes in a closed post it opens again and stays open, until the tag is taken off and
given anew. Let only moderators give such a tag. The bot needs Manage Threads in the forum.

## Publishing announcements

Off until `publish.channels` in `bot.yaml` lists announcement channels. The bot looks every `publish.every_seconds` and
publishes each new message there, so that the servers which follow the channel get it; those written while the bot was off
follow when it is back. What stood in a channel before it was listed stays unpublished. Discord publishes at most 10
messages an hour in a channel, and the others then wait. The bot needs Send Messages and Manage Messages in the channels.

## A role for everyone

Off until `members` in `bot.yaml` names a `role`. The bot looks every `members.every_seconds` and gives it to each member
without it, those who were there before included. It leaves out bots, those in `discord.protected` and those who have not
accepted the server's rules yet. Who loses the role gets it again. The bot needs Manage Roles, a role of its own above this
one, and the Server Members Intent.

## A role for good reports

Off until `reporters` in `bot.yaml` names a `role`, a `forum`, its `tags` and a number of `posts`. The bot counts every
`reporters.every_seconds` how many posts of the forum with one of the tags each user wrote, open and closed ones, and gives
the role to those who have that many. It never takes the role away, so one given by hand stays; who has enough posts and
loses the role gets it again. It leaves out those in `discord.protected`. Let only moderators give the tags. The bot needs
Manage Roles and a role of its own above this one, in the forum to see the posts and their history, and the Server Members
Intent.

With `reporters.board` it also keeps one message in `board.channel` that shows who wrote the most of those posts, `places`
in all. Those with as many share a place, and who left the server is not on it. Give the board a channel in which only the
bot writes; there it needs to see the channel and its history and send messages with embeds. When its message is deleted,
it posts a new one.

`reporters.exploits` holds how many exploits a user reported, counted by hand: a user id in quotes and a number. The board
shows them after the posts, as in `4 | 8 ⭐`, and ranks by both together. Each counts for the role as a post does.

## Departures

Off until `departures` in `bot.yaml` names a channel, one that only the staff sees. It tells of everyone who is no longer
in the server, whether they left or were kicked or banned, since Discord sends the same event for all three. It needs
the Server Members intent too.

## The guard

Off until `guard` in `bot.yaml` names its parts. It tells `guard.channel` of all that it does.

| Part | What it does | Permissions |
|---|---|---|
| `honeypot` | Whoever writes in that channel is timed out for 28 days (`punish: timeout`), removed (`kick`) or banned (`ban`) | Moderate Members, Manage Messages; Ban Members for `kick` and `ban` |
| `spam` | Whoever writes in several channels within seconds is timed out | Moderate Members, Manage Messages |
| `raid` | When many join at once, nobody can join for `pause_minutes`, and those who did are timed out as long | Manage Server, Moderate Members |
| `young` | Tells the staff of a new member whose Discord account is only days old | |
| `nuke` | One of the staff who deletes channels or roles or kicks or bans members, `actions` in all within `seconds`, loses every role with a moderator's permission; a bot is kicked | View Audit Log, Manage Roles; Kick Members for bots |
| `invites` | Removes messages with an invite to a server that is neither this one nor in `allow`, also when it comes with an edit or a forward | Manage Messages |

- It removes what a caught user wrote in the last 10 minutes; with `kick` and `ban` Discord removes what it wrote in the
  last `delete_hours`.
- It leaves alone the owner, bots, everyone with a moderator's permission and the roles in `spare`, but tells the staff: a
  moderator who writes in the trap may have lost the account.
- For the honeypot make a channel in which everyone may write, say in its topic that nobody should, and turn off threads
  there. Its place in the list does not matter to a bot.
- `raid` and `young` need the Server Members intent in Discord's developer portal. Without it Discord closes the
  connection with code 4014 and the bot stops.
- `invites` needs the Message Content intent there as well, and only with it does the bot read what people write. It asks
  Discord where an invite leads, so new invites to an allowed server need no change. One that leads nowhere goes too.
  Names of threads and links of other sites that lead to an invite are not looked at.
- `nuke` counts what is done in Discord and with the bot's own `/kick` and `/ban`. It spares nobody but the owner and those
  in `discord.protected`; for them it only tells the staff. The message names the roles it took. It does not bring back what
  was deleted.
- Whom it held in a raid is forgotten when the bot restarts; their timeouts end by themselves.
- The bot's own role has to be above those of the people it acts against.

## Moderation

Off until `moderation.commands` in `bot.yaml` names them. Only the one who types a command sees its answer;
`moderation.channel` is told of each that did something, and Discord's audit log has who asked and why.

| Command | Permission of who types it |
|---|---|
| `/warn`, `/timeout`, `/untimeout`, `/history` | Moderate Members |
| `/kick` | Kick Members |
| `/ban`, `/unban` | Ban Members |
| `/purge` | Manage Messages |
| `/slowmode` | Manage Channels |
| `/lock`, `/unlock` | Manage Roles |
| `/raid` | Manage Server; to ban those held also Ban Members |

- The bot needs the same permissions, and a role above the user's. So does the one who types the command.
- `/history` shows the last cases of a user, the guard's too. The bot keeps 50 of each user in its state file.
- With `tell_user` one who is warned or timed out gets a message with the reason.
- `/purge` leaves pinned messages, and those older than 14 days.
- `/lock` keeps everyone from writing but the roles that the channel itself allows to, so moderators without such a rule
  cannot write there either. `/unlock` opens only what `/lock` closed.

## What `/status` tells

`discord.status_parts` in `bot.yaml` names the parts of the server's own status page that it shows: `game`, `sign_in`,
`downloads` and `mail`. trvd looks at them itself, so leave out one that trvd cannot reach from where it runs, or it always
reads as down.

## Limits

All commands together count as one address of the API, 60 requests a minute; the bot keeps an answer for a minute and takes
10 commands a minute from one user, but for the staff's. It mentions nobody, and shows names without their formatting.
