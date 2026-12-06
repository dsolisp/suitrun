-- Speculative schema never read or written by the server (issue #28).
DROP TABLE IF EXISTS custom_field_values;
DROP TABLE IF EXISTS custom_fields;
DROP TABLE IF EXISTS result_defects;
DROP TABLE IF EXISTS project_memberships;
