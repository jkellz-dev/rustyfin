-- How far each removals log (media_removals, people_removals) was pruned:
-- the newest pruned removal's transaction. A cursor whose snapshot started
-- at or before it may have missed a removal, so its reader starts over
-- (rustyfin-t88.3).
CREATE TABLE IF NOT EXISTS change_feed_horizon (
    feed TEXT PRIMARY KEY,
    pruned_xid xid8 NOT NULL
);
