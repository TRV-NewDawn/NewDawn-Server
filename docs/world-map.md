# World map

With the feature `world_map` on, a live map shows one world: its biomes, its dungeons and whether they are cleared, and its
players. It needs the site and `auth.public_url`.

## For the admins

Worlds > a world > Map on the admin page, or `trvctl world map WORLD`, shows every player in the world. The roles that may
already see where a player is may see it: admins, moderators, event hosts and read-only admins. Looking wakes no world: a
world that is not open has no map.

## For everyone with a link

An admin or an event host makes a link for one world, there or with `trvctl world map-link WORLD --hours 6`. It works for 1 to
168 hours, and there are 20 links at most. Anyone who has it sees the map, without signing in. It stops within a
few seconds when it is ended (`trvctl world map-end ID`), when the world closes and when the feature is switched off. A world that opens again before the link's
end is shown again.

The public map names only the players who ticked "Show me on public maps" under Privacy on their account page, which is
off by default. All others are a number.

## What the server knows

- The biomes are those of the ground around the place where players arrive, as far as the game's own map lists dungeons
  from the start. The world goes on past it.
- The dungeons are the ones the game's map has from the start and those further out that players came near.
- "Cleared" counts since the world was opened. The server forgets it when the world closes.
- The hub, clubs and other worlds without such ground show only their players and the place where they arrive.

## What it costs

A world is asked at most once every 3 seconds however many look, and not at all while nobody does. The ground is drawn
once. A viewer is sent only what changed. An address may watch 4 maps at once, and 200 viewers may watch in all.
