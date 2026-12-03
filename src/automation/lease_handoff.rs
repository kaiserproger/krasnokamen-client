//! Private rendezvous for the windowed lease-navigation gate. No error or input is injected:
//! only the delivery times of the real cancellation cleanup and owner reply change.
use crate::api::Command;
use parking_lot::{Condvar, Mutex};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const BOUND: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct LeaseHandoff {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    old_request: Option<Arc<AtomicBool>>,
    release: Option<Command>,
    parked: bool,
    replacement_turn: bool,
}

impl LeaseHandoff {
    pub(super) fn arm(&self, args: &Value, cancelled: &Arc<AtomicBool>) {
        if args["keys"] == json!(["sneak"]) && args["ticks"] == 255 && args.get("hold").is_none() {
            self.state.lock().old_request = Some(cancelled.clone());
        }
    }

    pub(super) fn defer_release(&self, reason: &str, command: Command) -> Option<Command> {
        let mut state = self.state.lock();
        if reason == "request_cancelled"
            && state
                .old_request
                .as_ref()
                .is_some_and(|old| old.load(Ordering::Acquire))
            && state.release.is_none()
        {
            state.release = Some(command);
            None
        } else {
            Some(command)
        }
    }

    pub(super) fn park_cancelled(&self, cancelled: &Arc<AtomicBool>) -> Result<(), String> {
        let mut state = self.state.lock();
        if !state
            .old_request
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, cancelled))
        {
            return Ok(());
        }
        state.parked = true;
        self.changed.notify_all();
        let deadline = Instant::now() + BOUND;
        while state.parked {
            if self.changed.wait_until(&mut state, deadline).timed_out() && state.parked {
                return Err("lease_handoff_resume_timeout".into());
            }
        }
        Ok(())
    }

    pub(super) fn take_release(&self, name: &str, args: &Value) -> Option<Command> {
        if name != "minecraft_press_inputs"
            || args["keys"] != json!(["forward", "key.keyboard.f1"])
            || args["hold"] != true
        {
            return None;
        }
        let mut state = self.state.lock();
        if !state.parked {
            return None;
        }
        state.release.take()
    }

    pub(super) fn replacement_applied(&self) {
        self.state.lock().replacement_turn = true;
    }

    pub(super) fn wait_parked(&self) -> Result<Value, &'static str> {
        let mut state = self.state.lock();
        let deadline = Instant::now() + BOUND;
        while !state.parked {
            if self.changed.wait_until(&mut state, deadline).timed_out() && !state.parked {
                return Err("lease_handoff_cancelled_result_timeout");
            }
        }
        if state.release.is_none() {
            return Err("lease_handoff_cancellation_release_missing");
        }
        Ok(json!({"owner_result": "cancelled", "owner_reply_parked": true}))
    }

    pub(super) fn resume(&self) -> Result<Value, &'static str> {
        let mut state = self.state.lock();
        if !state.parked || !state.replacement_turn {
            return Err("lease_handoff_replacement_turn_missing");
        }
        *state = State::default();
        self.changed.notify_all();
        Ok(
            json!({"replacement_owner_turn": ["ReleaseAll", "forward", "key.keyboard.f1"], "owner_reply_resumed": true}),
        )
    }
}
