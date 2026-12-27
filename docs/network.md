# The server list

With the feature `network_list` on, launchers show this server in their list. It needs the account site and its public address.

1. Turn on **Server list** under Server, Features.
2. Fill in Server, Server list and save. `trvctl server network` does the same.
3. New servers are looked at first. The page says when yours is listed.

The feature `launcher_colours` gives the launcher this server's two colours while it is picked: Access, Launcher, or
`trvctl server launcher-colours <accent> <main>`.

For pictures, put `logo.png` (square) and `banner.png` (4 times as wide as high) into the folder `network` beside the server's secrets. JPEG and WebP work too, up to 2 MiB each.

The server needs to reach the Network over https, and the Network needs to reach the account site.

## What is sent

Once a minute: the name, addresses, description, region, language, tags, the number of players and the room for them (0 for no limit), the game's build and the server's version. No player's name, account or address is sent.

The server makes a UUID and a secret key the first time that you save. The Network knows it by them. The key stays in the server's database, so a restored backup is still the same server. Do not run two servers from one database.

A build can name the Network that the form starts with: set `TRVD_NETWORK` to its address while it compiles.

## Network accounts

With the feature `network_accounts` on, players play with one account of the Network, and with nothing else. It needs the server list. This server's own sign-up closes, in the launcher, on the website and in the game, and its own login names start the game no more. The website's sign-in and password pages close too; the launcher opens the website signed in, for what it cannot do itself. All of this waits until the server list is set up.

1. The launcher asks the Network for a pass that only this server can use, once and within a minute.
2. The server asks the Network whose it is. The answer is an id that this server alone knows the player by. No address and no name comes with it.
3. A player who is new here may have a new account, under the rules of `auth.signup`, or connect the one they have by signing in to it once. Their characters stay.

A new account has no In-Game Name, so the game asks for one. Nobody knows its login name and password; a setup code (`trvctl account setup-code`) gives it ones of its own, for a player who lost their Network account: typed in the launcher, they give the account to a new one. The account page opens with the Network account too, which stands for the password there.

A denied or banned player stays so whichever way they sign in.

## Sign-up in the launcher

The feature `launcher_sign_up` lets players make an account of this server in the launcher, which sends it here and nowhere else. It follows the website's sign-up, and is open when that is. The launcher cannot show the human check, so the code by mail and the limits for each address have to do.
