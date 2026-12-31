use alloc::vec::Vec;

use yomi_prim::FlightRole;

use crate::hold::{Held, HoldState, finish, flight_id};
use crate::machine::NetMachine;
use crate::types::{FinishKind, HttpCall, NetError, NetOut};
use crate::upload::UPLOAD_REQ_BASE;

impl NetMachine {
    pub fn submit(
        &mut self,
        call: HttpCall,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), NetError> {
        if call.req_id >= UPLOAD_REQ_BASE {
            return Err(NetError::Reserved);
        }
        self.submit_held(call, now_ms, out)
    }

    pub(crate) fn submit_upload(
        &mut self,
        call: HttpCall,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), NetError> {
        if call.req_id < UPLOAD_REQ_BASE {
            return Err(NetError::Reserved);
        }
        self.submit_held(call, now_ms, out)
    }

    pub fn online(&self) -> bool {
        self.online
    }

    pub fn api_base(&self) -> Option<&str> {
        self.api_base.as_deref()
    }

    pub fn accepts_outcome(&self, req_id: u64, cancel_gen: yomi_prim::CancelGen) -> bool {
        self.held.iter().any(|held| {
            held.call.req_id == req_id
                && matches!(
                    held.state,
                    crate::hold::HoldState::Inflight {
                        cancel_gen: live,
                        ..
                    } if cancel_gen.is_current(live)
                )
        })
    }

    pub fn can_send_session(&self) -> bool {
        self.online
            && !self.paused
            && self.session_live
            && !self.recover.holding()
            && self.api_base.is_some()
    }

    pub fn can_send_anonymous(&self) -> bool {
        self.online && !self.paused
    }

    pub fn tracks(&self, req_id: u64) -> bool {
        self.taken(req_id)
    }

    fn submit_held(
        &mut self,
        mut call: HttpCall,
        now_ms: u64,
        out: &mut NetOut,
    ) -> Result<(), NetError> {
        if self.taken(call.req_id) {
            return Err(NetError::Duplicate);
        }
        if let Some(endpoint) = call.endpoint
            && !self.rates.known(endpoint)
        {
            return Err(NetError::UnknownEndpoint);
        }
        call.timeout_ms = if call.timeout_ms == 0 {
            self.config.timeout_ms
        } else {
            call.timeout_ms.clamp(1, 120_000)
        };
        if !self.online {
            finish(call.req_id, 0, FinishKind::Offline, Vec::new(), None, out);
            return Ok(());
        }
        if usize::from(self.waiters) >= usize::from(self.config.hold_cap) {
            return Err(NetError::Full);
        }
        if let Some(id) = flight_id(&call) {
            match self.flights.join_or_start(id, call.req_id) {
                Ok(FlightRole::Follower) => {
                    self.waiters = self.waiters.saturating_add(1);
                    return Ok(());
                }
                Ok(FlightRole::Leader) => {}
                Err(_) => return Err(NetError::Full),
            }
        }
        self.waiters = self.waiters.saturating_add(1);
        self.held.push(Held {
            call,
            attempt: 0,
            state: HoldState::Waiting,
            recovered: false,
            sent_burst: self.recover.burst(),
        });
        self.begin(self.held.len() - 1, 0, now_ms, out);
        Ok(())
    }
}
