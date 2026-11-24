# Database test fixture

`sample.sql` seeds a temporary SQLite file for the `tempest-db` integration
tests. It contains invented catalog records, primary and foreign keys,
unique and non-unique indexes, a view, binary values, and a nullable text
column with both NULL and empty string values.

`books` references `authors` without naming the target column. `reviews`
has a composite foreign key and no primary key. `pending_imports` is empty
and deliberately references an absent table.
