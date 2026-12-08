CREATE TABLE search_documents(
    id INTEGER PRIMARY KEY,
    original TEXT NOT NULL UNIQUE REFERENCES originals(id) ON DELETE CASCADE,
    content TEXT NOT NULL
);
CREATE VIRTUAL TABLE message_search USING fts5(content, content='search_documents', content_rowid='id', tokenize='trigram');
CREATE TRIGGER index_search_document AFTER INSERT ON search_documents BEGIN
    INSERT INTO message_search(rowid,content) VALUES(new.id,new.content);
END;
CREATE TRIGGER release_search_document AFTER DELETE ON search_documents BEGIN
    INSERT INTO message_search(message_search,rowid,content) VALUES('delete',old.id,old.content);
END;
PRAGMA user_version=19;
