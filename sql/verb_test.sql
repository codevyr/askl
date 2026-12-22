SET search_path TO index, public;

-- Root layers for the fixture projects.  Persistent inserts inherit
-- layer via the column DEFAULT, switched per project section.
INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES
    (1000001, NULL, decode(md5('fixture-root-1'), 'hex'), 'root', TRUE),
    (1000002, NULL, decode(md5('fixture-root-2'), 'hex'), 'root', TRUE);

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES
    (1, 'test_project', '/test_project', 1000001, TRUE);

-- Project 1 section: symbols/instances/refs below inherit project 1's root layer.
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

-- directories table has been removed - directories are now symbols

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES
    (1, 1, 'main.c', '/main.c', 'cc', '');

-- Sentinel object for "/" directory
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (2, 1, '/', '/', 'directory', '');

-- File symbol (type=2)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (100, '/main.c', 1, 2, NULL);

-- Directory symbol (type=4)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (101, '/', 1, 4, NULL);

-- File instance
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1001, 100, 1, int4range(0, 1000), int4range(0, 1000), 6);

-- Directory self-instance on sentinel object
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1002, 101, 2, int4range(0, 0), 'empty'::int4range, 4);

-- Directory instance on /main.c for containment
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1003, 101, 1, int4range(0, 1000), int4range(0, 1000), 5);

-- Function symbols (type=1)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES
    (1, 'foo', 1, 1, 1),
    (2, 'foo.bar', 1, 1, 1),
    (3, 'foobar', 1, 1, 1),
    (4, 'tar', 1, 1, 1),
    (5, 'sort.IsSorted', 1, 1, 1),
    (6, 'sort.Sort', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES
    (91, 1, 1, int4range(910, 919), int4range(910, 919), 1),
    (92, 2, 1, int4range(920, 929), int4range(920, 929), 1),
    (93, 3, 1, int4range(930, 939), int4range(930, 939), 1),
    (94, 4, 1, int4range(940, 949), int4range(940, 949), 1),
    (95, 5, 1, int4range(950, 959), int4range(950, 959), 1),
    (96, 6, 1, int4range(960, 969), int4range(960, 969), 1);

INSERT INTO
    symbol_refs(to_symbol, from_object, from_offset_range)
VALUES
    (2, 1, int4range(911, 912)),
    (2, 1, int4range(912, 913)),
    (3, 1, int4range(921, 922)),
    (4, 1, int4range(922, 923));

-- Data symbols (type=6, global variables)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES
    (7, 'config.Debug', 1, 6, 2),
    (8, 'config.Port', 1, 6, 2);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES
    (97, 7, 1, int4range(970, 979), int4range(970, 979), 1),
    (98, 8, 1, int4range(980, 989), int4range(980, 989), 1);

-- Reference from function foo to data config.Debug
INSERT INTO symbol_refs(to_symbol, from_object, from_offset_range)
VALUES (7, 1, int4range(915, 916));

-- ============================================================================
-- Data inheritance pruning test data
-- Models: driver → id_table → {info_a, info_b} → {config_a, config_b} → {channels_a, channels_b}
-- Query: data inherit(type) "driver" {{{{"channels_a"}}}}
-- Expected: only the path driver → id_table → info_a → config_a → channels_a
-- ============================================================================

-- Data symbols (type=6): driver chain
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES
    (20, 'driver',     1, 6, 2),
    (21, 'id_table',   1, 6, 2),
    (22, 'info_a',     1, 6, 2),
    (23, 'info_b',     1, 6, 2),
    (24, 'config_a',   1, 6, 2),
    (25, 'config_b',   1, 6, 2),
    (26, 'channels_a', 1, 6, 2),
    (27, 'channels_b', 1, 6, 2);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES
    (200, 20, 1, int4range(100, 120), int4range(100, 120), 1),
    (210, 21, 1, int4range(200, 300), int4range(200, 300), 1),
    (220, 22, 1, int4range(300, 320), int4range(300, 320), 1),
    (230, 23, 1, int4range(320, 340), int4range(320, 340), 1),
    (240, 24, 1, int4range(340, 360), int4range(340, 360), 1),
    (250, 25, 1, int4range(360, 380), int4range(360, 380), 1),
    (260, 26, 1, int4range(380, 400), int4range(380, 400), 1),
    (270, 27, 1, int4range(400, 420), int4range(400, 420), 1);

-- driver refs id_table
INSERT INTO symbol_refs(to_symbol, from_object, from_offset_range)
VALUES (21, 1, int4range(110, 115));

-- id_table refs info_a AND info_b
INSERT INTO symbol_refs(to_symbol, from_object, from_offset_range)
VALUES
    (22, 1, int4range(210, 215)),
    (23, 1, int4range(220, 225));

-- info_a refs config_a, info_b refs config_b
INSERT INTO symbol_refs(to_symbol, from_object, from_offset_range)
VALUES
    (24, 1, int4range(310, 315)),
    (25, 1, int4range(330, 335));

-- config_a refs channels_a, config_b refs channels_b
INSERT INTO symbol_refs(to_symbol, from_object, from_offset_range)
VALUES
    (26, 1, int4range(350, 355)),
    (27, 1, int4range(370, 375));

-- ============================================================================
-- Multi-file loc test data
-- A second project with a file named main.c at a different path.
-- Both match the suffix "main.c" so loc("main.c", ...) should find both.
-- ============================================================================

-- Project 2 section: switch the layer DEFAULT to project 2's root layer.
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000002;

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES (2, 'test_project_2', '/test_project_2', 1000002, TRUE);

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (3, 2, 'main.c', '/src/main.c', 'cc', '');

-- File symbol for project 2's main.c (type=2)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (102, '/src/main.c', 2, 2, NULL);

-- File instance for project 2's main.c
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1004, 102, 3, int4range(0, 500), int4range(0, 500), 6);

-- File contents: both files have at least 2 lines so loc("main.c", "1") works.
INSERT INTO object_contents (object_id, content)
VALUES
    (1, E'int main() { return 0; }\nint foo() { return 1; }\n'),
    (3, E'void setup() {}\nvoid loop() {}\n');

-- Back to project 1: the wrap_loc fixture below attaches to object 1
-- (project 1), so switch the layer DEFAULT back.
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

-- ============================================================================
-- wrap_loc test fixture
-- A function whose body offset range strictly contains line 1 of object 1
-- (/main.c, content "int main() { return 0; }\nint foo() { return 1; }\n").
-- Line 1 occupies bytes 0..24; this function's body spans 0..50 so the
-- containment query will return wrap_loc_target as the has-parent of
-- loc("main.c", "1"). Used by `wrap_loc_yields_single_instance_and_parent_has_edge`.
-- ============================================================================

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (9, 'wrap_loc_target', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (99, 9, 1, int4range(0, 50), int4range(0, 50), 1);

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
