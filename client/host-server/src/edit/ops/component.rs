//! Component attach, detach, and enable/disable edit appliers.

use super::super::acl::{
    logic_author_target_for_component, record_logic_author_for_component_target,
};
use super::super::commit::{accept_commit, reject_commit, reject_soft_lease, ReadyEdit};
use crate::live_edit::{edit_reject_for_apply, LogicAuthor, SharedLiveEdit};
use alchemy_protocol::{
    edit_reject, EditAttachComponent, EditCommit, EditDetachComponent, EditProposal,
    EditSetComponentEnabled,
};
use anyhow::{anyhow, Result};

#[cfg(test)]
pub(in crate::edit) fn apply_attach_component(
    proposal: &EditProposal,
    a: EditAttachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_attach_component_with_author(proposal, a, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_attach_component_with_author(
    proposal: &EditProposal,
    a: EditAttachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let Ok(kind_u16) = u16::try_from(a.component_kind) else {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };
    let Some(kind) = alchemy_shared_sim::ComponentKind::from_u16(kind_u16) else {
        let tip = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?
            .tip;
        return Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        ));
    };
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    if !led.contains_entity(a.entity_id) {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    }
    if led.soft_lease_allows(a.entity_id, actor_id).is_err() {
        return Ok((
            Some(reject_soft_lease(proposal, tip, &led, a.entity_id)),
            None,
        ));
    }
    let outcome = led.apply_attach_component(a.entity_id, a.component_id, kind);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    let author_target = logic_author_target_for_component(&led, a.component_id);
    record_logic_author_for_component_target(&mut led, author_target, author);
    let _ = led.try_acquire_soft_lease(a.entity_id, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}

#[cfg(test)]
pub(in crate::edit) fn apply_detach_component(
    proposal: &EditProposal,
    d: EditDetachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_detach_component_with_author(proposal, d, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_detach_component_with_author(
    proposal: &EditProposal,
    d: EditDetachComponent,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let Some(owner) = led.component_owner(d.component_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    };
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let author_target = logic_author_target_for_component(&led, d.component_id);
    let outcome = led.apply_detach_component(d.component_id);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    record_logic_author_for_component_target(&mut led, author_target, author);
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}

#[cfg(test)]
pub(in crate::edit) fn apply_set_component_enabled(
    proposal: &EditProposal,
    e: EditSetComponentEnabled,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    apply_set_component_enabled_with_author(proposal, e, live_edit, actor_id, None)
}

pub(in crate::edit) fn apply_set_component_enabled_with_author(
    proposal: &EditProposal,
    e: EditSetComponentEnabled,
    live_edit: &SharedLiveEdit,
    actor_id: u64,
    author: Option<&LogicAuthor>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut led = live_edit
        .lock()
        .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
    let tip = led.tip;
    let Some(owner) = led.component_owner(e.component_id) else {
        return Ok((
            Some(reject_commit(proposal, edit_reject::NOT_FOUND, tip)),
            None,
        ));
    };
    if led.soft_lease_allows(owner, actor_id).is_err() {
        return Ok((Some(reject_soft_lease(proposal, tip, &led, owner)), None));
    }
    let author_target = logic_author_target_for_component(&led, e.component_id);
    let outcome = led.apply_set_component_enabled(e.component_id, e.enabled);
    if !outcome.is_success() {
        return Ok((
            Some(reject_commit(proposal, edit_reject_for_apply(outcome), tip)),
            None,
        ));
    }
    record_logic_author_for_component_target(&mut led, author_target, author);
    let _ = led.try_acquire_soft_lease(owner, actor_id);
    let mut commit = accept_commit(proposal, 0);
    commit.lease_holder_actor_id = actor_id;
    let commit = led.bump_tip_sign_and_log(commit);
    Ok((Some(commit), None))
}
