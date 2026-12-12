-- Copies merged into a title (as versions) stayed in the search index as
-- titles of their own: the feed only ever removed deleted rows. The feed now
-- removes them too; forgetting where the item index got to rebuilds it once,
-- without the ones merged before (owner, 2026-12-11: duplicates in search).
DELETE FROM search_sync WHERE index_uid NOT LIKE '%\_people' ESCAPE '\';
