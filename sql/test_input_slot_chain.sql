-- A chain of calls below a slot, for what a listing passes over when a core
-- of `some func` levels is read in stages.
--
-- Project `chain` -- its references state roles, and it has `holds` rows --
-- one file, /c.c:
--
--     top     (func)  CALLs `slot` and CALLs `a1` by name.
--     ops     (type)  a struct with one field, `slot`;
--     slot    (field) HOLDS `h1` and `h2`.
--     a1 -> a2 -> a3 -> a4 -> bottom   each CALLs the next (the chain the
--                                      answer lists);
--     h1 -> b2 -> b3 -> b4 -> bottom   each CALLs the next (the chain behind
--                                      the slot, which no answer lists);
--     h2      (func)  held, and calls nothing.
--
-- So `"top" { some func { some func { some func { some func { "bottom" } } } } }`
-- lists the `a` chain and passes `slot` over, whose `h1` leads to `bottom`
-- as well.

SET search_path TO index, public;

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-slot-chain'), 'hex'), 'root', TRUE);

-- What ingest would have observed (`projects.states_roles` and friends are
-- set by the upload; a fixture is not uploaded, so it says so itself).
INSERT INTO projects (id, project_name, root_path, root_layer_id, states_roles, has_declares, has_holds, states_bodies)
VALUES (1, 'chain', '/chain', 1000001, TRUE, FALSE, TRUE, TRUE);

ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1, 1, 'c.c', '/c.c', 'cc', 'hc');

-- function 1, type 5, field 8
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (1,  'top',    1, 1, 1),
       (2,  'ops',    1, 5, 1),
       (3,  'slot',   1, 8, 1),
       (4,  'a1',     1, 1, 1),
       (5,  'a2',     1, 1, 1),
       (6,  'a3',     1, 1, 1),
       (7,  'a4',     1, 1, 1),
       (8,  'h1',     1, 1, 1),
       (9,  'b2',     1, 1, 1),
       (10, 'b3',     1, 1, 1),
       (11, 'b4',     1, 1, 1),
       (12, 'h2',     1, 1, 1),
       (13, 'bottom', 1, 1, 1);

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10,  1,  1, int4range(100, 200), int4range(100, 200), 1),     -- top
       (20,  2,  1, int4range(1000, 1100), int4range(1000, 1100), 1),   -- ops
       (30,  3,  1, int4range(1010, 1020), int4range(1010, 1020), 1),   -- slot, inside ops
       (40,  4,  1, int4range(2000, 2100), int4range(2000, 2100), 1),   -- a1
       (50,  5,  1, int4range(2100, 2200), int4range(2100, 2200), 1),   -- a2
       (60,  6,  1, int4range(2200, 2300), int4range(2200, 2300), 1),   -- a3
       (70,  7,  1, int4range(2300, 2400), int4range(2300, 2400), 1),   -- a4
       (80,  8,  1, int4range(3000, 3100), int4range(3000, 3100), 1),   -- h1
       (90,  9,  1, int4range(3100, 3200), int4range(3100, 3200), 1),   -- b2
       (100, 10, 1, int4range(3200, 3300), int4range(3200, 3300), 1),   -- b3
       (110, 11, 1, int4range(3300, 3400), int4range(3300, 3400), 1),   -- b4
       (120, 12, 1, int4range(3400, 3500), int4range(3400, 3500), 1),   -- h2
       (130, 13, 1, int4range(4000, 4100), int4range(4000, 4100), 1);   -- bottom

-- Inside `top`: `ops->slot(x)` and `a1(x)`, each a CALL.
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (3, 1, int4range(110, 114), 1),
       (4, 1, int4range(120, 122), 1);

-- On `slot`'s declaration: the slot holds h1 and h2 (relation 2).
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, relation)
VALUES (8,  1, int4range(1011, 1013), 2),
       (12, 1, int4range(1014, 1016), 2);

-- The two chains, each a CALL inside the caller.
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (5,  1, int4range(2010, 2012), 1),   -- a1 calls a2
       (6,  1, int4range(2110, 2112), 1),   -- a2 calls a3
       (7,  1, int4range(2210, 2212), 1),   -- a3 calls a4
       (13, 1, int4range(2310, 2316), 1),   -- a4 calls bottom
       (9,  1, int4range(3010, 3012), 1),   -- h1 calls b2
       (10, 1, int4range(3110, 3112), 1),   -- b2 calls b3
       (11, 1, int4range(3210, 3212), 1),   -- b3 calls b4
       (13, 1, int4range(3310, 3316), 1);   -- b4 calls bottom

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
