SET search_path TO index, public;

-- Exclusions read inside a listing (roadmap unit L2c).
--
-- `app.main` (10) calls nine functions: six in package `fmt`
-- (`fmt.Sprintf` 20, `fmt.Println` 30, `fmt.Errorf` 40, `fmt.Fprintf` 41,
-- `fmt.Sscanf` 42, `fmt.Print` 43), inserted first, and three of its own
-- (`app.run` 50, `app.stop` 60, `app.init` 80).  `app.run` calls
-- `fmt.Sprintf`.  Project `other` holds `other.Sprintf` (70), called by
-- nobody.
--
-- Under a read cap of 2 the listing of `app.main` reads at most three rows
-- and its probe resolves at most two: with `fmt` left out, three children
-- are left, so the probe is capped and the listing's own read decides what
-- is shown.  Read with the exclusion inside it, it shows the three; read
-- without, it spent its three rows on whatever came first.

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES
    (1000001, NULL, decode(md5('fixture-root-exclusions-app'), 'hex'), 'root', TRUE),
    (1000002, NULL, decode(md5('fixture-root-exclusions-other'), 'hex'), 'root', TRUE);

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES
    (1, 'app', '/app', 1000001, TRUE),
    (2, 'other', '/other', 1000002, TRUE);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1, 1, 'main.go', '/app/main.go', 'go', 'hm'),
       (2, 1, 'fmt/print.go', '/app/fmt/print.go', 'go', 'hf');

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (1, 'app.main', 1, 1, 1),
       (2, 'fmt.Sprintf', 1, 1, 1),
       (3, 'fmt.Println', 1, 1, 1),
       (4, 'fmt.Errorf', 1, 1, 1),
       (8, 'fmt.Fprintf', 1, 1, 1),
       (9, 'fmt.Sscanf', 1, 1, 1),
       (11, 'fmt.Print', 1, 1, 1),
       (5, 'app.run', 1, 1, 1),
       (6, 'app.stop', 1, 1, 1),
       (12, 'app.init', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10, 1, 1, int4range(100, 500), int4range(100, 500), 1),
       (20, 2, 2, int4range(10, 20), int4range(10, 20), 1),
       (30, 3, 2, int4range(30, 40), int4range(30, 40), 1),
       (40, 4, 2, int4range(50, 60), int4range(50, 60), 1),
       (41, 8, 2, int4range(70, 80), int4range(70, 80), 1),
       (42, 9, 2, int4range(90, 100), int4range(90, 100), 1),
       (43, 11, 2, int4range(110, 120), int4range(110, 120), 1),
       (50, 5, 1, int4range(600, 700), int4range(600, 700), 1),
       (60, 6, 1, int4range(800, 900), int4range(800, 900), 1),
       (80, 12, 1, int4range(1000, 1100), int4range(1000, 1100), 1);

INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (2, 1, int4range(110, 115)),
       (3, 1, int4range(120, 125)),
       (4, 1, int4range(130, 135)),
       (8, 1, int4range(150, 155)),
       (9, 1, int4range(160, 165)),
       (11, 1, int4range(170, 175)),
       (5, 1, int4range(180, 185)),
       (6, 1, int4range(190, 195)),
       (12, 1, int4range(200, 205)),
       (2, 1, int4range(610, 615));

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000002;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (3, 2, 'x.go', '/other/x.go', 'go', 'hx');

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (7, 'other.Sprintf', 2, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (70, 7, 3, int4range(10, 20), int4range(10, 20), 1);

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
