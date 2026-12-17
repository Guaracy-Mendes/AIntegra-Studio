-- Row-level security: several AIntegra instances (one per tenant, AINTEGRA_TENANT) can share a database.
-- Each connection sets `app.tenant`; rows of other tenants are invisible and cannot be written.
-- Tables without a tenant_id column get one that defaults to the connection's tenant.
ALTER TABLE deployment      ADD COLUMN tenant_id text NOT NULL DEFAULT coalesce(nullif(current_setting('app.tenant', true), ''), 'default') REFERENCES tenant;
ALTER TABLE audit_log       ADD COLUMN tenant_id text NOT NULL DEFAULT coalesce(nullif(current_setting('app.tenant', true), ''), 'default') REFERENCES tenant;
ALTER TABLE catalog_version ADD COLUMN tenant_id text NOT NULL DEFAULT coalesce(nullif(current_setting('app.tenant', true), ''), 'default') REFERENCES tenant;
ALTER TABLE work_item       ADD COLUMN tenant_id text NOT NULL DEFAULT coalesce(nullif(current_setting('app.tenant', true), ''), 'default') REFERENCES tenant;

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['workflow','variable','execution','deployment','audit_log','catalog_version','work_item'] LOOP
    EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
    EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
    EXECUTE format('CREATE POLICY tenant_isolation ON %I USING (tenant_id = current_setting(''app.tenant'', true)) WITH CHECK (tenant_id = current_setting(''app.tenant'', true))', t);
  END LOOP;
END $$;

-- children follow their parent
ALTER TABLE workflow_version ENABLE ROW LEVEL SECURITY;
ALTER TABLE workflow_version FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON workflow_version USING (EXISTS (SELECT 1 FROM workflow p WHERE p.id = workflow_id)) WITH CHECK (EXISTS (SELECT 1 FROM workflow p WHERE p.id = workflow_id));
ALTER TABLE task_run ENABLE ROW LEVEL SECURITY;
ALTER TABLE task_run FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON task_run USING (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id)) WITH CHECK (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id));
ALTER TABLE task_event ENABLE ROW LEVEL SECURITY;
ALTER TABLE task_event FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON task_event USING (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id)) WITH CHECK (EXISTS (SELECT 1 FROM execution p WHERE p.id = execution_id));
