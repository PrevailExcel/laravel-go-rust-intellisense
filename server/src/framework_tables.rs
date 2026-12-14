//! Tables that framework helpers create in migrations, read from the
//! framework sources (go.laravel.com and laravel-rust v0.3). Go calls
//! `cache.CreateTables(ctx)`; Rust uses `laravel::cache::tables!()`.

/// `(helper, [(table, columns)])`. Helper keys: `session`, `cache`, `queue`,
/// `feature`, `workflow`.
pub fn tables(helper: &str) -> &'static [(&'static str, &'static [&'static str])] {
    match helper {
        "session" => &[(
            "sessions",
            &[
                "id",
                "user_id",
                "ip_address",
                "user_agent",
                "payload",
                "last_activity",
            ],
        )],
        "cache" => &[
            ("cache", &["key", "value", "expiration"]),
            ("cache_locks", &["key", "owner", "expiration"]),
        ],
        "queue" => &[
            (
                "jobs",
                &[
                    "id",
                    "queue",
                    "payload",
                    "attempts",
                    "reserved_at",
                    "available_at",
                    "created_at",
                ],
            ),
            (
                "failed_jobs",
                &[
                    "id",
                    "job_id",
                    "connection",
                    "queue",
                    "payload",
                    "error",
                    "failed_at",
                ],
            ),
            (
                "job_batches",
                &[
                    "id",
                    "name",
                    "total_jobs",
                    "pending_jobs",
                    "failed_jobs",
                    "options",
                    "created_at",
                    "cancelled_at",
                    "finished_at",
                ],
            ),
            ("job_batch_jobs", &["batch_id", "job_id", "status"]),
        ],
        "feature" => &[(
            "features",
            &["id", "name", "scope", "value", "created_at", "updated_at"],
        )],
        "workflow" => &[
            (
                "workflow_runs",
                &[
                    "id",
                    "workflow",
                    "input",
                    "context",
                    "connection",
                    "queue",
                    "status",
                    "output",
                    "error",
                    "wake_at",
                    "leased_until",
                    "lease_token",
                    "created_at",
                    "finished_at",
                    "unique_key",
                    "purge_data",
                ],
            ),
            (
                "workflow_steps",
                &[
                    "id",
                    "run_id",
                    "kind",
                    "name",
                    "status",
                    "tries",
                    "output",
                    "error",
                    "wake_at",
                    "started_at",
                    "finished_at",
                ],
            ),
            (
                "workflow_waits",
                &["token", "run_id", "number", "resumed_at"],
            ),
            (
                "workflow_resumes",
                &["run_id", "token", "number", "value", "created_at"],
            ),
            ("workflow_attributes", &["run_id", "name", "value"]),
        ],
        _ => &[],
    }
}

/// Go: `session.CreateTable`, `cache.CreateTables`, ... -> helper key.
pub fn go_helper(package: &str, function: &str) -> Option<&'static str> {
    if function != "CreateTable" && function != "CreateTables" {
        return None;
    }
    ["session", "cache", "queue", "feature", "workflow"]
        .into_iter()
        .find(|h| *h == package)
}

/// Rust: a macro path such as `laravel::queue::tables` -> helper key.
pub fn rust_helper(path: &str) -> Option<&'static str> {
    let mut parts = path.rsplit("::");
    let last = parts.next()?;
    if last != "tables" && last != "table" {
        return None;
    }
    let module = parts.next()?;
    ["session", "cache", "queue", "feature", "workflow"]
        .into_iter()
        .find(|h| *h == module)
}
