-- Key to encrypt the attachments before uploading them to the S3 storage. It is here, in the
-- encrypted database, because without the database nobody knows which object is which either.
CREATE TABLE storage_key (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    secret TEXT NOT NULL
);
