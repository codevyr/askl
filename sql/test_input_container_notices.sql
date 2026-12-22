-- A notice read from a container kept in part (unit F2): a module over two
-- files, each calling through a slot of its own.
--
-- Project `kp` -- its references state roles, and it has `holds` rows:
--
--     /k/a.c (1)    fa (func, 10) CALLs the slot `s1`; ga (func, 80)
--                   calls nothing.
--     /k/b.c (2)    fb (func, 20) CALLs the slot `s2`.
--     /k/ops.c (3)  ops (type, 30) with the fields s1 (40), which HOLDS
--                   `h1`, and s2 (50), which HOLDS `h2`; h1 (60) and h2
--                   (70) are functions nothing calls by name.
--     kmod (module 900): one thing in two places, 90001 over a.c and 90002
--                   over b.c.
--
-- So `mod("kmod") { func }` passes over both slots, and
-- `mod("kmod") { has func("ga") ; func }`, where the module keeps only the
-- place over a.c, is read from that place: at least `s1`.

SET search_path TO index, public;

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-container-notices'), 'hex'), 'root', TRUE);

-- What ingest would have observed (`projects.states_roles` and friends are
-- set by the upload; a fixture is not uploaded, so it says so itself).
INSERT INTO projects (id, project_name, root_path, root_layer_id, states_roles, has_declares, has_holds, states_bodies)
VALUES (1, 'kp', '/kp', 1000001, TRUE, FALSE, TRUE, TRUE);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1, 1, 'k/a.c',   '/k/a.c',   'cc', 'ka'),
       (2, 1, 'k/b.c',   '/k/b.c',   'cc', 'kb'),
       (3, 1, 'k/ops.c', '/k/ops.c', 'cc', 'ko');

-- Files: symbol and instance 10000 + the object (instance type 6, source).
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE project_id = 1;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE project_id = 1;

-- function 1, module 3, type 5, field 8
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (1,   'fa',   1, 1, 1),
       (2,   'fb',   1, 1, 1),
       (3,   'ops',  1, 5, 1),
       (4,   's1',   1, 8, 1),
       (5,   's2',   1, 8, 1),
       (6,   'h1',   1, 1, 1),
       (7,   'h2',   1, 1, 1),
       (8,   'ga',   1, 1, 1),
       (900, 'kmod', 1, 3, NULL);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (90001, 900, 1, int4range(0, 100000), int4range(0, 100000), 5),   -- kmod over a.c
       (90002, 900, 2, int4range(0, 100000), int4range(0, 100000), 5),   -- kmod over b.c
       (10, 1, 1, int4range(100, 200), int4range(100, 200), 1),         -- fa
       (80, 8, 1, int4range(300, 400), int4range(300, 400), 1),         -- ga
       (20, 2, 2, int4range(100, 200), int4range(100, 200), 1),         -- fb
       (30, 3, 3, int4range(1000, 1100), int4range(1000, 1100), 1),       -- ops
       (40, 4, 3, int4range(1010, 1020), int4range(1010, 1020), 1),       -- s1, inside ops
       (50, 5, 3, int4range(1030, 1040), int4range(1030, 1040), 1),       -- s2, inside ops
       (60, 6, 3, int4range(2000, 2100), int4range(2000, 2100), 1),       -- h1
       (70, 7, 3, int4range(2200, 2300), int4range(2200, 2300), 1);       -- h2

-- `ops->s1(x)` in fa and `ops->s2(x)` in fb, each a CALL.
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (4, 1, int4range(110, 114), 1),
       (5, 2, int4range(110, 114), 1);

-- On the slots' declarations: s1 holds h1, s2 holds h2 (relation 2).
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, relation)
VALUES (6, 3, int4range(1011, 1013), 2),
       (7, 3, int4range(1031, 1033), 2);

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
