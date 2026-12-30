use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde_json::{json, Value};

use crate::db::{
    add_task_comment, add_thread_comment, approve_area, archive_project, connect, create_area, create_device,
    create_milestone, create_project, create_task, create_thread, get_overview, get_project,
    get_task, get_task_timeline, get_team_flow_at, get_thread_detail, get_wbs, globs_overlap, hash_token, init_db,
    list_areas, list_devices, list_devices_scoped, list_inbox, list_milestones, list_project_members,
    list_project_participants, list_projects, list_task_audit, list_tasks, list_threads, new_id,
    record_milestone_broadcast, reject_area, resolve_thread, resolve_thread_with_options,
    restore_area, rotate_device_token,
    transition_task, update_area, update_area_git_context, update_milestone, update_project,
    update_task, update_thread, upsert_project_member,
    delete_project_member, DbError,
};
use crate::db::{
    clamp_pairing_ttl_sec, consume_pairing_code, create_pairing_code, get_pairing_code,
    get_require_sign_in, insert_access_credential, list_access_credentials,
    lookup_access_credential_by_secret_hash, revoke_access_credential,
    revoke_pending_pairing_codes, set_require_sign_in, touch_access_credential,
};
use crate::db::{
    delete_mcp_acl_rule, delete_mcp_connection, find_mcp_connection_id,
    get_mcp_connection, get_mcp_connection_raw, list_mcp_acl_rules, list_mcp_connections,
    upsert_mcp_acl_rule, upsert_mcp_connection,
};
use crate::seed::seed_demo_data;

fn setup_seeded() -> Connection {
    let conn = connect(Path::new(":memory:")).expect("connect in-memory");
    init_db(&conn).expect("init_db");
    seed_demo_data(&conn, false).expect("seed_demo_data");
    conn
}

fn setup_empty() -> Connection {
    let conn = connect(Path::new(":memory:")).expect("connect in-memory");
    init_db(&conn).expect("init_db");
    conn
}

mod schema_core;
mod access_mcp;
mod threads_wake;
mod hdb_liveness;
mod progress_counts;
mod milestone_health;
mod milestone_audit;
mod device_presence;
mod flow;
mod human_assignee;
mod stalled_unreg;
mod evidence_link;
mod ux_p0_w2;
mod note_delivery;
mod push;
