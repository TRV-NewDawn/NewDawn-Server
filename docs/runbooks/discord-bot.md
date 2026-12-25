# The Discord bot

`trv-discord` answers slash commands in your Discord server and tells the staff what happens on the game server. It is a
program of its own (`crates/libretrv-discord`) and reads everything over the [HTTP API](../api.md): it has no way into
trvd's database, admin socket or files.

| Command | What it answers |
|---|---|
| `/player name` | A player whose profile is public; without a name your own, once linked |
| `/price item` | What the Marketplace asks for an item |
| `/event` | The events that are on or start within a week |
| `/top board` | The first ten of a leaderboard |
| `/link`, `/unlink` | Links your Discord account to your player, or ends that |

It connects to Discord's gateway itself, so it needs no open port and no address of its own on the internet. It asks for
no intents: it never sees what people write.

## Setting it up

1. In Discord's developer portal make an application with a bot. Leave every privileged intent off. Copy the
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

## Limits

All commands together count as one address of the API, 60 requests a minute; the bot keeps an answer for a minute and takes
10 commands a minute from one user. It mentions nobody, and shows names without their formatting.
