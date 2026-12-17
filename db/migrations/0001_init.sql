-- AIntegra v1 schema (PRD §14). Single default tenant at launch; RLS-ready via tenant_id (AC-6).
CREATE TABLE tenant (id text PRIMARY KEY, name text NOT NULL);
INSERT INTO tenant VALUES ('default', 'Default');

CREATE TABLE workflow (
  id text PRIMARY KEY, tenant_id text NOT NULL REFERENCES tenant, name text NOT NULL, description text NOT NULL DEFAULT '',
  draft jsonb NOT NULL, updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE workflow_version (
  workflow_id text NOT NULL REFERENCES workflow ON DELETE CASCADE, version int NOT NULL, hash text NOT NULL,
  doc jsonb NOT NULL, note text NOT NULL DEFAULT '', published_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (workflow_id, version)
);
-- published versions are immutable
CREATE FUNCTION forbid_update() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'immutable row'; END $$;
CREATE TRIGGER workflow_version_immutable BEFORE UPDATE ON workflow_version FOR EACH ROW EXECUTE FUNCTION forbid_update();

CREATE TABLE variable (
  id text PRIMARY KEY, tenant_id text NOT NULL REFERENCES tenant, name text NOT NULL, scope text NOT NULL DEFAULT 'global',
  secure boolean NOT NULL DEFAULT false, description text NOT NULL DEFAULT '',
  value jsonb,            -- plain values
  value_enc bytea,        -- secure values (envelope-encrypted; key from KMS/file)
  updated_at timestamptz NOT NULL DEFAULT now(), UNIQUE (tenant_id, scope, name)
);
CREATE TABLE deployment (
  id text PRIMARY KEY, workflow_id text NOT NULL REFERENCES workflow ON DELETE CASCADE, version int NOT NULL,
  env text NOT NULL, status text NOT NULL, route_bundle_hash text NOT NULL, deployed_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX one_active_deployment ON deployment (workflow_id, env) WHERE status = 'active';

CREATE TABLE execution (
  id text PRIMARY KEY, tenant_id text NOT NULL REFERENCES tenant, workflow_id text NOT NULL, version int NOT NULL, env text NOT NULL,
  trigger text NOT NULL, status text NOT NULL, mode text NOT NULL, correlation_id text NOT NULL, uses_mocks boolean NOT NULL DEFAULT false,
  started_at timestamptz NOT NULL, ended_at timestamptz, duration_ms bigint, input jsonb, output jsonb, error jsonb
);
CREATE INDEX execution_started ON execution (tenant_id, started_at DESC);
CREATE TABLE task_run (
  id text PRIMARY KEY, execution_id text NOT NULL REFERENCES execution ON DELETE CASCADE, parent_id text, node_id text NOT NULL,
  label text NOT NULL, agent_type text NOT NULL, iteration int, status text NOT NULL, attempt int NOT NULL DEFAULT 1, is_mock boolean NOT NULL DEFAULT false,
  started_at timestamptz, ended_at timestamptz, duration_ms bigint, offset_ms bigint, input jsonb, output jsonb, error jsonb
);
CREATE INDEX task_run_exec ON task_run (execution_id);
-- ordered per-execution event log: durable replay for SSE (AC-5)
CREATE TABLE task_event (
  execution_id text NOT NULL, seq bigint NOT NULL, ts timestamptz NOT NULL, task_run_id text, task_id text,
  level text NOT NULL, kind text NOT NULL, data jsonb NOT NULL, PRIMARY KEY (execution_id, seq)
);
-- durable work queue (FOR UPDATE SKIP LOCKED), used for async/scheduled executions
CREATE TABLE work_item (
  id bigserial PRIMARY KEY, execution_id text NOT NULL, payload jsonb NOT NULL, run_at timestamptz NOT NULL DEFAULT now(),
  locked_until timestamptz, attempts int NOT NULL DEFAULT 0
);
CREATE INDEX work_item_ready ON work_item (run_at) WHERE locked_until IS NULL;

CREATE TABLE audit_log (id bigserial PRIMARY KEY, ts timestamptz NOT NULL DEFAULT now(), actor text NOT NULL, action text NOT NULL, target text NOT NULL);
