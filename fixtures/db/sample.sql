CREATE TABLE authors (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE books (
    author_id INTEGER NOT NULL REFERENCES authors,
    edition INTEGER NOT NULL,
    title TEXT NOT NULL,
    note TEXT,
    cover BLOB,
    PRIMARY KEY (author_id, edition)
);

CREATE UNIQUE INDEX books_title_edition ON books (title, edition);
CREATE INDEX books_author ON books (author_id);

CREATE TABLE reviews (
    author_id INTEGER NOT NULL,
    edition INTEGER NOT NULL,
    body TEXT NOT NULL,
    FOREIGN KEY (author_id, edition) REFERENCES books (author_id, edition)
);

CREATE TABLE pending_imports (
    publisher_id INTEGER REFERENCES publishers (id)
);

CREATE VIEW catalog AS
SELECT books.title, authors.name, books.edition
FROM books JOIN authors ON books.author_id = authors.id;

INSERT INTO authors (id, name) VALUES (1, 'Avery Vale'), (2, 'Rowan Lee');
INSERT INTO books (author_id, edition, title, note, cover) VALUES
    (1, 1, 'Glass Harbor', NULL, X'000102'),
    (1, 2, 'Glass Harbor', '', X'FF'),
    (2, 1, 'Field Notes', 'Annotated', NULL);
INSERT INTO reviews (author_id, edition, body) VALUES (1, 1, 'First printing');
