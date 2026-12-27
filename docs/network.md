# The server list

With the feature `network_list` on, launchers show this server in their list. It needs the account site and its public address.

1. Turn on **Server list** under Server, Features.
2. Fill in Server, Server list and save. `trvctl server network` does the same.
3. New servers are looked at first. The page says when yours is listed.

For pictures, put `logo.png` (square) and `banner.png` (4 times as wide as high) into the folder `network` beside the server's secrets. JPEG and WebP work too, up to 2 MiB each.

The server needs to reach the Network over https, and the Network needs to reach the account site.

## What is sent

Once a minute: the name, addresses, description, region, language, tags, the number of players and the room for them, the game's build and the server's version. No player's name, account or address is sent.

The server makes a UUID and a secret key the first time that you save. The Network knows it by them. The key stays in the server's database, so a restored backup is still the same server. Do not run two servers from one database.

A build can name the Network that the form starts with: set `TRVD_NETWORK` to its address while it compiles.
