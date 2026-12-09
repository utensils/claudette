-- When a factory run's agent last produced output (any stream event), so a
-- run that has gone quiet can be reported as silent. Written by the
-- supervisor from memory every tick, and stamped when a run starts or
-- resumes. NULL on rows from earlier releases: readers fall back to
-- `started_at`, then `created_at`.
ALTER TABLE factory_runs ADD COLUMN last_activity_at TEXT;
