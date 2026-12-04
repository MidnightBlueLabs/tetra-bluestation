//! Mock transport for testing. Records sent payloads and stubs all receives.

use std::collections::VecDeque;

use super::{NetworkError, NetworkTransport};

#[derive(Default)]
pub struct MockTransport {
    connected: bool,
    sent: Vec<Vec<u8>>,
    inbound: VecDeque<Vec<u8>>,
    connect_errors: VecDeque<NetworkError>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent_payloads(&self) -> &[Vec<u8>] {
        &self.sent
    }

    /// Queue a raw payload that will be returned by the next `receive()` call.
    pub fn push_inbound(&mut self, payload: Vec<u8>) {
        self.inbound.push_back(payload);
    }

    /// Make the next `connect()` call fail with `err`.
    pub fn fail_next_connect(&mut self, err: NetworkError) {
        self.connect_errors.push_back(err);
    }
}

impl NetworkTransport for MockTransport {
    fn connect(&mut self) -> Result<(), NetworkError> {
        if let Some(err) = self.connect_errors.pop_front() {
            return Err(err);
        }
        self.connected = true;
        Ok(())
    }

    fn send(&mut self, payload: &[u8]) -> Result<(), NetworkError> {
        if !self.connected {
            return Err(NetworkError::SendFailed("not connected".into()));
        }
        self.sent.push(payload.to_vec());
        Ok(())
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        self.inbound.drain(..).collect()
    }

    fn disconnect(&mut self) {
        self.connected = false;
    }

    fn is_connected(&self) -> bool {
        self.connected
    }

    fn get_endpoint_str(&self) -> String {
        "mock:0".to_string()
    }
}
