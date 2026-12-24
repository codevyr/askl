-- The thirty adversarial cases (`2-proposal-adversary.md`, Part 2), on a
-- project small enough to compute every answer by hand.
--
-- Two projects, because a role word answers by what the index it reads
-- STATES:
--
--   `linux` states no roles and no relations (as the dev kernel index
--           was when the cases were written: "no reference row states a
--           role").  It does state its bodies: the cases of `no` and of
--           the set steps turn on which of its instances have one, and
--           their notices must not be those of an index that never said.
--           Kernel names, scaled down so
--           that the cut cases run at a read cap of 8 (`CAP` in the tests):
--           a name with more referrers than the cap (kfree 24, mutex_lock
--           13, NULL 20), containers with more children than the cap
--           (/drivers, /mm), a symbol with more declarations than the cap
--           (init_module, 10), a macro with several definitions under the
--           cap (DRV_NAME, 6), a __weak/strong pair (hyperv_cleanup), and
--           functions declared in a header and defined in a .c file.
--   `ucx`   states roles (CALL 1, WRITE 2, TAKE 4, and references that state
--           nothing) and its bodies, and has a `declares` relation row:
--           the adversary's fixture R and the carried relationship cases.
--   Under /law, in `linux`: declarations and definitions in different
--           files, containers over several files, a macro name defined in
--           several files.  Described where it is inserted, at the end.
--
-- Symbol types: function 1, file 2, module 3, directory 4, type 5, data 6,
-- macro 7, field 8.  Instance types: definition 1, declaration 2,
-- containment 5 (a directory or a module over a file), source 6 (a file
-- over itself).
--
-- Bodies (`DECISIONS.md` §4j): in both projects every instance carries the
-- content range the indexers write: its extent for a definition, a file's
-- own row and a place (a containment row); none for a declaration.  The
-- rows the later cases turn on: vfs_read's definition 10 and
-- hyperv_cleanup's two definitions 200 and 201 have a body; the
-- declarations 11 (vfs_read), 41 (vfs_write), 202 (hyperv_cleanup) and
-- EXPORT_SYMBOL(vfs_fsync) 71 have none.  `__user` 23 (230) in compiler.h
-- is `#define __user` with nothing after it: its body is an EMPTY range,
-- and an empty range is a body.  No case names it.  The cases of the body
-- rule (prototypes that own lines, a header, a file nothing read, an empty
-- body that owns a line) are under /body, described where it is inserted.
--
-- Every file has a file symbol, id 10000 + its object id, instance id the
-- same.  A code symbol's instance id is its symbol id times ten (plus one,
-- two, ... for its further instances), except where noted.
--
-- ============================================================ linux
--
-- /fs/read_write.c (object 1)                      cases 4 5 6 9 10 15 16
--   vfs_read       1  def 10; declared in fs.h (11)        19 22 29
--                     refers to rw_verify_area, ret, f_pos; contains ret
--   ret            2  data, local to vfs_read (20)
--   rw_verify_area 3  def 30; refers to nothing
--   vfs_write      4  def 40; declared in fs.h (41); refers to
--                     rw_verify_area, kfree and ten data wdata_1..10
--   vfs_readv      5  def 50; refers to itself and iov
--   ksys_read      6  def 60; refers to vfs_read
--   vfs_fsync      7  def 70; refers to fsync_data; and EXPORT_SYMBOL
--                     (vfs_fsync): a declaration (71) that encloses a
--                     reference to vfs_fsync
--   What the file contains and nothing in it refers to: vfs_write,
--   ksys_read (vfs_read: ksys_read; rw_verify_area: vfs_read, vfs_write;
--   vfs_readv: itself; vfs_fsync: its EXPORT).
-- /include/fs.h (2)        the declarations of vfs_read and vfs_write
-- /fs/file_table.c (17)    f_pos 8, iov 9, fsync_data 12, wdata_1..10
--                          (201..210): data
--
-- /drivers/hv/hv_common.c (3)    hyperv_cleanup 20, the __weak default     9 23
--                                (200), refers to __weak
-- /arch/x86/hyperv/hv_init.c (4) hyperv_cleanup, the override (201),
--                                refers to hv_set_msr 21 (210)
-- /include/hyperv.h (5)          a declaration of hyperv_cleanup (202)
-- /include/compiler.h (6)        __weak 22, KBUILD_MODNAME 811,
--                                PCI_VENDOR_ID_INTEL 812, __user 23
--                                (empty): macros
--
-- /mm/slab.c (7)          kfree 13 (130)                          1 2 4-8 17
-- /include/mutex.h (9)    mutex_lock 14 (140), a macro                  19
-- /lib/users.c (10)       both_1..10 (301..310) refer to kfree and
--                         mutex_lock; kfree_only_1..3 (311..313) to kfree;
--                         mutex_only_1..3 (314..316) to mutex_lock
--   kfree's referrers: vfs_write, both_*, kfree_only_*, drv1..9_probe, m3:
--   24.  mutex_lock's: both_*, mutex_only_*: 13.  Both: both_1..10.
--
-- /mm/chain.c (8)         m1 501 -> m2 502 -> m3 503 -> kfree; and           17
--                         mm_f1..8 (511..518), which refer to nothing.
--                         /mm (9002) holds slab.c and chain.c: twelve
--                         functions.
--
-- /drivers/probes.c (11)  drv1_probe..drv20_probe (401..420): all refer   3 8
--                         to NULL; drv1..9 to kfree; drv10 to bd_1..3;   14 30
--                         drv11..20 to rd_1..10, one each.
--                         platform_driver 430 (type) with the field
--                         platform_driver.probe 431; drv_register 432
--                         refers to the field.
-- /include/stddef.h (13)  NULL 15, one definition (150), refers to
--                         __null_zero 16 (160)
-- /tools/stddef.h (14)    NULL, another definition (151), refers to
--                         __null_cast 17 (170)
-- /lib/p.c (15), /lib/q.c (16)  p_fn 601 refers to a_fn 602 and to the      18
--                         b_fn of q.c (605); the b_fn of p.c (604) refers
--                         to c_fn 603; the b_fn of q.c to nothing.
-- /init/main.c (12)       main 700 (7000)                                24
-- /lib/data.c (18)        rd_1..10 (1301..1310): data no driver defines   3
--
-- Ten driver files, /drivers/char/c1.c..c3.c (objects 101..103) and
-- /drivers/net/n1.c..n7.c (104..110):
--   init_module 800: a declaration in each (80000 + object), no         25
--                    definition: ten instances
--   DRV_NAME 810:    a definition in c1..c3 and n1..n3 (81000 + object):   26
--                    the one in c1.c refers to KBUILD_MODNAME and to
--                    PCI_VENDOR_ID_INTEL, the one in c2.c to KBUILD_MODNAME
--                    only, the one in n1.c to PCI_VENDOR_ID_INTEL only
--   hd_k:            data each file defines and no driver refers to      3
--                    (1000 + object; instance times ten)
--   bd_1..3:         data c1..c3 define and drv10_probe refers to
--                    (1201..1203)
--   /drivers (9001) holds hv_common.c, probes.c and the ten driver files:
--   the data it both contains and refers to are bd_1..3; it contains
--   thirteen data (hd_*, bd_*) and refers to thirteen (bd_*, rd_*).
--
-- ============================================================ ucx
--
-- /ucx/r.c (51)     fixture R.  `x` 2001 (a macro, 20010) refers to       11
--                   t1 2011 {CALL}, t2 2012 {}, t3 2013 {WRITE},          12
--                   t4 2014 {CALL} and {}; to t5 2015 not at all; and     13
--                   its invocation DECLARES t6 2016.  t1..t6 are data.
--                   As pairs: calls = T, U, F, T, -; writes = F, U, T, U.
-- /ucx/c27.c (53)   x27 2101 contains inner27 2102, which contains        27
--                   deeper27 2103.  x27 CALLs inner27; inner27 CALLs
--                   deeper27 and outer27 2104 (not contained).
-- /ucx/c28.c (54)   x28 2201 TAKEs w28 2202, CALLs c28 2203, names u28     28
--                   2204 (nothing stated); w28 TAKEs w28b 2205 and CALLs
--                   w28c 2206.
-- /ucx/main.c (52)  main 2700 (27000)                                    24

SET search_path TO index, public;

INSERT INTO layers (id, parent_id, hash, kind, populated)
OVERRIDING SYSTEM VALUE
VALUES (1000001, NULL, decode(md5('fixture-root-adversarial-linux'), 'hex'), 'root', TRUE),
       (1000002, NULL, decode(md5('fixture-root-adversarial-ucx'), 'hex'), 'root', TRUE);

-- What ingest would have observed (`projects.states_roles` and friends are
-- set by the upload; a fixture is not uploaded, so it says so itself).
INSERT INTO projects (id, project_name, root_path, root_layer_id, states_roles, has_declares, has_holds, states_bodies)
VALUES (1, 'linux', '/linux', 1000001, FALSE, FALSE, FALSE, TRUE),
       (2, 'ucx',   '/ucx',   1000002, TRUE,  TRUE,  FALSE, TRUE);

-- ================================================================ linux
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (1,  1, 'fs/read_write.c',            '/fs/read_write.c',            'cc', 'h1'),
       (2,  1, 'include/fs.h',               '/include/fs.h',               'cc', 'h2'),
       (3,  1, 'drivers/hv/hv_common.c',     '/drivers/hv/hv_common.c',     'cc', 'h3'),
       (4,  1, 'arch/x86/hyperv/hv_init.c',  '/arch/x86/hyperv/hv_init.c',  'cc', 'h4'),
       (5,  1, 'include/hyperv.h',           '/include/hyperv.h',           'cc', 'h5'),
       (6,  1, 'include/compiler.h',         '/include/compiler.h',         'cc', 'h6'),
       (7,  1, 'mm/slab.c',                  '/mm/slab.c',                  'cc', 'h7'),
       (8,  1, 'mm/chain.c',                 '/mm/chain.c',                 'cc', 'h8'),
       (9,  1, 'include/mutex.h',            '/include/mutex.h',            'cc', 'h9'),
       (10, 1, 'lib/users.c',                '/lib/users.c',                'cc', 'h10'),
       (11, 1, 'drivers/probes.c',           '/drivers/probes.c',           'cc', 'h11'),
       (12, 1, 'init/main.c',                '/init/main.c',                'cc', 'h12'),
       (13, 1, 'include/stddef.h',           '/include/stddef.h',           'cc', 'h13'),
       (14, 1, 'tools/stddef.h',             '/tools/stddef.h',             'cc', 'h14'),
       (15, 1, 'lib/p.c',                    '/lib/p.c',                    'cc', 'h15'),
       (16, 1, 'lib/q.c',                    '/lib/q.c',                    'cc', 'h16'),
       (17, 1, 'fs/file_table.c',            '/fs/file_table.c',            'cc', 'h17'),
       (18, 1, 'lib/data.c',                 '/lib/data.c',                 'cc', 'h18');
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
SELECT 100 + k, 1, 'drivers/char/c' || k || '.c', '/drivers/char/c' || k || '.c', 'cc', 'hc' || k
FROM generate_series(1, 3) AS k;
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
SELECT 103 + k, 1, 'drivers/net/n' || k || '.c', '/drivers/net/n' || k || '.c', 'cc', 'hn' || k
FROM generate_series(1, 7) AS k;

-- Files, and the two directories the cases ask about.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE project_id = 1;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE project_id = 1;

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (9001, '/drivers', 1, 4, NULL),
       (9002, '/mm',      1, 4, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 900000 + id, 9001, id, int4range(0, 100000), int4range(0, 100000), 5
FROM objects WHERE id = 3 OR id = 11 OR id BETWEEN 101 AND 110;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 910000 + id, 9002, id, int4range(0, 100000), int4range(0, 100000), 5
FROM objects WHERE id = 7 OR id = 8;

-- ------------------------------------------------ the names many refer to
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (13, 'kfree',      1, 1, 1),
       (14, 'mutex_lock', 1, 7, 1),
       (15, 'NULL',       1, 7, 1);

-- ------------------------------------------------ /fs/read_write.c and fs.h
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (1,  'vfs_read',       1, 1, 1),
       (2,  'ret',            1, 6, 1),
       (3,  'rw_verify_area', 1, 1, 1),
       (4,  'vfs_write',      1, 1, 1),
       (5,  'vfs_readv',      1, 1, 1),
       (6,  'ksys_read',      1, 1, 1),
       (7,  'vfs_fsync',      1, 1, 1),
       (8,  'f_pos',          1, 6, 1),
       (9,  'iov',            1, 6, 1),
       (12, 'fsync_data',     1, 6, 1);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 200 + i, 'wdata_' || i, 1, 6, 1 FROM generate_series(1, 10) AS i;

INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10, 1, 1, int4range(100, 300), int4range(100, 300), 1),     -- vfs_read
       (20, 2, 1, int4range(150, 160), int4range(150, 160), 1),     -- ret, inside vfs_read
       (30, 3, 1, int4range(400, 500), int4range(400, 500), 1),     -- rw_verify_area
       (40, 4, 1, int4range(700, 900), int4range(700, 900), 1),     -- vfs_write
       (50, 5, 1, int4range(1000, 1100), int4range(1000, 1100), 1),   -- vfs_readv
       (60, 6, 1, int4range(1200, 1300), int4range(1200, 1300), 1),   -- ksys_read
       (70, 7, 1, int4range(1400, 1500), int4range(1400, 1500), 1),   -- vfs_fsync
       (71, 7, 1, int4range(1600, 1630), NULL, 2),   -- EXPORT_SYMBOL(vfs_fsync)
       (11, 1, 2, int4range(100, 150), NULL, 2),     -- vfs_read, declared in fs.h
       (41, 4, 2, int4range(200, 250), NULL, 2),     -- vfs_write, declared in fs.h
       (80, 8, 17, int4range(100, 110), int4range(100, 110), 1),    -- f_pos
       (90, 9, 17, int4range(200, 210), int4range(200, 210), 1),    -- iov
       (120, 12, 17, int4range(300, 310), int4range(300, 310), 1);  -- fsync_data
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (200 + i) * 10, 200 + i, 17, int4range(1000 + i * 10, 1005 + i * 10), int4range(1000 + i * 10, 1005 + i * 10), 1
FROM generate_series(1, 10) AS i;

INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (3, 1, int4range(110, 115)),    -- vfs_read -> rw_verify_area
       (2, 1, int4range(170, 175)),    -- vfs_read -> ret
       (8, 1, int4range(180, 185)),    -- vfs_read -> f_pos
       (3, 1, int4range(710, 715)),    -- vfs_write -> rw_verify_area
       (13, 1, int4range(720, 725)),   -- vfs_write -> kfree
       (5, 1, int4range(1010, 1015)),  -- vfs_readv -> vfs_readv
       (9, 1, int4range(1020, 1025)),  -- vfs_readv -> iov
       (1, 1, int4range(1210, 1215)),  -- ksys_read -> vfs_read
       (12, 1, int4range(1410, 1415)), -- vfs_fsync -> fsync_data
       (7, 1, int4range(1610, 1620));  -- EXPORT_SYMBOL(vfs_fsync) -> vfs_fsync
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 200 + i, 1, int4range(730 + i * 10, 735 + i * 10)   -- vfs_write -> wdata_i
FROM generate_series(1, 10) AS i;

-- ------------------------------------------------ hyperv_cleanup
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (20, 'hyperv_cleanup', 1, 1, 1),
       (21, 'hv_set_msr',     1, 1, 1),
       (22, '__weak',         1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (200, 20, 3, int4range(100, 200), int4range(100, 200), 1),   -- the __weak default
       (201, 20, 4, int4range(100, 200), int4range(100, 200), 1),   -- the x86 override
       (202, 20, 5, int4range(100, 130), NULL, 2),   -- declared in hyperv.h
       (210, 21, 4, int4range(300, 400), int4range(300, 400), 1),   -- hv_set_msr
       (220, 22, 6, int4range(100, 110), int4range(100, 110), 1);   -- __weak

-- `#define __user` with nothing after it: a definition whose body is an
-- empty range (at its end, as the C indexer writes it), so a body.
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (23, '__user', 1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (230, 23, 6, int4range(400, 414), int4range(414, 414), 1);

INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (22, 3, int4range(105, 110)),   -- the default -> __weak
       (21, 4, int4range(110, 115));   -- the override -> hv_set_msr

-- ------------------------------------------------ kfree, mutex_lock, users
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (130, 13, 7, int4range(100, 200), int4range(100, 200), 1),
       (140, 14, 9, int4range(100, 150), int4range(100, 150), 1);

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 300 + i, 'both_' || i, 1, 1, 1 FROM generate_series(1, 10) AS i;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 310 + i, 'kfree_only_' || i, 1, 1, 1 FROM generate_series(1, 3) AS i;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 313 + i, 'mutex_only_' || i, 1, 1, 1 FROM generate_series(1, 3) AS i;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (300 + i) * 10, 300 + i, 10, int4range(i * 100, i * 100 + 50), int4range(i * 100, i * 100 + 50), 1
FROM generate_series(1, 16) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 13, 10, int4range(i * 100 + 10, i * 100 + 15) FROM generate_series(1, 13) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 14, 10, int4range(i * 100 + 20, i * 100 + 25)
FROM generate_series(1, 16) AS i WHERE i <= 10 OR i >= 14;

-- ------------------------------------------------ /mm/chain.c
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (501, 'm1', 1, 1, 1),
       (502, 'm2', 1, 1, 1),
       (503, 'm3', 1, 1, 1);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 510 + i, 'mm_f' || i, 1, 1, 1 FROM generate_series(1, 8) AS i;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (5010, 501, 8, int4range(100, 200), int4range(100, 200), 1),
       (5020, 502, 8, int4range(300, 400), int4range(300, 400), 1),
       (5030, 503, 8, int4range(500, 600), int4range(500, 600), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (510 + i) * 10, 510 + i, 8, int4range(1000 + i * 100, 1050 + i * 100), int4range(1000 + i * 100, 1050 + i * 100), 1
FROM generate_series(1, 8) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (502, 8, int4range(110, 115)),  -- m1 -> m2
       (503, 8, int4range(310, 315)),  -- m2 -> m3
       (13, 8, int4range(510, 515));   -- m3 -> kfree

-- ------------------------------------------------ case 18: p, a, two b, c
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (601, 'p_fn', 1, 1, 1),
       (602, 'a_fn', 1, 1, 1),
       (603, 'c_fn', 1, 1, 1),
       (604, 'b_fn', 1, 1, 1),
       (605, 'b_fn', 1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (6010, 601, 15, int4range(100, 200), int4range(100, 200), 1),
       (6020, 602, 15, int4range(300, 400), int4range(300, 400), 1),
       (6040, 604, 15, int4range(500, 600), int4range(500, 600), 1),
       (6030, 603, 15, int4range(700, 800), int4range(700, 800), 1),
       (6050, 605, 16, int4range(100, 200), int4range(100, 200), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (602, 15, int4range(110, 115)),   -- p_fn -> a_fn
       (605, 15, int4range(120, 125)),   -- p_fn -> the b_fn of q.c
       (603, 15, int4range(510, 515));   -- the b_fn of p.c -> c_fn

-- ------------------------------------------------ main
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (700, 'main', 1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (7000, 700, 12, int4range(100, 200), int4range(100, 200), 1);

-- ------------------------------------------------ the ten driver files
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (800, 'init_module',         1, 1, 1),
       (810, 'DRV_NAME',            1, 7, 1),
       (811, 'KBUILD_MODNAME',      1, 7, 1),
       (812, 'PCI_VENDOR_ID_INTEL', 1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (8110, 811, 6, int4range(200, 210), int4range(200, 210), 1),
       (8120, 812, 6, int4range(300, 310), int4range(300, 310), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 80000 + id, 800, id, int4range(100, 120), NULL, 2         -- init_module, declared
FROM objects WHERE id BETWEEN 101 AND 110;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 81000 + id, 810, id, int4range(200, 220), int4range(200, 220), 1         -- DRV_NAME, defined
FROM objects WHERE id BETWEEN 101 AND 106;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (811, 101, int4range(205, 208)),   -- DRV_NAME of c1.c -> KBUILD_MODNAME
       (812, 101, int4range(210, 213)),   -- ... and PCI_VENDOR_ID_INTEL
       (811, 102, int4range(205, 208)),   -- DRV_NAME of c2.c -> KBUILD_MODNAME
       (812, 104, int4range(210, 213));   -- DRV_NAME of n1.c -> PCI_VENDOR_ID_INTEL

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 1000 + id, 'hd_' || (id - 100), 1, 6, 1 FROM objects WHERE id BETWEEN 101 AND 110;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (1000 + id) * 10, 1000 + id, id, int4range(300, 310), int4range(300, 310), 1
FROM objects WHERE id BETWEEN 101 AND 110;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 1200 + j, 'bd_' || j, 1, 6, 1 FROM generate_series(1, 3) AS j;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (1200 + j) * 10, 1200 + j, 100 + j, int4range(400, 410), int4range(400, 410), 1
FROM generate_series(1, 3) AS j;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 1300 + i, 'rd_' || i, 1, 6, 1 FROM generate_series(1, 10) AS i;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (1300 + i) * 10, 1300 + i, 18, int4range(i * 100, i * 100 + 10), int4range(i * 100, i * 100 + 10), 1
FROM generate_series(1, 10) AS i;

-- ------------------------------------------------ NULL, two definitions
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (16, '__null_zero', 1, 7, 1),
       (17, '__null_cast', 1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (150, 15, 13, int4range(100, 120), int4range(100, 120), 1),
       (151, 15, 14, int4range(100, 120), int4range(100, 120), 1),
       (160, 16, 13, int4range(200, 210), int4range(200, 210), 1),
       (170, 17, 14, int4range(200, 210), int4range(200, 210), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (16, 13, int4range(105, 110)),
       (17, 14, int4range(105, 110));

-- ------------------------------------------------ /drivers/probes.c
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 400 + i, 'drv' || i || '_probe', 1, 1, 1 FROM generate_series(1, 20) AS i;
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (430, 'platform_driver',       1, 5, 1),
       (431, 'platform_driver.probe', 1, 8, 1),
       (432, 'drv_register',          1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (400 + i) * 10, 400 + i, 11, int4range(i * 100, i * 100 + 50), int4range(i * 100, i * 100 + 50), 1
FROM generate_series(1, 20) AS i;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (4300, 430, 11, int4range(3000, 3100), int4range(3000, 3100), 1),
       (4310, 431, 11, int4range(3010, 3020), int4range(3010, 3020), 1),   -- the field, inside its struct
       (4320, 432, 11, int4range(3200, 3300), int4range(3200, 3300), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 15, 11, int4range(i * 100 + 20, i * 100 + 25)          -- drv*_probe -> NULL
FROM generate_series(1, 20) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 13, 11, int4range(i * 100 + 10, i * 100 + 15)          -- drv1..9_probe -> kfree
FROM generate_series(1, 9) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 1200 + j, 11, int4range(1030 + j * 5, 1033 + j * 5)    -- drv10_probe -> bd_j
FROM generate_series(1, 3) AS j;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
SELECT 1300 + i - 10, 11, int4range(i * 100 + 30, i * 100 + 35)  -- drv11..20_probe -> rd_*
FROM generate_series(11, 20) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (431, 11, int4range(3210, 3215));                       -- drv_register -> the field

-- ================================================================ ucx
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000002;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (51, 2, 'r.c',    '/ucx/r.c',    'cc', 'u51'),
       (52, 2, 'main.c', '/ucx/main.c', 'cc', 'u52'),
       (53, 2, 'c27.c',  '/ucx/c27.c',  'cc', 'u53'),
       (54, 2, 'c28.c',  '/ucx/c28.c',  'cc', 'u54');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 2, 2, NULL FROM objects WHERE project_id = 2;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE project_id = 2;

-- ------------------------------------------------ fixture R
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (2001, 'x', 2, 7, 1);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 2010 + i, 't' || i, 2, 6, 1 FROM generate_series(1, 6) AS i;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (20010, 2001, 51, int4range(100, 300), int4range(100, 300), 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT (2010 + i) * 10, 2010 + i, 51, int4range(1000 + i * 100, 1010 + i * 100), int4range(1000 + i * 100, 1010 + i * 100), 1
FROM generate_series(1, 6) AS i;
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (2011, 51, int4range(110, 112), 1),   -- x -> t1  CALL
       (2012, 51, int4range(120, 122), 0),   -- x -> t2  nothing stated
       (2013, 51, int4range(130, 132), 2),   -- x -> t3  WRITE
       (2014, 51, int4range(140, 142), 1),   -- x -> t4  CALL
       (2014, 51, int4range(150, 152), 0);   -- x -> t4  nothing stated
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, relation)
VALUES (2016, 51, int4range(160, 162), 1);   -- x DECLARES t6

-- ------------------------------------------------ main
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (2700, 'main', 2, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (27000, 2700, 52, int4range(100, 200), int4range(100, 200), 1);

-- ------------------------------------------------ case 27
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (2101, 'x27',     2, 1, 1),
       (2102, 'inner27', 2, 1, 1),
       (2103, 'deeper27', 2, 1, 1),
       (2104, 'outer27', 2, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (21010, 2101, 53, int4range(100, 500), int4range(100, 500), 1),
       (21020, 2102, 53, int4range(200, 400), int4range(200, 400), 1),   -- inside x27
       (21030, 2103, 53, int4range(300, 350), int4range(300, 350), 1),   -- inside inner27
       (21040, 2104, 53, int4range(600, 700), int4range(600, 700), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (2102, 53, int4range(110, 115), 1),   -- x27 -> inner27      CALL
       (2103, 53, int4range(210, 215), 1),   -- inner27 -> deeper27 CALL
       (2104, 53, int4range(220, 225), 1);   -- inner27 -> outer27  CALL

-- ------------------------------------------------ case 28
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (2201, 'x28',  2, 1, 1),
       (2202, 'w28',  2, 1, 1),
       (2203, 'c28',  2, 1, 1),
       (2204, 'u28',  2, 1, 1),
       (2205, 'w28b', 2, 1, 1),
       (2206, 'w28c', 2, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (22010, 2201, 54, int4range(100, 200), int4range(100, 200), 1),
       (22020, 2202, 54, int4range(300, 400), int4range(300, 400), 1),
       (22030, 2203, 54, int4range(500, 550), int4range(500, 550), 1),
       (22040, 2204, 54, int4range(600, 650), int4range(600, 650), 1),
       (22050, 2205, 54, int4range(700, 750), int4range(700, 750), 1),
       (22060, 2206, 54, int4range(800, 850), int4range(800, 850), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (2202, 54, int4range(110, 112), 4),   -- x28 -> w28   TAKE
       (2203, 54, int4range(120, 122), 1),   -- x28 -> c28   CALL
       (2204, 54, int4range(130, 132), 0),   -- x28 -> u28   nothing stated
       (2205, 54, int4range(310, 312), 4),   -- w28 -> w28b  TAKE
       (2206, 54, int4range(320, 322), 1);   -- w28 -> w28c  CALL

-- ================================================================ /law
-- One thing per row, one thing per container (`DECISIONS.md` §4g): a
-- container's rows (instance type 5) are the places of one thing.  The
-- files lie under /law, in the `linux` project and its root layer (a layer
-- of its own would change the layer list every recorded query binds).
-- Every name is new, so no other query of this fixture sees them.
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000001;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000001;

INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (61, 1, 'inc/lw.h',         '/law/inc/lw.h',         'cc', 'l61'),
       (62, 1, 'core/lw_read.c',   '/law/core/lw_read.c',   'cc', 'l62'),
       (63, 1, 'core/lw_two_a.c',  '/law/core/lw_two_a.c',  'cc', 'l63'),
       (64, 1, 'drv/lw_two_b.c',   '/law/drv/lw_two_b.c',   'cc', 'l64'),
       (65, 1, 'gopkg/a.go',       '/law/gopkg/a.go',       'go', 'l65'),
       (66, 1, 'gopkg/b.go',       '/law/gopkg/b.go',       'go', 'l66');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE id BETWEEN 61 AND 66;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6 FROM objects WHERE id BETWEEN 61 AND 66;

-- Directories and modules: one row per file they hold, instance id the
-- symbol id times 100 plus the object.
--   /law/inc   3101  over lw.h
--   /law/core  3102  over lw_read.c and lw_two_a.c
--   /law/drv   3103  over lw_two_b.c
--   /law/gopkg 3104  over a.go and b.go
--   lwmod      3201  a C module over lw_read.c and lw_two_b.c (two dirs)
--   gopkg      3202  a Go package over a.go and b.go (with its dir)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (3101, '/law/inc',   1, 4, NULL),
       (3102, '/law/core',  1, 4, NULL),
       (3103, '/law/drv',   1, 4, NULL),
       (3104, '/law/gopkg', 1, 4, NULL),
       (3201, 'lwmod',      1, 3, NULL),
       (3202, 'gopkg',      1, 3, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (310161, 3101, 61, int4range(0, 100000), int4range(0, 100000), 5),
       (310262, 3102, 62, int4range(0, 100000), int4range(0, 100000), 5),
       (310263, 3102, 63, int4range(0, 100000), int4range(0, 100000), 5),
       (310364, 3103, 64, int4range(0, 100000), int4range(0, 100000), 5),
       (310465, 3104, 65, int4range(0, 100000), int4range(0, 100000), 5),
       (310466, 3104, 66, int4range(0, 100000), int4range(0, 100000), 5),
       (320162, 3201, 62, int4range(0, 100000), int4range(0, 100000), 5),
       (320164, 3201, 64, int4range(0, 100000), int4range(0, 100000), 5),
       (320265, 3202, 65, int4range(0, 100000), int4range(0, 100000), 5),
       (320266, 3202, 66, int4range(0, 100000), int4range(0, 100000), 5);

-- /law/inc/lw.h (61)          declares lw_read (30011) and lw_two (30021);
--                             defines the macro LW_T 3011 (30110)
-- /law/core/lw_read.c (62)    lw_read 3001 (30010) -> lw_check 3003 (30030)
--                             -> lw_deep 3004 (30040)
-- /law/core/lw_two_a.c (63)   lw_two 3002 (30020) -> lw_a 3005 (30050);
--                             lw_both 3007 (30070) -> lw_a and lw_b
-- /law/drv/lw_two_b.c (64)    lw_two (30022) -> lw_b 3006 (30060);
--                             lw_both (30071) refers to nothing
-- The macro LW_NAME 3010: one symbol, defined in lw_read.c (30100),
-- lw_two_a.c (30101, the one that names LW_T) and lw_two_b.c (30102).
-- /law/gopkg/a.go (65)        go_alpha 3021 (30210)
-- /law/gopkg/b.go (66)        go_beta 3022 (30220)
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (3001, 'lw_read',  1, 1, 1),
       (3002, 'lw_two',   1, 1, 1),
       (3003, 'lw_check', 1, 1, 1),
       (3004, 'lw_deep',  1, 1, 1),
       (3005, 'lw_a',     1, 1, 1),
       (3006, 'lw_b',     1, 1, 1),
       (3007, 'lw_both',  1, 1, 1),
       (3010, 'LW_NAME',  1, 7, 1),
       (3011, 'LW_T',     1, 7, 1),
       (3021, 'go_alpha', 1, 1, 1),
       (3022, 'go_beta',  1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (30011, 3001, 61, int4range(100, 130), NULL, 2),   -- lw_read, declared
       (30021, 3002, 61, int4range(200, 230), NULL, 2),   -- lw_two, declared
       (30110, 3011, 61, int4range(300, 310), int4range(300, 310), 1),   -- LW_T
       (30010, 3001, 62, int4range(100, 300), int4range(100, 300), 1),   -- lw_read
       (30030, 3003, 62, int4range(400, 500), int4range(400, 500), 1),   -- lw_check
       (30040, 3004, 62, int4range(600, 700), int4range(600, 700), 1),   -- lw_deep
       (30100, 3010, 62, int4range(800, 820), int4range(800, 820), 1),   -- LW_NAME
       (30020, 3002, 63, int4range(100, 200), int4range(100, 200), 1),   -- lw_two
       (30050, 3005, 63, int4range(300, 400), int4range(300, 400), 1),   -- lw_a
       (30070, 3007, 63, int4range(500, 600), int4range(500, 600), 1),   -- lw_both
       (30101, 3010, 63, int4range(800, 820), int4range(800, 820), 1),   -- LW_NAME
       (30022, 3002, 64, int4range(100, 200), int4range(100, 200), 1),   -- lw_two
       (30060, 3006, 64, int4range(300, 400), int4range(300, 400), 1),   -- lw_b
       (30071, 3007, 64, int4range(500, 600), int4range(500, 600), 1),   -- lw_both
       (30102, 3010, 64, int4range(800, 820), int4range(800, 820), 1),   -- LW_NAME
       (30210, 3021, 65, int4range(100, 200), int4range(100, 200), 1),   -- go_alpha
       (30220, 3022, 66, int4range(100, 200), int4range(100, 200), 1);   -- go_beta
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (3003, 62, int4range(110, 115)),   -- lw_read -> lw_check
       (3004, 62, int4range(410, 415)),   -- lw_check -> lw_deep
       (3005, 63, int4range(110, 115)),   -- lw_two of lw_two_a.c -> lw_a
       (3005, 63, int4range(510, 515)),   -- lw_both of lw_two_a.c -> lw_a
       (3006, 63, int4range(520, 525)),   -- ... and lw_b
       (3011, 63, int4range(805, 808)),   -- LW_NAME of lw_two_a.c -> LW_T
       (3006, 64, int4range(110, 115));   -- lw_two of lw_two_b.c -> lw_b

-- ================================================================ /body
-- The body rule (`DECISIONS.md` §4j: a line selects its parent only when
-- the instance at its parent end has a body), on prototypes that own lines.
-- In `linux`, under /body; every name is new, so no other query sees them.
--
-- /body/inc/bd.h (81)   bd_type 4002 (40020), a struct, defined
--                       bd_fn 4001, its prototype (40011) -> bd_type
--                       bd_ext 4004, a prototype (40041) -> bd_type; no
--                         definition anywhere
--                       bd_inline 4005 (40050), a static inline, defined
--                         -> bd_callee
--                       BD_EMPTY 4008 (40080), a macro whose body is an
--                         EMPTY range; its head names bd_type (a line, so
--                         that the empty range is asked)
-- /body/bd.c (82)       bd_fn (40010) -> bd_type, bd_callee
--                       bd_callee 4003 (40030)
--                       bd_user 4006 (40060) -> bd_ext
--                       bd_main 4007 (40070) -> bd_fn
-- /body/unbuilt.c (83)  a file git lists and no compilation opened: its
--                       own row has no content range.  It is given one
--                       line, to bd_type, which no indexer writes, so that
--                       the rule (not the absence of lines) is what keeps
--                       it from selecting.
-- /body 4100            a directory over the three files (4100 * 100 +
--                       object); its places have a body, the one over
--                       unbuilt.c too.
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (81, 1, 'inc/bd.h',  '/body/inc/bd.h',  'cc', 'b81'),
       (82, 1, 'bd.c',      '/body/bd.c',      'cc', 'b82'),
       (83, 1, 'unbuilt.c', '/body/unbuilt.c', 'cc', 'b83');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE id BETWEEN 81 AND 83;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10081, 10081, 81, int4range(0, 100000), int4range(0, 100000), 6),
       (10082, 10082, 82, int4range(0, 100000), int4range(0, 100000), 6),
       (10083, 10083, 83, int4range(0, 100000), NULL, 6);   -- not read
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (4100, '/body', 1, 4, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 410000 + id, 4100, id, int4range(0, 100000), int4range(0, 100000), 5
FROM objects WHERE id BETWEEN 81 AND 83;

INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (4001, 'bd_fn',     1, 1, 1),
       (4002, 'bd_type',   1, 5, 1),
       (4003, 'bd_callee', 1, 1, 1),
       (4004, 'bd_ext',    1, 1, 1),
       (4005, 'bd_inline', 1, 1, 1),
       (4006, 'bd_user',   1, 1, 1),
       (4007, 'bd_main',   1, 1, 1),
       (4008, 'BD_EMPTY',  1, 7, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (40020, 4002, 81, int4range(100, 200), int4range(100, 200), 1),   -- bd_type
       (40011, 4001, 81, int4range(300, 330), NULL, 2),                  -- bd_fn, declared
       (40041, 4004, 81, int4range(400, 430), NULL, 2),                  -- bd_ext, declared
       (40050, 4005, 81, int4range(500, 600), int4range(500, 600), 1),   -- bd_inline
       (40080, 4008, 81, int4range(700, 730), int4range(730, 730), 1),   -- BD_EMPTY
       (40010, 4001, 82, int4range(100, 200), int4range(100, 200), 1),   -- bd_fn
       (40030, 4003, 82, int4range(300, 400), int4range(300, 400), 1),   -- bd_callee
       (40060, 4006, 82, int4range(500, 600), int4range(500, 600), 1),   -- bd_user
       (40070, 4007, 82, int4range(700, 800), int4range(700, 800), 1);   -- bd_main
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (4002, 81, int4range(310, 317)),   -- the prototype of bd_fn -> bd_type
       (4002, 81, int4range(410, 417)),   -- the prototype of bd_ext -> bd_type
       (4003, 81, int4range(510, 519)),   -- bd_inline -> bd_callee
       (4002, 81, int4range(710, 717)),   -- BD_EMPTY -> bd_type
       (4002, 82, int4range(110, 117)),   -- bd_fn -> bd_type
       (4003, 82, int4range(120, 129)),   -- bd_fn -> bd_callee
       (4004, 82, int4range(510, 516)),   -- bd_user -> bd_ext
       (4001, 82, int4range(710, 715)),   -- bd_main -> bd_fn
       (4002, 83, int4range(10, 17));     -- in unbuilt.c -> bd_type

-- Under `symbol` the symbol is asked as a whole (`DECISIONS.md` §4j, unit
-- BS): a marked statement is asked when one instance of its symbol has a
-- body, and then the lines of all its instances count.  Two files under
-- /body, no directory place over them; every name is new.
--
-- /body/inc/bs.h (84)   bs_mutex 4011 (40110), a struct, defined
--                       BS_DEFINE_MUTEX 4012 (40120), a macro, defined; its
--                         text names bs_mutex
--                       bs_lock 4013, `extern struct bs_mutex bs_lock;`
--                         (40131), a declaration -> bs_mutex
--                       bs_ptype 4014 (40140), a struct, defined
--                       bs_proto 4015, its prototype (40151) -> bs_ptype
-- /body/bs.c (85)       bs_lock (40130), `BS_DEFINE_MUTEX(bs_lock)`: its
--                         definition owns a line to the macro only, not
--                         to bs_mutex (the `cgroup_mutex` shape)
--                       bs_proto (40150) -> bs_lock, not bs_ptype
--                       bs_plain 4016 (40160), `struct bs_mutex bs_plain;`,
--                         a variable defined with no macro -> bs_mutex
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (84, 1, 'inc/bs.h', '/body/inc/bs.h', 'cc', 'b84'),
       (85, 1, 'bs.c',     '/body/bs.c',     'cc', 'b85');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE id BETWEEN 84 AND 85;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10084, 10084, 84, int4range(0, 100000), int4range(0, 100000), 6),
       (10085, 10085, 85, int4range(0, 100000), int4range(0, 100000), 6);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (4011, 'bs_mutex',        1, 5, 1),
       (4012, 'BS_DEFINE_MUTEX', 1, 7, 1),
       (4013, 'bs_lock',         1, 6, 1),
       (4014, 'bs_ptype',        1, 5, 1),
       (4015, 'bs_proto',        1, 1, 1),
       (4016, 'bs_plain',        1, 6, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (40110, 4011, 84, int4range(100, 200), int4range(100, 200), 1),   -- bs_mutex
       (40120, 4012, 84, int4range(300, 400), int4range(300, 400), 1),   -- BS_DEFINE_MUTEX
       (40131, 4013, 84, int4range(500, 540), NULL, 2),                  -- bs_lock, extern
       (40140, 4014, 84, int4range(600, 700), int4range(600, 700), 1),   -- bs_ptype
       (40151, 4015, 84, int4range(800, 840), NULL, 2),                  -- bs_proto, declared
       (40130, 4013, 85, int4range(100, 140), int4range(100, 140), 1),   -- bs_lock
       (40150, 4015, 85, int4range(300, 400), int4range(300, 400), 1),   -- bs_proto
       (40160, 4016, 85, int4range(500, 540), int4range(500, 540), 1);   -- bs_plain
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (4011, 84, int4range(310, 318)),   -- BS_DEFINE_MUTEX's text -> bs_mutex
       (4011, 84, int4range(510, 518)),   -- the extern of bs_lock -> bs_mutex
       (4014, 84, int4range(810, 818)),   -- the prototype of bs_proto -> bs_ptype
       (4012, 85, int4range(100, 115)),   -- bs_lock's definition -> BS_DEFINE_MUTEX
       (4013, 85, int4range(310, 317)),   -- bs_proto -> bs_lock
       (4011, 85, int4range(510, 518));   -- bs_plain -> bs_mutex

-- ================================================================ /sn
-- Directories as the C indexer writes them (dev's `/linux/mm/kasan`): a
-- SENTINEL row on the directory's own object (instance type 4, an empty
-- range, an empty body), and a containment row over each file it holds.
-- In `linux`; every name is new.
--
-- /sn 4200        sentinel 420086 on /sn (86); places 420087, 420088
--   /sn/a.c (87)  sn_a 4210 (42100) -> sn_t
--   /sn/b.c (88)  sn_t 4211 (42110), sn_b 4212 (42120) -> nothing
-- /sn2 4201       sentinel 420189 on /sn2 (89); place 420190
--   /sn2/c.c (90) sn_c 4213 (42130) -> nothing
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (86, 1, 'sn',      '/sn',      'directory', ''),
       (87, 1, 'sn/a.c',  '/sn/a.c',  'cc', 's87'),
       (88, 1, 'sn/b.c',  '/sn/b.c',  'cc', 's88'),
       (89, 1, 'sn2',     '/sn2',     'directory', ''),
       (90, 1, 'sn2/c.c', '/sn2/c.c', 'cc', 's90');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
SELECT 10000 + id, filesystem_path, 1, 2, NULL FROM objects WHERE id IN (87, 88, 90);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
SELECT 10000 + id, 10000 + id, id, int4range(0, 100000), int4range(0, 100000), 6
FROM objects WHERE id IN (87, 88, 90);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (4200, '/sn',  1, 4, NULL),
       (4201, '/sn2', 1, 4, NULL),
       (4210, 'sn_a', 1, 1, 1),
       (4211, 'sn_t', 1, 1, 1),
       (4212, 'sn_b', 1, 1, 1),
       (4213, 'sn_c', 1, 1, 1);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (420086, 4200, 86, int4range(0, 0), 'empty'::int4range, 4),          -- /sn, sentinel
       (420087, 4200, 87, int4range(0, 100000), int4range(0, 100000), 5),
       (420088, 4200, 88, int4range(0, 100000), int4range(0, 100000), 5),
       (420189, 4201, 89, int4range(0, 0), 'empty'::int4range, 4),          -- /sn2, sentinel
       (420190, 4201, 90, int4range(0, 100000), int4range(0, 100000), 5),
       (42100, 4210, 87, int4range(100, 200), int4range(100, 200), 1),
       (42110, 4211, 88, int4range(100, 200), int4range(100, 200), 1),
       (42120, 4212, 88, int4range(300, 400), int4range(300, 400), 1),
       (42130, 4213, 90, int4range(100, 200), int4range(100, 200), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range)
VALUES (4211, 87, int4range(110, 114));   -- sn_a -> sn_t

-- ================================================================ /ucx/sys.c
-- What `no` did not test (roadmap unit NO3), in `ucx`, the project that
-- states roles.  Every name is new, so no other query sees them.
--
-- /ucx/sys.c (55)  __x64_sys_rd 2301 (23010) CALLs __se_sys_rd 2302
--                  (23020), a FOLDED function (the shape of
--                  `__x64_sys_read` -> `__se_sys_read`): its only callee.
--                  mac_user 2303 (23030) names the macro MAC_T 2304
--                  (23040), whose text CALLs mac_t 2305 (23050): it
--                  reaches mac_t only through a macro.  mac_user2 2306
--                  (23060) names the macro MAC_U 2307 (23070), whose text
--                  names MAC_T: two macro hops to mac_t.
ALTER TABLE symbols          ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_instances ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE symbol_refs      ALTER COLUMN layer SET DEFAULT 1000002;
ALTER TABLE objects          ALTER COLUMN layer SET DEFAULT 1000002;
INSERT INTO objects (id, project_id, module_path, filesystem_path, filetype, content_hash)
VALUES (55, 2, 'sys.c', '/ucx/sys.c', 'cc', 'u55');
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (10055, '/ucx/sys.c', 2, 2, NULL);
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (10055, 10055, 55, int4range(0, 100000), int4range(0, 100000), 6);
INSERT INTO symbols (id, name, project_id, symbol_type, symbol_scope)
VALUES (2301, '__x64_sys_rd', 2, 1, 1),
       (2302, '__se_sys_rd',  2, 1, 1),
       (2303, 'mac_user',     2, 1, 1),
       (2304, 'MAC_T',        2, 7, 1),
       (2305, 'mac_t',        2, 1, 1),
       (2306, 'mac_user2',    2, 1, 1),
       (2307, 'MAC_U',        2, 7, 1);
UPDATE symbols SET folded = TRUE WHERE id = 2302;
INSERT INTO symbol_instances (id, symbol, object_id, offset_range, content_range, instance_type)
VALUES (23010, 2301, 55, int4range(100, 200), int4range(100, 200), 1),
       (23020, 2302, 55, int4range(300, 400), int4range(300, 400), 1),
       (23030, 2303, 55, int4range(500, 600), int4range(500, 600), 1),
       (23040, 2304, 55, int4range(700, 800), int4range(700, 800), 1),
       (23050, 2305, 55, int4range(900, 1000), int4range(900, 1000), 1),
       (23060, 2306, 55, int4range(1100, 1200), int4range(1100, 1200), 1),
       (23070, 2307, 55, int4range(1300, 1400), int4range(1300, 1400), 1);
INSERT INTO symbol_refs (to_symbol, from_object, from_offset_range, roles)
VALUES (2302, 55, int4range(110, 122), 1),   -- __x64_sys_rd -> __se_sys_rd  CALL
       (2304, 55, int4range(510, 515), 0),   -- mac_user names MAC_T
       (2305, 55, int4range(710, 715), 1),   -- MAC_T's text -> mac_t        CALL
       (2307, 55, int4range(1110, 1115), 0), -- mac_user2 names MAC_U
       (2304, 55, int4range(1310, 1315), 0); -- MAC_U's text names MAC_T

ALTER TABLE symbols          ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_instances ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE symbol_refs      ALTER COLUMN layer DROP DEFAULT;
ALTER TABLE objects          ALTER COLUMN layer DROP DEFAULT;
