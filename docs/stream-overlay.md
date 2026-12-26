# Stream overlay

With the feature `stream_overlay` on, a player makes a link for OBS on the account page, under Stream overlay. The page behind
it has a transparent background and shows what the player ticked:

- the mastery level
- the highest power rank of the player's classes
- the rare drops of the last 6 hours, 5 at most, each with how long ago it was
- the running challenge or the next one, and the daily and weekly reset with how many contests end then

The player picks light or dark text and one of three sizes. A change reaches an open page within seconds, without adding it to
OBS again. It needs the site and `auth.public_url`.

## Who sees it

Anyone with the link, also when the player's profile is private: the player made the link. The page has no name, login name,
account number or address on it, and says nothing about whether or where the player plays. The rare drops do show when the
player played, and the form says so. The link has a random key. The player can replace it or end the overlay at any time;
it also stops when the account is banned, denied or deleted, or the feature is switched off.

An admin cannot see or make a player's link. The player's data download has the choices without the key.

## What it costs

An overlay is made at most every 10 seconds however often it is open, and only while it is. The page keeps one connection
and counts the timers down by itself. An address may have 4 overlays open at once, and 200 may be open in all.
