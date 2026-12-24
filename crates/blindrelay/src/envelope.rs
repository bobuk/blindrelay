//! What a device and a daemon say to each other inside the encrypted
//! session: requests and responses like the HTTP API, and an event stream
//! with sequence numbers that resumes after a reconnect.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A message from a device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum DeviceMsg {
    /// The first message of every session; it also confirms a pairing.
    Hello { api: u32 },
    /// A call of the daemon API.
    Request {
        id: u64,
        method: String,
        path: String,
        #[serde(default)]
        body: Option<Value>,
    },
    /// Send events after this sequence number, then every new one.
    Subscribe { after: u64 },
    /// API 2 only: replace the stream of this session. The daemon answers
    /// `Subscribed` with the same id before the first event of the new stream.
    Resubscribe { after: u64, id: u64 },
}

/// A message from a daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum DaemonMsg {
    /// The answer to `Hello`: the daemon's API version and the device id.
    Welcome {
        api: u32,
        device: String,
        /// The daemon's name.
        #[serde(default)]
        name: String,
    },
    Response {
        id: u64,
        status: u16,
        body: Value,
    },
    /// API 2 only: every event before this marker belongs to an earlier stream.
    Subscribed {
        id: u64,
    },
    Event {
        seq: u64,
        data: Value,
    },
    /// The device key was revoked; the session ends.
    Revoked,
    /// The daemon refuses something; the session may end.
    Refused {
        reason: String,
    },
}

/// A request as the daemon's handler sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiRequest {
    pub method: String,
    pub path: String,
    pub body: Option<Value>,
}

/// The handler's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiResponse {
    pub status: u16,
    pub body: Value,
}

/// One event of the daemon's stream.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiEvent {
    pub seq: u64,
    pub data: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_tagged_json() {
        let m = DeviceMsg::Subscribe { after: 5 };
        let text = serde_json::to_string(&m).unwrap();
        assert_eq!(text, r#"{"t":"subscribe","after":5}"#);
        assert_eq!(serde_json::from_str::<DeviceMsg>(&text).unwrap(), m);
        let d = DaemonMsg::Revoked;
        assert_eq!(serde_json::to_string(&d).unwrap(), r#"{"t":"revoked"}"#);
        let r = DeviceMsg::Resubscribe { after: 5, id: 2 };
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(text, r#"{"t":"resubscribe","after":5,"id":2}"#);
        let s = DaemonMsg::Subscribed { id: 2 };
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"t":"subscribed","id":2}"#
        );
    }
}
