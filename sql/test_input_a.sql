SET search_path TO index, public;

-- Root layer for the fixture project.  Persistent inserts below inherit it
-- via the layer column DEFAULT.
INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-1'), 'hex'), 'root', TRUE);

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES (1, 'test_project', '/test_project', 1000001, TRUE);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

-- directories table has been removed - directories are now symbols

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1, 1, 'main.c', '/main.c', 'cc', '');

-- Sentinel object for "/" directory
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (2, 1, '/', '/', 'directory', '');

-- File symbol (type=2) for /main.c
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (100, '/main.c', 1, 2, NULL);

-- Directory symbol (type=4) for /
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (101, '/', 1, 4, NULL);

-- File symbol instance covering entire file
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1001, 100, 1, int4range(0, 10000), int4range(0, 10000), 6);

-- Directory self-instance on sentinel object
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1002, 101, 2, int4range(0, 0), 'empty'::int4range, 4);

-- Directory instance on /main.c for containment queries
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1003, 101, 1, int4range(0, 10000), int4range(0, 10000), 5);

-- Function symbols (type=1)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES
    (1,  'a',    1, 1, 1),
    (2,  'b',    1, 1, 1),
    (3,  'c',    1, 1, 1),
    (4,  'd',    1, 1, 1),
    (5,  'e',    1, 1, 1),
    (6,  'f',    1, 1, 1),
    (7,  'g',    1, 1, 1),
    (42, 'main', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES
    (91,  1,  1, int4range(910, 919), int4range(910, 919), 1),
    (92,  2,  1, int4range(920, 929), int4range(920, 929), 1),
    (93,  3,  1, int4range(930, 939), int4range(930, 939), 1),
    (94,  4,  1, int4range(940, 949), int4range(940, 949), 1),
    (95,  5,  1, int4range(950, 959), int4range(950, 959), 1),
    (96,  6,  1, int4range(960, 969), int4range(960, 969), 1),
    (97,  7,  1, int4range(970, 979), int4range(970, 979), 1),
    (942, 42, 1, int4range(9420, 9429), int4range(9420, 9429), 1);

INSERT INTO
    symbol_refs(to_symbol, from_object, from_offset_range)
VALUES
    (2, 1, int4range(911, 912)),
    (2, 1, int4range(912, 913)),
    (5, 1, int4range(941, 942)),
    (6, 1, int4range(942, 943)),
    (7, 1, int4range(961, 962)),
    (1, 1, int4range(9421, 9422)),
    (2, 1, int4range(9422, 9423));

-- main -> {a b}
-- a -> b
-- d -> {e f}
-- f -> g

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
