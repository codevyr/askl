CREATE INDEX symbol_instances_symbol_idx ON index.symbol_instances (symbol);
CREATE INDEX symbol_instances_instance_type_idx ON index.symbol_instances (instance_type);
DROP INDEX index.symbol_instances_symbol_type_layer_idx;
