-- Login matches lower(email); enforce uniqueness so fetch_optional cannot pick arbitrarily.
-- Do not rewrite stored emails here: conflicting case-duplicates must be merged/renamed first.
DO $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM users GROUP BY lower(email) HAVING count(*) > 1
  ) THEN
    RAISE EXCEPTION
      'users has case-duplicate emails; merge or rename conflicting rows, then restart (see docs/deployment.md)';
  END IF;
END $$;
CREATE UNIQUE INDEX users_email_lower_uid ON users (lower(email));
