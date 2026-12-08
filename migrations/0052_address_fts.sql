DROP TRIGGER IF EXISTS index_search_addresses;
DROP TRIGGER IF EXISTS release_search_addresses;
DROP TABLE IF EXISTS address_search;
ALTER TABLE search_addresses RENAME TO previous_search_addresses;
CREATE TABLE search_addresses (
    id INTEGER PRIMARY KEY,
    original TEXT NOT NULL UNIQUE REFERENCES originals(id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    recipient TEXT NOT NULL
);
INSERT INTO search_addresses(original,sender,recipient)
    SELECT original,sender,recipient FROM previous_search_addresses;
DROP TABLE previous_search_addresses;
CREATE VIRTUAL TABLE address_search USING fts5(
    sender, recipient, content='search_addresses', content_rowid='id', tokenize='trigram'
);
CREATE TRIGGER index_search_addresses AFTER INSERT ON search_addresses BEGIN
    INSERT INTO address_search(rowid,sender,recipient) VALUES(new.id,new.sender,new.recipient);
END;
CREATE TRIGGER release_search_addresses AFTER DELETE ON search_addresses BEGIN
    INSERT INTO address_search(address_search,rowid,sender,recipient)
        VALUES('delete',old.id,old.sender,old.recipient);
END;
INSERT INTO address_search(address_search) VALUES('rebuild');
