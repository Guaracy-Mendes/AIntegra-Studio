-- Connections manager (BE-95): reusable endpoints and credentials per connector, referenced by tasks as `connection: <name>`.
-- Secret settings are stored encrypted (AES-256-GCM, same key as secure variables).
CREATE TABLE connection (
  id text PRIMARY KEY,
  tenant_id text NOT NULL DEFAULT coalesce(nullif(current_setting('app.tenant', true), ''), 'default') REFERENCES tenant,
  name text NOT NULL, kind text NOT NULL DEFAULT 'generic', description text NOT NULL DEFAULT '',
  config jsonb NOT NULL DEFAULT '{}', secrets_enc bytea,
  updated_at timestamptz NOT NULL DEFAULT now(), UNIQUE (tenant_id, name)
);
ALTER TABLE connection ENABLE ROW LEVEL SECURITY;
ALTER TABLE connection FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON connection USING (tenant_id = current_setting('app.tenant', true)) WITH CHECK (tenant_id = current_setting('app.tenant', true));

-- Execution checkpoints (BE-5): where the top-level walk stands, encrypted because it holds unmasked data.
-- Running executions continue from here after a restart; failed ones can be re-run from the failed task.
CREATE TABLE checkpoint (
  execution_id text PRIMARY KEY REFERENCES execution ON DELETE CASCADE,
  data_enc bytea NOT NULL, updated_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE checkpoint ENABLE ROW LEVEL SECURITY;
ALTER TABLE checkpoint FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON checkpoint USING (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id)) WITH CHECK (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id));
