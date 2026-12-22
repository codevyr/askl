-- An index states its bodies.
--
-- An instance's body is its content range (`symbol_instances.content_range`).
-- An indexer that records it for every instance that has a body says so in
-- its index (`Project.states_bodies` in `proto/index.proto`); then a missing
-- range means "no body" (a prototype, an `extern`, a comment).  An index that
-- does not say so -- one written before the field, or by an indexer that
-- records bodies for some kinds only -- leaves a missing range meaning
-- nothing, and an engine that read it as "no body" would answer wrongly about
-- code it was never told about.
--
-- A CLAIM OF THE INDEX, NOT AN OBSERVATION.  Unlike `states_roles` and its
-- neighbours (2026-11-22-000002), which ingest sets when it stores a row that
-- has the property, this is true only if the whole upload makes the claim:
-- the header that creates the project and every chunk that carries
-- instances.  One part that does not state it makes the project not state it.
--
-- Per project, because a project is one upload into one root layer.
--
-- Constant default: a catalogue change, no table rewrite.  FALSE means "the
-- index did not state it", and that is true of every project stored before
-- this column: no index uploaded before it could state it.
ALTER TABLE index.projects
    ADD COLUMN states_bodies BOOLEAN NOT NULL DEFAULT FALSE;

COMMENT ON COLUMN index.projects.states_bodies IS
    'Claimed by the whole upload (header and every chunk with instances): an instance of this project without a content_range has no body. False: the index did not state it, and a missing content_range says nothing.';
