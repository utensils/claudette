ALTER TABLE factories ADD COLUMN delivery_mode TEXT NOT NULL DEFAULT 'per_task_pr';
ALTER TABLE factories ADD COLUMN integration_branch TEXT;
ALTER TABLE factories ADD COLUMN pr_number INTEGER;
ALTER TABLE factories ADD COLUMN pr_url TEXT;
