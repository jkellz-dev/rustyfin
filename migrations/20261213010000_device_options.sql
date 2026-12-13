-- A name an administrator gives a device (Jellyfin's Devices/Options
-- CustomName), shown instead of the name the device sent.
CREATE TABLE IF NOT EXISTS device_options (
    device_id TEXT PRIMARY KEY,
    custom_name TEXT
);
