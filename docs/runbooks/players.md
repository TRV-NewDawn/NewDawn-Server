# Playing on a LibreTRV server

A LibreTRV server runs its own account service. You start TRV from the server's launch kit and log
in through the game's usual login window; your first login signs you up. The kit passes the
server's address to the game on its command line. It changes no game file and no system setting,
and needs no administrator rights.

## Players

**First login: type a new username and password, then your invite code in the box.**

1. Get the kit and an invite code from the server's admin. Skip the code if the admin opened
   sign-up. An account from before the switch gets a setup code instead: it keeps your profile.
2. Start TRV with the kit:
   - Windows: double-click `libre-launch.bat`.
   - Linux (Steam's Proton): run `./libre-launch.sh`.

   The first start asks for the folder holding `Trove_x64.exe` (`Games/Trove/Live`) if it cannot
   find it, and remembers it.
3. In the game's login window type a new username (3 to 24 letters, digits, `_`, `-` or `.`)
   and a password (8 characters or more). The username is private: nobody sees it in game.
4. A box opens, asking "What would you like to be called?", with a note over it: "Welcome! Type
   the code you were given in this box." Type your code there (the box takes letters and digits
   only; leave out the dash) and press OK. A wrong code says so and the box stays; the fifth
   wrong one ends the login, and logging in again gives five more tries.
5. The box then says "Invite accepted! Now type the name you want in game." Type the name others
   will see in game (3 to 19 letters, digits or `_`). You then start in the tutorial. In
   OpenTRV a box asks after your choice of a class whether you have played Trove before: JOIN skips
   the tutorial and gives you what it would have. An account
   made on the web page needs neither: its In-Game Name was chosen there, so no box opens. If the
   admin approves each sign-up, the loading screen shows "Waiting for Session" after the code
   until the admin does; the box then asks your name.
6. You have 15 minutes from the first LOGIN to finish this; after that the username is free
   again and you start over. Next time, the window fills in your username: type your password
   and you are in.

With a setup code (an account from before the switch) the box takes the setup code, and you go
in as your old account, with its name and profile; your username and password are the ones you
just typed.

**Forgot your password?** Ask the admin for a reset code. Log in with your username and a new
password; the box asks for the reset code, and once you type it the new password is yours.

What the game shows:

- "Failed to connect to auth server": the password is wrong, or the username is taken by
  someone else, or does not fit the rules above. The game shows only this, also when the server
  is down, or when your address tried too many wrong passwords this minute or your login is
  locked for 15 minutes after ten wrong ones in a row. RETRY clears the form; CANCEL quits the
  game.
- "You are not authorized to play this game" under the form: the password is right, but the
  admin has denied the account.
- "The server encountered a problem while logging you in. Please try again.": the server
  refused the ticket, for example after 12 hours, after a password change or after a sign-up
  that took too long. Quit and start the game from the kit again.

**With the launcher instead of the kit:** the [LibreTRV launcher](https://github.com/AallynReed/NewDawn-Launcher)
asks for the same username and password, gets the server's game files when the admin serves them
(`launcher.files`), and starts the game already logged in. "Keep me signed in" lasts 30 days from
the last use; "Sign out everywhere" on the server's page and a new password end it. Its Account tab
does what the server's page does, after the password and the 2FA code; a kept sign-in alone does not
open it.

To change your password, use the server's page (the kit's `AUTH_URL`). It logs you out
everywhere.

**Something does not work?** In the LibreTRV launcher, Settings has "Report a problem". Write what happened; the launcher
shows its log and details, without login names and folder names of yours, and sends them only when you press Send. It names
no account. The same page later says whether the report is open or fixed, and what the admin answered.

## Admins

`./libretrv run` does the first three steps itself, and its trvctl is `./libretrv ctl`. For the
system service, `deploy/system-service.md` has the commands in order.

1. `trvd auth init` writes the ticket signing key and the key exchange's RSA key into
   `auth.secrets_dir`. Run it as trvd's user.
2. In trvd.yaml:
   - `auth.mode: libre`;
   - `listen.auth: [127.0.0.1:8791]`;
   - `auth.public_url: https://<host>`;
   - `auth.trusted_proxies: [127.0.0.1/32]` when a proxy fronts it;
   - `auth.key_exchange: require`.

   Put HTTPS in front of it with Caddy (`reverse_proxy 127.0.0.1:8791`) or `tailscale serve`.
   The client checks that the certificate names the host and nothing more. A certificate you make
   yourself must carry the host's name or IP in its subjectAltName (tested with the real client).
   On a LAN or a VPN, plain HTTP will do: the server's address there in `listen.auth`, and
   `auth.public_url: http://<address>:8791`.
3. `trvd auth kit --out DIR`, run as root or trvd's user, writes the kit: the two scripts,
   `libre-server.cfg` and, unless `auth.key_exchange` is off, `server.pem`. Hand the folder to your
   players, and write a new one when `auth.key_exchange` changes: off refuses the clients of a kit
   with `server.pem`.
4. Sign-up: `trvctl invite create --uses N --days D`; hand the code to the player (`--inviter
   ACCOUNT` counts its sign-ups toward that player's Refer-A-Friend badge). To let anyone in, set
   up the web page's mail server below and then `trvctl auth signup open`; `off` lets nobody new
   in. To hold each sign-up for your approval, add `--approval on` or set `auth.approval: true`; it
   shows in `trvctl account pending` as `signup-<id>`. A sign-up not finished within
   `auth.signup_window` (15 minutes) lapses and frees its username; `trvctl account list` shows
   one in progress as "(signing up)".

   trvd's web page (`auth.public_url`) takes sign-ups too, at `/join`, with `auth.web_signup: true`
   or `trvctl auth signup --web on`, and follows `trvctl auth signup` at once. Each new player there
   gives an email address and types back the 6-digit code mailed to it, so the page needs a mail
   server that works:

   ```
   trvctl auth mail set mail.example.org --from no-reply@example.org --username no-reply@example.org
   trvctl auth mail test you@example.org
   trvctl auth mail confirm 123456
   ```

   `set` reads the password from the standard input. `trvctl auth captcha set SITE_KEY` adds a
   Cloudflare Turnstile check to the form and reads its secret key the same way. The admin page has
   all of this as one window.

   By invite, players sign up in the game's login window or on the page. Open, they sign up on the
   page alone, and the login window takes only existing logins and setup codes. An address of the
   internet gets 10 sign-ups an hour. An email address belongs to one account and gets one code a
   minute and five a day; in all, 60 codes go out an hour and 200 a day. `trvctl account email
   ACCOUNT` shows the address of an account.
5. Accounts from before the switch keep their profiles: `trvctl account setup-code <account>`
   gives a one-use code that the player types in the box after a new username and password.
   `trvctl account password-reset <account>` gives the same kind of code for a forgotten
   password (one day by default). With the web page's sign-up on both also work at `/join`.
   A player whose account has an email address needs no code: once the mail server is tested and
   `auth.public_url` is set, `/forgot` mails its login name and a link that sets a new password for
   30 minutes. An address of the internet may ask 5 times an hour, an account gets 3 of these mails
   an hour and 6 a day, and all accounts together 60 an hour. A new password may be neither a common
   one nor close to the account's names, wherever it is set. The game's login window can only say that the
   login failed; trvd's log has the reason.

   A mail that nobody waits for (these links, and the ones that tell a player its password, 2FA,
   address or account changed) is kept in trvd's database and tried again for a day when the mail
   server does not take it. What became of each mail stays for 30 days, without its address or text.
   A player with an address also gets a mail when a device that trvd has not seen signs in to its account, at most 5 a
   day. The first device of an account is not told of. The link in it, "This wasn't me", asks once more and then signs
   everyone out, ends the password and asks for a new one; it works for 7 days. It also puts back the email address, and
   ends a 2FA and recovery codes, that were set from that device or one first seen after it, but nothing set from a
   device known from before. The mail goes to the address from before that sign-in. 2FA that was turned off stays off, and an
   account that a stranger asked to delete has to be kept by its player on the page. A browser is known by a cookie and
   any device by its address, which trvd keeps as a digest for `admin.address_days`; with 0 only browsers
   are told of, and never the launcher or the game's login window.
6. On the web page a player signs in with its login name and password. It sees its account, its devices
   (browsers, launchers and games, each with its own Sign out) and what happened to its security in the last year,
   signs out everywhere, changes its In-Game Name, its password and its email address,
   downloads its data and deletes its account: that takes its 2FA code when it has one, and the
   account goes 7 days later, unless the player presses "Keep my account" first. It cannot ask for it
   while a ban, mute or trade block is in force, and is not erased while it plays. The audit log has each change (`trvctl audit tail`).
   `trvctl auth revoke` and `trvctl account deny` end its sign-ins on the page too. Browsers keep
   that sign-in only over HTTPS. While the server's [HTTP API](../api.md) has apps, the page lists
   the ones the player allowed to read its data, and withdraws them.
7. `trvctl auth two-factor on` lets each player set up 2FA on its account page: after its password it
   then types a code from an authenticator app or from its mail, on the page, in the launcher or in
   the box that opens in the game. Setting it up gives eight recovery codes, each good once in place
   of a code. `trvctl account two-factor-off ACCOUNT` takes it away from a player who lost all of
   these. Off, passwords alone sign in and what the players set up is kept.
   With the feature `trusted_browsers` (and `devices`) a player may tick a box next to the code, and that browser
   signs in with the password alone for 30 days. The page lists such browsers among the devices and ends each there; a
   new password, a sign-out everywhere, `trvctl auth revoke` and turning 2FA off end them all.
   With the feature `passkeys` a player adds up to 10 passkeys on its account page and signs in there with a fingerprint,
   a face, a phone or a security key, without the password and the code. They belong to the host of `auth.public_url`:
   with another host none works any more. The page lists and removes them with the password, and its history has each
   change. A new password on the page and `trvctl auth revoke` keep them; a password set with a mailed link, with a setup
   code or after "This wasn't me" ends them all, so to lock a stranger out give the player a setup code. The game, the
   launcher and `trvctl` know no passkeys.
   With the feature `discord_connect` a player connects one Discord account on its account page, by Discord's own sign-in.
   trvd keeps the account's number and name and no token of Discord's. In Discord's developer portal add
   `auth.public_url` with `/discord/callback` after it to the app's redirects, put the app's client secret alone in a file
   that trvd can read, and name both in `discord` in `trvd.yaml`:

   ```yaml
   discord:
     application: "100000000000000001"
     secret_file: /etc/trvd/discord_client_secret
   ```

   The [Discord bot](discord-bot.md) then finds that player by itself in `/player` without a name, when `api.feed.app` is
   its app.
8. `trvctl server notice "Test phase: accounts may be wiped."` puts a notice on the web page's
   sign-in and sign-up pages at once, up to 500 characters on 6 lines, and `trvctl server notice
   --clear` takes it off. It survives a restart.

   `trvctl server page rules "$(cat rules.txt)"` sets the text of the page at `/rules`, and `privacy`
   and `terms` those at `/privacy` and `/terms`, up to 15000 characters each. `# ` starts a heading,
   `## ` a smaller one, `- ` a list item, and `[words](address)` is a link; nothing else is markup.
   A page with text is linked at the foot of the site and on the sign-up form. `--clear` takes it
   off, and `trvctl server pages` shows all three.

9. `trvctl mod watch` lists the players whose game did what a fair one does not, and those who
   logged in from an address of a banned player, for the last 7 days (`--days`). `trvctl mod watch
   PLAYER` shows each time. Strong: a move over 64 blocks past what the speed allows, or shots
   faster than any class fires. Medium: shorter moves past the speed, blocks out of reach, things
   not owned, too many abilities at once. Weak: events trvd cannot read, or impossible velocities.
   Lag and faults of trvd's own set some of these off, so trvd never kicks or bans for them: watch
   the player first. `trvctl mod review PLAYER cheating|harmless --note WHY` takes a player off the
   list until something new. `trvctl mod gains` lists who gained the most of an item from play
   beside what the others did. Signals are kept `admin.signal_days` (90), and moderators may use
   all of these. The admin page has them under Players, Watch.

10. With the feature `redeem_page` players redeem a code on the account page too, in the game or not. An account and an
    address may each try 20 in an hour.
11. With the feature `invite_links` each player makes a link on the account page. Who signs up on the website with it is
    its friend, as with an invite of `--inviter`; the link lets nobody in where sign-ups need a code.
    `trvctl invite reward PREFAB:COUNT --minutes 300 --mastery 20 --most 10` (or `--template KEY`) sets what the player
    gets in its Claims window for each friend, once that friend was in the game that long. trvd looks every 10 minutes.
    A friend who shares an address with the player or with another of its friends brings nothing, nor does it count
    toward the Refer-A-Friend badge, so it needs `admin.address_days` above 0. People of one household bring nothing
    either. It does not stop someone who uses a VPN or a phone's connection and lets the game stand open for the time
    set. `--clear` stops the rewards, and `trvctl invite reward` shows what is set and how many friends came.

A crash report from the game still goes to the game's own crash server, with the LibreTRV account
id as its user id.

### Bug reports

`trvctl mod bugs` lists what players sent from the launcher, `mod bug <id>` shows one with its log, and
`mod bug-set <id> fixed --answer '...'` tells the player. `mod bug-delete <id>` deletes one. The panel has the same under
Players, Bug reports. An address may send 5 in an hour, 500 are kept at once, and each goes after 180 days. The reports are
in the server's database and its backups, and hold what the player wrote as it is.
