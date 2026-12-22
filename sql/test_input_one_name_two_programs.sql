-- One name defined in two programs, only one of which makes a given call.
--
--     /a.c   main (instance 10) calls print_version
--     /b.c   main (instance 20) calls helper
--     /x.c   print_version (30), helper (40)
--
-- `main` is ONE symbol with two instances (C has one symbol per name).  The
-- reference to `print_version` is written inside instance 10 and nowhere
-- else, so the `main` of /b.c does not refer to it.
--
-- A symbol keeps its comments (unit BC):
--
--     /x.c   usage (50) calls helper; its comment (52) right above it
--     /x.h   usage's declaration (51)
--     /x.c   version_string (60) calls helper
--     /x.h   version_string's comment (61), in another file than its code
--
-- A comment (`documentation`, type 10) and a declaration have no content
-- range: they have no body.

SET search_path TO index, public;

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-one-name-two-programs'), 'hex'), 'root', TRUE);

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES (1, 'test_project', '/test_project', 1000001, TRUE);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1, 1, 'a.c', '/a.c', 'cc', 'ha'),
       (2, 1, 'b.c', '/b.c', 'cc', 'hb'),
       (3, 1, 'x.c', '/x.c', 'cc', 'hx'),
       (4, 1, 'x.h', '/x.h', 'cc', 'hh');

-- Files (type 2) and functions (type 1).
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (101, '/a.c', 1, 2, NULL),
       (102, '/b.c', 1, 2, NULL),
       (103, '/x.c', 1, 2, NULL),
       (104, '/x.h', 1, 2, NULL),
       (1, 'main',          1, 1, 1),
       (2, 'print_version', 1, 1, 1),
       (3, 'helper',        1, 1, 1),
       (4, 'usage',         1, 1, 1),
       (5, 'version_string', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (1001, 101, 1, int4range(0, 1000), int4range(0, 1000), 6),
       (1002, 102, 2, int4range(0, 1000), int4range(0, 1000), 6),
       (1003, 103, 3, int4range(0, 1000), int4range(0, 1000), 6),
       (10, 1, 1, int4range(100, 200), int4range(100, 200), 1),   -- main in /a.c
       (20, 1, 2, int4range(100, 200), int4range(100, 200), 1),   -- main in /b.c
       (30, 2, 3, int4range(100, 200), int4range(100, 200), 1),   -- print_version
       (40, 3, 3, int4range(300, 400), int4range(300, 400), 1),   -- helper
       (1004, 104, 4, int4range(0, 200), int4range(0, 200), 7),
       (50, 4, 3, int4range(500, 600), int4range(500, 600), 1),   -- usage
       (51, 4, 4, int4range(10, 40), NULL, 2),                    -- its declaration
       (52, 4, 3, int4range(450, 495), NULL, 10),                 -- its comment
       (60, 5, 3, int4range(700, 800), int4range(700, 800), 1),   -- version_string
       (61, 5, 4, int4range(100, 150), NULL, 10);                 -- its comment, in /x.h

INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (2, 1, int4range(110, 115)),   -- main of /a.c -> print_version
       (3, 2, int4range(110, 115)),   -- main of /b.c -> helper
       (3, 3, int4range(510, 515)),   -- usage -> helper
       (3, 3, int4range(710, 715));   -- version_string -> helper

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
