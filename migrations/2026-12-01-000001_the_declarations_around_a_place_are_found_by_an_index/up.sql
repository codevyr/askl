-- The declarations around a place are found by an index.
--
-- A reference, or an instance, is a point in its object's depth-first
-- numbering, and the declarations around it are the intervals of that object
-- that hold the point:
--
--     d.object_id = p.object AND d.dfs_enter < p.dfs_enter AND p.dfs_enter < d.dfs_exit
--
-- (`index::db_diesel::fragments::contains`, `enclosing_join`).  About fifteen
-- reads ask it from the point: the parents of what a statement selects, the
-- probe's roles and walk, the containers, scope resolution.
--
-- `symbol_instances_object_dfs_idx` was `(object_id, dfs_enter)`.  Entered
-- from a point it bounds the scan from above only, so it returned every
-- declaration of the file that starts before the point, and each one's row
-- was fetched from the table to learn where it ends.  On the kernel index
-- (2026-12-01; median file 2 declarations, 1% at 779 or more, the largest
-- 194,446) the parents read of `macro { "task_struct" }` fetched 4.4 million
-- rows to keep 15,600: 276 of its 297 ms.  Over the 72 measured queries the
-- join took about 2.8 s of the 14.6 s warm total.
--
-- With `dfs_exit` a KEY column the upper bound is an index condition: the
-- scan still walks the file's earlier declarations, but in the index, one
-- tuple each, and fetches a row only for a declaration that holds the point.
-- (An INCLUDE column would not do: Postgres 16 tests an included column only
-- in an index-only scan, and these reads want the row.)  Measured warm on the
-- kernel index, on the same statements: the parents read of
-- `macro { "task_struct" }` 290 ms -> 75 ms, the probe roles of
-- `{ "task_struct" }` 248 -> 53 ms, the containers of `{ g"*lock*" }` (which
-- was read by `object_id` alone) 126 -> 15 ms.  A GiST index over the
-- interval, tried as well, was slower than this b-tree on every hot anchor
-- (per probe, a GiST descent costs more than a walk of the leaf pages) and
-- three times the size.
--
-- The new key starts with the old one, so it serves every read the old index
-- served, and `symbol_instances_object_id_idx (object_id)` too, which is a
-- prefix of both: the two are replaced by one.  That is one index fewer for
-- every row written (an upload inserts 10.7M rows on the kernel; ephemeral
-- layers insert and delete rows all the time): measured on a copy of the
-- kernel's rows, an upload's inserts took 15.4 s with the new index against
-- 21.0 s with the two old ones, and 1M ephemeral rows inserted and deleted
-- 5.4 s against 6.1 s.  Sizes on the kernel: the new index 413 MB, the two
-- old ones 347 + 187 MB.
--
-- Cost at boot: the index is built on the full table, under a lock that
-- holds writes (reads go on).  On the dev kernel index (10.7M rows) it took
-- about 4 s; the drops are immediate.

CREATE INDEX symbol_instances_object_dfs_span_idx
    ON index.symbol_instances (object_id, dfs_enter, dfs_exit);

DROP INDEX index.symbol_instances_object_dfs_idx;
DROP INDEX index.symbol_instances_object_id_idx;
