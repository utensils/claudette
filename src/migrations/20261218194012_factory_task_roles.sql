-- Optional per-task role overrides for deterministic state-machine scheduling.
-- When NULL, the state machine picks a role from the factory recipe based on task risk.
ALTER TABLE factory_tasks ADD COLUMN implement_role TEXT;
ALTER TABLE factory_tasks ADD COLUMN review_role TEXT;
