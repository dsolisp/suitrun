-- CSRF tokens were never validated (bearer auth). Drop the unused column.
ALTER TABLE sessions DROP COLUMN csrf_token;
