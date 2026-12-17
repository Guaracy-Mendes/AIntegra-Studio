CREATE TABLE catalog_version (
  id text NOT NULL, version int NOT NULL, uploaded_at timestamptz NOT NULL, hash text NOT NULL, catalog jsonb NOT NULL,
  PRIMARY KEY (id, version)
);
