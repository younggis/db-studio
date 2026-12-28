CREATE TABLE IF NOT EXISTS bindings (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    source_ref TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    metadata TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    expires_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    state TEXT NOT NULL,
    plan_version INTEGER NOT NULL,
    plan_json TEXT NOT NULL,
    snapshot_json TEXT NOT NULL,
    last_seq INTEGER NOT NULL DEFAULT 0,
    pending_control TEXT,
    parent_run_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS attempts (
    run_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    state TEXT NOT NULL,
    effect TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    intent TEXT,
    receipt TEXT,
    error_json TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    PRIMARY KEY (run_id, step_id, attempt)
);

CREATE TABLE IF NOT EXISTS resources (
    run_id TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    owner TEXT NOT NULL,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    version INTEGER NOT NULL,
    completeness TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    private_binding_json TEXT NOT NULL,
    digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (run_id, resource_id)
);

CREATE TABLE IF NOT EXISTS edges (
    run_id TEXT NOT NULL,
    step_id TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    port TEXT NOT NULL,
    resource_id TEXT NOT NULL,
    direction TEXT NOT NULL,
    PRIMARY KEY (run_id, step_id, attempt, port, resource_id, direction)
);

CREATE TABLE IF NOT EXISTS checkpoints (
    run_id TEXT NOT NULL,
    id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    plan_version INTEGER NOT NULL,
    tool_version INTEGER NOT NULL,
    risk TEXT NOT NULL,
    digest TEXT NOT NULL,
    summary TEXT NOT NULL,
    decision TEXT,
    decided_at TEXT,
    PRIMARY KEY (run_id, id)
);

CREATE TABLE IF NOT EXISTS events (
    run_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    event_type TEXT NOT NULL,
    step_id TEXT,
    payload_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (run_id, seq)
);

CREATE TABLE IF NOT EXISTS commands (
    run_id TEXT NOT NULL,
    command_id TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    receipt_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (run_id, command_id)
);

CREATE INDEX IF NOT EXISTS idx_runs_owner ON runs(owner);
CREATE INDEX IF NOT EXISTS idx_events_run_seq ON events(run_id, seq);
CREATE INDEX IF NOT EXISTS idx_resources_run ON resources(run_id);
