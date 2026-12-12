-- What a derive says is missing (unit D1): the shapes of a derive whose
-- last step runs past its row budget, at a read cap of 1 (ten rows) or 2
-- (twenty), in the kernel's shapes scaled down.  `hook` is a merged name
-- (one symbol in many files, as init_module), `REG` a macro defined many
-- times in one header, `/k` a directory with a place in every file.
--
--   /k/hook.h (1)        declares hook (2001); no other function
--   /k/d1.c .. d11.c     each defines hook (2001 + n) and dN_fn (3000 + n,
--     (2 .. 12)          one symbol each); each hook refers to helper
--   /k/helper.c (13)     helper 40 (400), refers to hook
--   /k/regs.h (14)       REG 50 (macro), defined eleven times (5001..5011)
--   /k (9000)            a directory, a place in each file (900000 + file)
--
-- So hook has twelve instances, one symbol: past the budget of ten.  The
-- files are 10000 + their object id, instance id the same.
--
-- Symbol types: function 1, file 2, directory 4, macro 7.  Instance types:
-- definition 1, declaration 2, containment 5, source 6.

SET search_path TO index, public;

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-derive-outcomes'), 'hex'), 'root', TRUE);

INSERT INTO projects (id, project_name, root_path, root_layer_id)
VALUES (1, 'linux', '/linux', 1000001);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1,  1, 'k/hook.h',   '/k/hook.h',   'cc', 'h1'),
       (13, 1, 'k/helper.c', '/k/helper.c', 'cc', 'h13'),
       (14, 1, 'k/regs.h',   '/k/regs.h',   'cc', 'h14');
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
SELECT 1 + n, 1, 'k/d' || n || '.c', '/k/d' || n || '.c', 'cc', 'hd' || n
FROM generate_series(1, 11) AS n;

-- Files, and the directory over them.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE project_id = 1;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), 6 FROM objects WHERE project_id = 1;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (9000, '/k', 1, 4, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
SELECT 900000 + id, 9000, id, int4range(0, 100000), 5 FROM objects WHERE project_id = 1;

-- hook: a declaration in hook.h, a definition in each of d1..d11.c, each
-- referring to helper.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (20, 'hook',   1, 1, 1),
       (40, 'helper', 1, 1, 1),
       (50, 'REG',    1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
VALUES (2001, 20, 1, int4range(100, 120), 2),
       (400, 40, 13, int4range(100, 200), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
SELECT 2001 + n, 20, 1 + n, int4range(100, 200), 1 FROM generate_series(1, 11) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 40, 1 + n, int4range(150, 156) FROM generate_series(1, 11) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (20, 13, int4range(150, 154));

-- dN_fn: one function of its own in each d*.c.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 3000 + n, 'd' || n || '_fn', 1, 1, 1 FROM generate_series(1, 11) AS n;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
SELECT 3000 + n, 3000 + n, 1 + n, int4range(300, 400), 1 FROM generate_series(1, 11) AS n;

-- REG: eleven definitions in regs.h.
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, instance_type)
SELECT 5000 + n, 50, 14, int4range(100 * n, 100 * n + 50), 1 FROM generate_series(1, 11) AS n;

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
