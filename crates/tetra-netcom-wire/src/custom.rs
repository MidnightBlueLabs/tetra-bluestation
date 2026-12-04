//! Helpers for custom messages: [`NetcomRequest::CustomRequest`],
//! [`NetcomResponse::CustomResponse`] and [`TelemetryEvent::Custom`].
//!
//! Implement [`CustomMessage`] for each of an extension's message types to send and receive
//! them with the typed helpers on the wire types, such as [`NetcomRequest::custom`] and
//! [`NetcomResponse::decode_custom`]. A node that answers custom requests on the spot can
//! collect its handlers in [`CustomHandlers`]. See the crate documentation for an example.
//!
//! This module is not part of the wire format: nothing here is hashed into `wire.lock`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::error::NetErrorType;
use crate::request::NetcomRequest;
use crate::response::NetcomResponse;
use crate::telemetry::TelemetryEvent;

/// A message type of an extension, carried as the `raw_data` of a custom request, response or
/// telemetry event of kind [`KIND`](Self::KIND).
///
/// The encoding is up to the extension; JSON through `serde_json` is an obvious choice. A
/// request type and the type of its response share one `KIND`, because a response repeats the
/// kind of the request it answers.
pub trait CustomMessage: Sized {
    /// Name of the message on the wire. Prefix it with something that identifies the
    /// extension and include a version, e.g. `"acme.paging/1"`, so that independent
    /// extensions do not collide and an incompatible change gets a new kind.
    const KIND: &'static str;

    /// Encodes the message into `raw_data`.
    fn to_raw(&self) -> String;

    /// Decodes `raw_data`. The error is reported to the peer as
    /// [`NetErrorType::InvalidArgument`], so it should say what is wrong with the input.
    fn from_raw(raw_data: &str) -> Result<Self, String>;
}

fn decode<M: CustomMessage>(raw_data: &str) -> Result<M, NetErrorType> {
    M::from_raw(raw_data).map_err(|e| NetErrorType::InvalidArgument(format!("{}: {e}", M::KIND)))
}

impl NetErrorType {
    /// Error answering a custom request whose kind the receiver has no handler for.
    pub fn unknown_custom_kind(kind: &str) -> Self {
        NetErrorType::InvalidArgument(format!("unknown custom request kind '{kind}'"))
    }
}

impl NetcomRequest {
    /// A custom request carrying `msg`.
    pub fn custom<M: CustomMessage>(handle: u32, msg: &M) -> Self {
        NetcomRequest::CustomRequest {
            handle,
            kind: M::KIND.to_string(),
            raw_data: msg.to_raw(),
        }
    }

    /// The kind and raw data of a custom request, None for other requests.
    pub fn as_custom(&self) -> Option<(&str, &str)> {
        match self {
            NetcomRequest::CustomRequest { kind, raw_data, .. } => Some((kind, raw_data)),
            _ => None,
        }
    }

    /// Decodes a custom request of kind `M::KIND`. None for other requests and other kinds, so
    /// that a receiver can try each of its kinds in turn.
    pub fn decode_custom<M: CustomMessage>(&self) -> Option<Result<M, NetErrorType>> {
        match self.as_custom()? {
            (kind, raw_data) if kind == M::KIND => Some(decode(raw_data)),
            _ => None,
        }
    }

    /// Answers a custom request of kind `Req::KIND` with `serve`. The response repeats the
    /// request's handle and kind, and is an error if the request does not decode or `serve`
    /// fails. None for other requests and other kinds.
    pub fn serve_custom<Req, Resp>(&self, serve: impl FnOnce(Req) -> Result<Resp, NetErrorType>) -> Option<NetcomResponse>
    where
        Req: CustomMessage,
        Resp: CustomMessage,
    {
        let handle = self.get_handle();
        let answer = self.decode_custom::<Req>()?.and_then(serve);
        Some(match answer {
            Ok(resp) => NetcomResponse::custom(handle, &resp),
            Err(error) => NetcomResponse::Error { handle, error },
        })
    }
}

impl NetcomResponse {
    /// A custom response carrying `msg`.
    pub fn custom<M: CustomMessage>(handle: u32, msg: &M) -> Self {
        NetcomResponse::CustomResponse {
            handle,
            kind: M::KIND.to_string(),
            raw_data: msg.to_raw(),
        }
    }

    /// The kind and raw data of a custom response, None for other responses.
    pub fn as_custom(&self) -> Option<(&str, &str)> {
        match self {
            NetcomResponse::CustomResponse { kind, raw_data, .. } => Some((kind, raw_data)),
            _ => None,
        }
    }

    /// The answer to a custom request whose response type is `M`: the decoded response, the
    /// error the peer answered with, or [`NetErrorType::InvalidArgument`] if the response is
    /// of another kind or does not decode.
    pub fn decode_custom<M: CustomMessage>(&self) -> Result<M, NetErrorType> {
        match self {
            NetcomResponse::Error { error, .. } => Err(error.clone()),
            NetcomResponse::CustomResponse { kind, raw_data, .. } if kind == M::KIND => decode(raw_data),
            NetcomResponse::CustomResponse { kind, .. } => Err(NetErrorType::InvalidArgument(format!(
                "expected a custom response of kind '{}', got '{kind}'",
                M::KIND
            ))),
            other => Err(NetErrorType::InvalidArgument(format!(
                "expected a custom response of kind '{}', got {other:?}",
                M::KIND
            ))),
        }
    }
}

impl TelemetryEvent {
    /// A custom telemetry event carrying `msg`.
    pub fn custom<M: CustomMessage>(msg: &M) -> Self {
        TelemetryEvent::Custom {
            kind: M::KIND.to_string(),
            raw_data: msg.to_raw(),
        }
    }

    /// The kind and raw data of a custom event, None for other events.
    pub fn as_custom(&self) -> Option<(&str, &str)> {
        match self {
            TelemetryEvent::Custom { kind, raw_data } => Some((kind, raw_data)),
            _ => None,
        }
    }

    /// Decodes a custom event of kind `M::KIND`. None for other events and other kinds.
    pub fn decode_custom<M: CustomMessage>(&self) -> Option<Result<M, NetErrorType>> {
        match self.as_custom()? {
            (kind, raw_data) if kind == M::KIND => Some(decode(raw_data)),
            _ => None,
        }
    }
}

type RawHandler = dyn Fn(&str) -> Result<String, NetErrorType> + Send + Sync;

/// Custom request handlers of a node, by kind. Each handler answers on the spot, from the
/// request alone; a node that has to answer later, such as a base station entity, uses
/// [`NetcomRequest::decode_custom`] and [`NetcomResponse::custom`] instead.
///
/// Cheap to clone: clones share the handlers.
#[derive(Clone, Default)]
pub struct CustomHandlers {
    handlers: BTreeMap<String, Arc<RawHandler>>,
}

impl CustomHandlers {
    /// No handlers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers requests of kind `Req::KIND` with `serve`. Replaces an earlier handler of the
    /// same kind.
    pub fn register<Req, Resp>(&mut self, serve: impl Fn(Req) -> Result<Resp, NetErrorType> + Send + Sync + 'static) -> &mut Self
    where
        Req: CustomMessage,
        Resp: CustomMessage,
    {
        self.register_raw(Req::KIND, move |raw_data| Ok(serve(decode(raw_data)?)?.to_raw()))
    }

    /// Answers requests of `kind` with `serve`, which maps the request's `raw_data` to the
    /// response's. Replaces an earlier handler of the same kind.
    pub fn register_raw(
        &mut self,
        kind: impl Into<String>,
        serve: impl Fn(&str) -> Result<String, NetErrorType> + Send + Sync + 'static,
    ) -> &mut Self {
        self.handlers.insert(kind.into(), Arc::new(serve));
        self
    }

    /// No handler registered: the node does not support custom requests.
    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    /// The kinds with a handler, in order.
    pub fn kinds(&self) -> impl Iterator<Item = &str> {
        self.handlers.keys().map(String::as_str)
    }

    /// Answers a custom request: with its handler's response or error, or with
    /// [`NetErrorType::unknown_custom_kind`] if no handler is registered for its kind. None
    /// for other requests. Does not check authorization.
    pub fn answer(&self, request: &NetcomRequest) -> Option<NetcomResponse> {
        let (kind, raw_data) = request.as_custom()?;
        let handle = request.get_handle();
        let answer = match self.handlers.get(kind) {
            Some(serve) => serve(raw_data),
            None => Err(NetErrorType::unknown_custom_kind(kind)),
        };
        Some(match answer {
            Ok(raw_data) => NetcomResponse::CustomResponse {
                handle,
                kind: kind.to_string(),
                raw_data,
            },
            Err(error) => NetcomResponse::Error { handle, error },
        })
    }
}

impl fmt::Debug for CustomHandlers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.kinds()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Echo(String);

    impl CustomMessage for Echo {
        const KIND: &'static str = "test.echo/1";
        fn to_raw(&self) -> String {
            self.0.clone()
        }
        fn from_raw(raw_data: &str) -> Result<Self, String> {
            match raw_data {
                "" => Err("empty".into()),
                s => Ok(Echo(s.to_string())),
            }
        }
    }

    fn handlers() -> CustomHandlers {
        let mut handlers = CustomHandlers::new();
        handlers.register(|Echo(s): Echo| match s.as_str() {
            "fail" => Err(NetErrorType::Unavailable("busy".into())),
            _ => Ok(Echo(s.to_uppercase())),
        });
        handlers
    }

    #[test]
    fn test_handlers_answer_by_kind() {
        let handlers = handlers();
        let answer = |req: NetcomRequest| handlers.answer(&req).expect("custom request");

        let resp = answer(NetcomRequest::custom(7, &Echo("hi".into())));
        assert_eq!(resp.get_handle(), 7);
        assert_eq!(resp.decode_custom::<Echo>(), Ok(Echo("HI".into())));

        let invalid = |r: NetcomResponse| matches!(r.decode_custom::<Echo>(), Err(NetErrorType::InvalidArgument(_)));
        assert!(
            invalid(answer(NetcomRequest::custom(1, &Echo(String::new())))),
            "undecodable request"
        );
        let other_kind = NetcomRequest::CustomRequest {
            handle: 2,
            kind: "test.other/1".into(),
            raw_data: "x".into(),
        };
        assert_eq!(
            answer(other_kind).decode_custom::<Echo>(),
            Err(NetErrorType::unknown_custom_kind("test.other/1"))
        );
        assert_eq!(
            answer(NetcomRequest::custom(3, &Echo("fail".into()))).decode_custom::<Echo>(),
            Err(NetErrorType::Unavailable("busy".into())),
            "the handler's own error"
        );
        assert!(handlers.answer(&NetcomRequest::GetCcks { handle: 4 }).is_none());
    }

    #[test]
    fn test_serve_custom_only_takes_its_own_kind() {
        let req = NetcomRequest::custom(5, &Echo("a".into()));
        let resp = req.serve_custom(|Echo(s): Echo| Ok::<_, NetErrorType>(Echo(s + "b"))).unwrap();
        assert_eq!(resp.get_handle(), 5);
        assert_eq!(resp.as_custom(), Some(("test.echo/1", "ab")));

        let other = NetcomRequest::CustomRequest {
            handle: 6,
            kind: "test.other/1".into(),
            raw_data: "a".into(),
        };
        assert!(other.serve_custom(|e: Echo| Ok::<_, NetErrorType>(e)).is_none());
    }
}
