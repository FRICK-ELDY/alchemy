//! Exit / window-close teardown on the room-session worker (#1273).
//!
//! Guarantees: Exit starts handover → Leave on the session worker; the UI thread only
//! polls completion and never `recv()`-waits. A second Exit is a no-op until the first
//! teardown finishes. Worker-held Zenoh is reclaimed before Leave so handover still
//! runs in the original order.
//! Non-guarantees: aborting an in-flight Zenoh open or HTTP call.

use std::sync::Arc;

use crate::scene::SharedState;

use super::logout::queue_session_leave;
use super::session_worker::SessionAsync;

/// Start Exit teardown if needed. Safe to call every frame until [`exit_teardown_complete`].
pub(in crate::surface::desktop) fn teardown_session_for_exit(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    if session.exit_teardown_complete {
        return;
    }
    if !session.exit_teardown_started {
        session.exit_teardown_started = true;
        if session.leave_in_flight && !session.defer_leave {
            // Leave is already on the worker. Keep generation so its outcome completes Exit.
            session.exit_leave_queued = true;
        } else {
            // Deferred Leave has not been sent yet; cancel waiters, then queue Exit Leave.
            session.force_invalidate();
        }
    }
    advance_exit_teardown(shared, zenoh, session);
}

/// True after Leave (or the sync fallback) has finished for this process Exit.
pub(in crate::surface::desktop) fn exit_teardown_complete(session: &SessionAsync) -> bool {
    session.exit_teardown_complete
}

fn advance_exit_teardown(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    session: &mut SessionAsync,
) {
    if session.bind_in_flight
        || session.rejoin_in_flight
        || session.reopen_in_flight
        || session.kick_in_flight
        || session.close_in_flight
    {
        return;
    }
    if session.leave_in_flight {
        session.exit_leave_queued = true;
        return;
    }
    if !session.exit_leave_queued {
        session.exit_leave_queued = true;
        let _ = queue_session_leave(
            shared,
            zenoh,
            session,
            shared.host_supervisor.owns_local_host(),
            false,
        );
        if session.leave_in_flight {
            return;
        }
        crate::leave_room(shared, zenoh);
        session.exit_teardown_complete = true;
        return;
    }
    if session.leave_in_flight {
        return;
    }
    crate::leave_room(shared, zenoh);
    session.exit_teardown_complete = true;
}
