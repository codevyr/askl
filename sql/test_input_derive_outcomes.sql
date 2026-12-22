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

INSERT INTO projects (id, project_name, root_path, root_layer_id, states_bodies)
VALUES (1, 'linux', '/linux', 1000001, TRUE);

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
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE project_id = 1;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (9000, '/k', 1, 4, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 900000 + id, 9000, id, int4range(0, 100000), int4range(0, 100000), 5 FROM objects WHERE project_id = 1;

-- hook: a declaration in hook.h, a definition in each of d1..d11.c, each
-- referring to helper.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (20, 'hook',   1, 1, 1),
       (40, 'helper', 1, 1, 1),
       (50, 'REG',    1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (2001, 20, 1, int4range(100, 120), NULL, 2),
       (400, 40, 13, int4range(100, 200), int4range(100, 200), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 2001 + n, 20, 1 + n, int4range(100, 200), int4range(100, 200), 1 FROM generate_series(1, 11) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 40, 1 + n, int4range(150, 156) FROM generate_series(1, 11) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (20, 13, int4range(150, 154));

-- dN_fn: one function of its own in each d*.c.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 3000 + n, 'd' || n || '_fn', 1, 1, 1 FROM generate_series(1, 11) AS n;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 3000 + n, 3000 + n, 1 + n, int4range(300, 400), int4range(300, 400), 1 FROM generate_series(1, 11) AS n;

-- REG: eleven definitions in regs.h.
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 5000 + n, 50, 14, int4range(100 * n, 100 * n + 50), int4range(100 * n, 100 * n + 50), 1 FROM generate_series(1, 11) AS n;

-- /c (unit D2): a read past its row budget that must keep a row of every
-- symbol it counts.  tiny_X is one macro defined once (in tiny.h), BIG_X
-- one macro defined twenty-five times (in big.h): at a read cap of 2 (a
-- budget of twenty rows) the two symbols fit the cap and BIG_X alone fills
-- the budget.  tiny_X is written first.
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (15, 1, 'c/tiny.h', '/c/tiny.h', 'cc', 'h15'),
       (16, 1, 'c/big.h',  '/c/big.h',  'cc', 'h16');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (10015, '/c/tiny.h', 1, 2, NULL),
       (10016, '/c/big.h',  1, 2, NULL),
       (61, 'tiny_X', 1, 7, 1),
       (60, 'BIG_X',  1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10015, 10015, 15, int4range(0, 100000), int4range(0, 100000), 6),
       (10016, 10016, 16, int4range(0, 100000), int4range(0, 100000), 6);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 6000 + n, 60, 16, int4range(100 * n, 100 * n + 50), int4range(100 * n, 100 * n + 50), 1 FROM generate_series(1, 25) AS n;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (6100, 61, 15, int4range(100, 150), int4range(100, 150), 1);

-- /m (unit D2, the order made adversarial): BIG_M is one macro defined
-- forty times in big.h (written first), tiny_a, tiny_b and tiny_c one
-- macro each.  mix1.h .. mix3.h each define BIG_M once more and one tiny
-- macro; uses_m (in uses.c) refers to BIG_M, tiny_a and tiny_b.  At a read
-- cap of 3 (a budget of thirty rows) BIG_M alone fills the budget.
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (20, 1, 'm/big.h',  '/m/big.h',  'cc', 'h20'),
       (21, 1, 'm/mix1.h', '/m/mix1.h', 'cc', 'h21'),
       (22, 1, 'm/mix2.h', '/m/mix2.h', 'cc', 'h22'),
       (23, 1, 'm/mix3.h', '/m/mix3.h', 'cc', 'h23'),
       (24, 1, 'm/uses.c', '/m/uses.c', 'cc', 'h24');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE id BETWEEN 20 AND 24;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE id BETWEEN 20 AND 24;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (70, 'BIG_M',  1, 7, 1),
       (71, 'tiny_a', 1, 7, 1),
       (72, 'tiny_b', 1, 7, 1),
       (73, 'tiny_c', 1, 7, 1),
       (74, 'uses_m', 1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 7000 + n, 70, 20, int4range(100 * n, 100 * n + 50), int4range(100 * n, 100 * n + 50), 1 FROM generate_series(1, 40) AS n;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 7100 + k, 70, 20 + k, int4range(100, 150), int4range(100, 150), 1 FROM generate_series(1, 3) AS k;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 7200 + k, 70 + k, 20 + k, int4range(200, 250), int4range(200, 250), 1 FROM generate_series(1, 3) AS k;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (7400, 74, 24, int4range(100, 200), int4range(100, 200), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (70, 24, int4range(110, 115)),
       (71, 24, int4range(120, 125)),
       (72, 24, int4range(130, 135));

-- /h (unit H1, a look past the budget has a budget): BULK is one macro
-- defined twenty-five times in bulk.h, each definition referring to
-- bulk_target; bulk_user (in bulk.c) refers to BULK.  At a read cap of 1
-- (a budget of ten rows, a look of twenty) every read of BULK's rows runs
-- past its budget with one symbol, and the look past it runs out before
-- the twenty-fifth row: the read says "at least".  At a read cap of 2 (a
-- budget of twenty, a look of forty) the look reads every row and settles
-- it: "the 1 symbol … is here".  No name here has an `i` or ends in `_x`,
-- so the globs of /c and /m do not reach it.
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (30, 1, 'h/bulk.h', '/h/bulk.h', 'cc', 'h30'),
       (31, 1, 'h/bulk.c', '/h/bulk.c', 'cc', 'h31');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (10030, '/h/bulk.h', 1, 2, NULL),
       (10031, '/h/bulk.c', 1, 2, NULL),
       (80, 'BULK',        1, 7, 1),
       (81, 'bulk_target', 1, 1, 1),
       (82, 'bulk_user',   1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10030, 10030, 30, int4range(0, 100000), int4range(0, 100000), 6),
       (10031, 10031, 31, int4range(0, 100000), int4range(0, 100000), 6),
       (8100, 81, 31, int4range(100, 200), int4range(100, 200), 1),
       (8200, 82, 31, int4range(300, 400), int4range(300, 400), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 8000 + n, 80, 30, int4range(100 * n, 100 * n + 50), int4range(100 * n, 100 * n + 50), 1 FROM generate_series(1, 25) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 81, 30, int4range(100 * n + 10, 100 * n + 15) FROM generate_series(1, 25) AS n;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (80, 31, int4range(310, 315));

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
