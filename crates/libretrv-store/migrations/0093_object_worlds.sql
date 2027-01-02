-- Schema version 93: the world the item of a placed object was made in, for the ones that lead back to it (a Worldlink
-- Portal). None for every other. No reference: a portal outlives its world and leads nowhere then.
ALTER TABLE placed_objects ADD COLUMN made_in INTEGER;
