-- Files carried inside a video's container (fonts for ASS subtitles), served
-- at /Videos/{id}/{source}/Attachments/{index} (rustyfin-oa9.1).
CREATE TABLE IF NOT EXISTS media_attachments (
    item_id UUID NOT NULL REFERENCES media_items (id) ON DELETE CASCADE,
    attachment_index INT NOT NULL,
    codec TEXT,
    file_name TEXT,
    mime_type TEXT,
    PRIMARY KEY (item_id, attachment_index)
);

-- Items whose attachments were looked for (with or without any found), so
-- files probed before this existed are probed once more and no more.
CREATE TABLE IF NOT EXISTS media_attachments_checked (
    item_id UUID PRIMARY KEY REFERENCES media_items (id) ON DELETE CASCADE
);
