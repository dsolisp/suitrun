-- Login matches lower(email); enforce uniqueness so fetch_optional cannot pick arbitrarily.
UPDATE users SET email = lower(email);
CREATE UNIQUE INDEX users_email_lower_uid ON users (lower(email));
