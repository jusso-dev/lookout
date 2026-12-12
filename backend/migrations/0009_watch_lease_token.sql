-- Claim token for watch leases (#224): only the worker holding the
-- current claim may renew the lease or write back check results.

ALTER TABLE watches
    ADD COLUMN lease_token uuid NULL;
