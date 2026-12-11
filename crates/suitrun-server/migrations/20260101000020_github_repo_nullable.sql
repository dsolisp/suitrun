-- Allow clearing project github_repo to NULL (unset) via PUT.
ALTER TABLE projects
    ALTER COLUMN github_repo DROP NOT NULL,
    ALTER COLUMN github_repo DROP DEFAULT;

UPDATE projects SET github_repo = NULL WHERE github_repo = '';
