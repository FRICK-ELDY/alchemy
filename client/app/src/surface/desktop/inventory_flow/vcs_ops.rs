//! Desktop Spatial VCS promote / local commit / remote push workers (s-1105).
//!
//! Guarantees:
//! - Runs all HTTP and local VCS store work off the UI/render loop via `spawn_auth_http`.
//! - Enforces `AssetsOperatorGate` (`s-1101`), confirmed `(operator_id, account_sub)`, valid
//!   `repo_id` / `node_id` / branch name fail-closed before arming a background worker.
//! - Tags every worker with [`VcsJobFence`] `(auth_work_epoch, assets_gate_gen)` so logout,
//!   account switch, or endpoint retarget drops delayed completions cleanly.

use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use alchemy_vcs_store::HttpRemote;

use crate::api::auth::AffiliationState;
use crate::scene::SharedState;
use crate::surface::desktop::job::{arm_auth_job, spawn_auth_http, AuthJobOutcome};
use crate::surface::desktop::support::publish_inventory_mirror_from_ui;
use crate::system_ui::{DashTab, InventoryPeerRequest, SystemUi};
use crate::vcs::{
    build_tree_children_from_subtree, build_tree_children_from_take_out, format_vcs_failure,
    run_commit_local, run_promote_prefab, run_push_repo, short_vcs_id, validate_branch_name,
    CommitLocalArgs, PromotePrefabArgs, PushRepoArgs, VcsJobFence,
};

fn vcs_status_rebuild(ui: &mut SystemUi, shared: &SharedState, status: impl Into<String>) {
    ui.state.inventory_vcs.status = status.into();
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}

fn confirmed_operator_id(ui: &SystemUi) -> Option<String> {
    match &ui.state.connection.home_affiliation {
        AffiliationState::Confirmed(member) if !member.operator.operator_id.trim().is_empty() => {
            Some(member.operator.operator_id.clone())
        }
        _ => None,
    }
}

fn resolve_member_and_token(
    ui: &SystemUi,
    shared: &SharedState,
) -> Result<(String, String, String), &'static str> {
    let operator_id = confirmed_operator_id(ui)
        .ok_or("VCS requires confirmed operator identity (wait for /me)")?;
    let (access, local_sub) = {
        let Ok(auth) = shared.auth.lock() else {
            return Err("auth lock failed");
        };
        (auth.access_token.clone(), auth.local_sub.clone())
    };
    let access = access
        .filter(|t| !t.trim().is_empty())
        .ok_or("VCS sign in required")?;
    let account_sub = local_sub
        .filter(|s| !s.trim().is_empty())
        .ok_or("VCS account_sub unavailable")?;
    Ok((operator_id, account_sub, access))
}

fn default_vcs_store_base_dir() -> std::path::PathBuf {
    crate::prefs::path::file("vcs", "vcs_stores")
}

/// Promote selected (or XR-override) Drive Prefab node to a Spatial VCS repository (s-1105).
pub(in crate::surface::desktop) fn inventory_vcs_promote(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    let override_req = ui.state.inventory_vcs.override_req.take();
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        vcs_status_rebuild(ui, shared, "busy — wait for auth/inventory job");
        return;
    }

    let node_id = match override_req {
        Some(InventoryPeerRequest::VcsPromote { node_id }) => node_id,
        _ => match ui
            .state
            .inventory_selected
            .and_then(|i| ui.state.inventory_nodes.get(i))
        {
            Some((id, kind, _)) if kind == "prefab" || kind == "vcs_repo" => id.clone(),
            Some(_) => {
                vcs_status_rebuild(ui, shared, "VCS promote: select a prefab node");
                return;
            }
            None => {
                vcs_status_rebuild(ui, shared, "VCS promote: select a prefab node first");
                return;
            }
        },
    };

    let assets = shared.get_assets_url();
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        vcs_status_rebuild(ui, shared, format!("VCS blocked: {blocked}"));
        return;
    }
    let (operator_id, account_sub, access) = match resolve_member_and_token(ui, shared) {
        Ok(v) => v,
        Err(msg) => {
            vcs_status_rebuild(ui, shared, msg);
            return;
        }
    };

    let fence = VcsJobFence::capture(shared);
    let base_dir = default_vcs_store_base_dir();
    let shared_job = Arc::clone(shared);
    vcs_status_rebuild(ui, shared, "VCS promoting prefab…");
    let (tx, rx) = mpsc::channel();
    let _epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let outcome = run_promote_prefab(
            &shared_job.assets_operator_gate,
            &PromotePrefabArgs {
                store_base_dir: &base_dir,
                assets_url: &assets,
                access_token: Some(&access),
                operator_id: &operator_id,
                account_sub: &account_sub,
                node_id: &node_id,
            },
        );
        if !fence.is_current(&shared_job) {
            return;
        }
        let msg = match outcome {
            Ok(ok) => AuthJobOutcome::InventoryVcsDone {
                fence,
                node_id: Some(ok.node_id),
                promoted_repo_id: Some(ok.repo_id.clone()),
                status: format!(
                    "VCS promoted: {} ({} @ {})",
                    short_vcs_id(&ok.repo_id, 8),
                    ok.default_branch,
                    short_vcs_id(&ok.head_commit_hash, 8)
                ),
            },
            Err(err) => AuthJobOutcome::InventoryVcsDone {
                fence,
                node_id: None,
                promoted_repo_id: None,
                status: err.ui_message(),
            },
        };
        let _ = tx.send(msg);
    });
}

/// Commit selected Prefab / live subtree to the isolated local Spatial VCS store (s-1105).
pub(in crate::surface::desktop) fn inventory_vcs_commit(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    let override_req = ui.state.inventory_vcs.override_req.take();
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        vcs_status_rebuild(ui, shared, "busy — wait for auth/inventory job");
        return;
    }

    let (node_id, repo_id, branch_raw, message) = match override_req {
        Some(InventoryPeerRequest::VcsCommit {
            node_id,
            repo_id,
            branch,
            message,
        }) => (node_id, repo_id, branch, message),
        _ => {
            let Some((node_id, _, _)) = ui
                .state
                .inventory_selected
                .and_then(|i| ui.state.inventory_nodes.get(i))
            else {
                vcs_status_rebuild(ui, shared, "VCS commit: select a promoted repo node first");
                return;
            };
            let Some(repo_id) = ui.state.inventory_vcs.repos.get(node_id).cloned() else {
                vcs_status_rebuild(ui, shared, "VCS commit: promote prefab to VCS first");
                return;
            };
            (
                node_id.clone(),
                repo_id,
                ui.state.inventory_vcs.branch.clone(),
                ui.state.inventory_vcs.message.clone(),
            )
        }
    };

    let branch = match validate_branch_name(&branch_raw) {
        Ok(b) => b,
        Err(msg) => {
            vcs_status_rebuild(ui, shared, format!("VCS invalid input: {msg}"));
            return;
        }
    };
    if message.trim().is_empty() {
        vcs_status_rebuild(ui, shared, "VCS commit: enter a commit message first");
        return;
    }

    let assets = shared.get_assets_url();
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        vcs_status_rebuild(ui, shared, format!("VCS blocked: {blocked}"));
        return;
    }
    let (operator_id, account_sub, access) = match resolve_member_and_token(ui, shared) {
        Ok(v) => v,
        Err(msg) => {
            vcs_status_rebuild(ui, shared, msg);
            return;
        }
    };

    // Prefer selected scene entity subtree when present; otherwise fetch the Drive prefab payload.
    let local_subtree_payload = ui
        .state
        .scene_selected
        .first()
        .and_then(|&idx| ui.state.scene_meshes.get(idx).map(|(eid, _)| *eid))
        .and_then(|root_eid| {
            let scene = shared.scene_store.load();
            let world = shared.world.lock().ok();
            alchemy_shared_sim::export_subtree_prefab_document(&scene, root_eid, |eid| {
                world.as_ref().and_then(|w| {
                    w.entities
                        .get(&eid)
                        .map(|p| alchemy_shared_sim::PrefabNodeTrs {
                            translation: [p.x as f64, p.y as f64, p.z as f64],
                            rotation: [p.qx as f64, p.qy as f64, p.qz as f64, p.qw as f64],
                            scale: [p.sx as f64, p.sy as f64, p.sz as f64],
                        })
                })
            })
        });

    let fence = VcsJobFence::capture(shared);
    let base_dir = default_vcs_store_base_dir();
    let shared_job = Arc::clone(shared);
    vcs_status_rebuild(ui, shared, "VCS committing locally…");
    let (tx, rx) = mpsc::channel();
    let _epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let converted = if let Some(doc) = local_subtree_payload {
            build_tree_children_from_subtree(&doc)
        } else if let Err(blocked) = shared_job.check_assets_bearer_allowed(&assets) {
            Err(format!("VCS blocked: {blocked}"))
        } else {
            crate::inventory::take_out_node(&assets, &access, &node_id, None)
                .map_err(|e| {
                    format_vcs_failure("VCS take_out failed", &e.to_string(), Some(&access))
                })
                .and_then(|res| build_tree_children_from_take_out(&res))
        };

        let status = match converted {
            Ok(payload) => match run_commit_local(&CommitLocalArgs {
                store_base_dir: &base_dir,
                assets_url: &assets,
                operator_id: &operator_id,
                account_sub: &account_sub,
                repo_id: &repo_id,
                branch: &branch,
                message: &message,
                payload: &payload,
            }) {
                Ok(c) => format!(
                    "VCS committed {} on {} (gen {})",
                    short_vcs_id(&c.commit_hash, 8),
                    c.branch,
                    c.generation
                ),
                Err(err) => err.ui_message(),
            },
            Err(err) => err,
        };

        if !fence.is_current(&shared_job) {
            return;
        }
        let _ = tx.send(AuthJobOutcome::InventoryVcsDone {
            fence,
            node_id: None,
            promoted_repo_id: None,
            status,
        });
    });
}

/// Push local Spatial VCS branch to `assets-server` off the UI thread (s-1105).
pub(in crate::surface::desktop) fn inventory_vcs_push(
    ui: &mut SystemUi,
    shared: &Arc<SharedState>,
    auth_job: &mut Option<(u64, Receiver<AuthJobOutcome>)>,
) {
    let override_req = ui.state.inventory_vcs.override_req.take();
    if ui.state.inventory_blocked() {
        ui.state.tab = DashTab::Home;
        ui.state.connection.home_status = "Inventory is available when Live (x007f)".into();
        ui.mark_dash_chrome_dirty();
        ui.rebuild();
        return;
    }
    if auth_job.is_some() {
        vcs_status_rebuild(ui, shared, "busy — wait for auth/inventory job");
        return;
    }

    let (repo_id, branch_raw) = match override_req {
        Some(InventoryPeerRequest::VcsPush { repo_id, branch }) => (repo_id, branch),
        _ => {
            let Some((node_id, _, _)) = ui
                .state
                .inventory_selected
                .and_then(|i| ui.state.inventory_nodes.get(i))
            else {
                vcs_status_rebuild(ui, shared, "VCS push: select a promoted repo node first");
                return;
            };
            let Some(repo_id) = ui.state.inventory_vcs.repos.get(node_id).cloned() else {
                vcs_status_rebuild(ui, shared, "VCS push: promote prefab to VCS first");
                return;
            };
            (repo_id, ui.state.inventory_vcs.branch.clone())
        }
    };

    let branch = match validate_branch_name(&branch_raw) {
        Ok(b) => b,
        Err(msg) => {
            vcs_status_rebuild(ui, shared, format!("VCS invalid input: {msg}"));
            return;
        }
    };

    let assets = shared.get_assets_url();
    if let Err(blocked) = shared.check_assets_bearer_allowed(&assets) {
        vcs_status_rebuild(ui, shared, format!("VCS blocked: {blocked}"));
        return;
    }
    let (operator_id, account_sub, access) = match resolve_member_and_token(ui, shared) {
        Ok(v) => v,
        Err(msg) => {
            vcs_status_rebuild(ui, shared, msg);
            return;
        }
    };

    let fence = VcsJobFence::capture(shared);
    let base_dir = default_vcs_store_base_dir();
    let shared_job = Arc::clone(shared);
    vcs_status_rebuild(ui, shared, format!("VCS pushing {branch}…"));
    let (tx, rx) = mpsc::channel();
    let _epoch = arm_auth_job(shared, auth_job, rx);
    spawn_auth_http(move || {
        let remote = HttpRemote::new(&assets);
        let status = match run_push_repo(
            &shared_job.assets_operator_gate,
            &remote,
            &PushRepoArgs {
                store_base_dir: &base_dir,
                assets_url: &assets,
                access_token: Some(&access),
                operator_id: &operator_id,
                account_sub: &account_sub,
                repo_id: &repo_id,
                branch: &branch,
            },
        ) {
            Ok(pushed) => format!(
                "VCS pushed {} -> {}",
                pushed.branch,
                short_vcs_id(&pushed.commit_hash, 8)
            ),
            Err(err) => err.ui_message(),
        };
        if !fence.is_current(&shared_job) {
            return;
        }
        let _ = tx.send(AuthJobOutcome::InventoryVcsDone {
            fence,
            node_id: None,
            promoted_repo_id: None,
            status,
        });
    });
}

/// Apply completed VCS worker outcome on the UI thread, fenced against logout / retarget (s-1105).
pub(super) fn apply_vcs_job_outcome(
    ui: &mut SystemUi,
    shared: &SharedState,
    fence: VcsJobFence,
    node_id: Option<String>,
    promoted_repo_id: Option<String>,
    status: String,
) {
    if !fence.is_current(shared) {
        return;
    }
    if let (Some(nid), Some(repo_id)) = (node_id, promoted_repo_id) {
        ui.state.inventory_vcs.repos.insert(nid.clone(), repo_id);
        for (id, kind, _) in &mut ui.state.inventory_nodes {
            if id == &nid {
                *kind = "vcs_repo".into();
            }
        }
    }
    ui.state.inventory_vcs.status = status;
    publish_inventory_mirror_from_ui(ui, shared);
    ui.rebuild();
}
