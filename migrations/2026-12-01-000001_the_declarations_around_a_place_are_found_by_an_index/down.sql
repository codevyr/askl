CREATE INDEX symbol_instances_object_id_idx ON index.symbol_instances (object_id);
CREATE INDEX symbol_instances_object_dfs_idx ON index.symbol_instances (object_id, dfs_enter);
DROP INDEX index.symbol_instances_object_dfs_span_idx;
