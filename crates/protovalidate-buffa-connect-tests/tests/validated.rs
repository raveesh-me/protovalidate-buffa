//! `validated_services` over the Connect wire protocol: requests are
//! validated before the handler, responses after it, and stream items in
//! both directions.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    missing_docs,
    refining_impl_trait_internal,
    refining_impl_trait_reachable,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::format_push_string,
    reason = "tests; handlers return concrete bodies, as connectrpc documents"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use buffa::Message as _;
use buffa::view::OwnedView;
use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use connectrpc::{
    ConnectError, ConnectRpcService, InboundStream, MaybeBorrowed, RequestContext, Response,
    ServiceRequest, ServiceResult, ServiceStream, StreamMessage,
};
use futures::StreamExt as _;
use http_body_util::{BodyExt as _, Full};
use protovalidate_buffa::Validate;
use protovalidate_buffa::validated::Validated;
use protovalidate_buffa_connect_tests::generated::echo::v1::__buffa::view::EchoResponseView;
use protovalidate_buffa_connect_tests::generated::echo::v1::{EchoRequest, EchoResponse};
use protovalidate_buffa_connect_tests::pv::echo::v1::EchoServiceValidated;
use tower::ServiceExt as _;

type View = OwnedView<EchoResponseView<'static>>;

/// The handler; counts the calls that reach it.
#[derive(Default, Clone)]
struct Echo {
    calls: Arc<AtomicUsize>,
}

fn response(text: &str) -> EchoResponse {
    EchoResponse {
        text: text.into(),
        ..Default::default()
    }
}

fn view(text: &str) -> View {
    OwnedView::decode(Bytes::from(response(text).encode_to_vec())).unwrap()
}

impl EchoServiceValidated for Echo {
    /// `owned:<text>` replies with an owned message, `view:<text>` with a
    /// view; both through `MaybeBorrowed`.
    async fn echo(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, EchoRequest>,
    ) -> ServiceResult<MaybeBorrowed<EchoResponse, View>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let text = request.text;
        Ok(Response::new(match text.split_once(':') {
            Some(("view", rest)) => MaybeBorrowed::Borrowed(view(rest)),
            Some((_, rest)) => MaybeBorrowed::Owned(response(rest)),
            None => MaybeBorrowed::Owned(response(text)),
        }))
    }

    /// One valid item, then one that fails, then one more.
    async fn repeat(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, EchoRequest>,
    ) -> ServiceResult<ServiceStream<EchoResponse>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let items = [
            response("ok 1"),
            response("SECRET-PAYLOAD"),
            response("ok 3"),
        ];
        Ok(Response::new(
            Box::pin(futures::stream::iter(items.map(Ok))) as ServiceStream<_>,
        ))
    }

    /// Swallows inbound errors and replies Ok regardless.
    async fn collect(
        &self,
        _ctx: RequestContext,
        mut requests: InboundStream<EchoRequest>,
    ) -> ServiceResult<EchoResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut seen = 0;
        while let Some(item) = requests.next().await {
            if item.is_ok() {
                seen += 1;
            }
        }
        Ok(Response::new(response(&format!("ok {seen}"))))
    }

    /// Replies to each valid inbound item; swallows inbound errors.
    async fn chat(
        &self,
        _ctx: RequestContext,
        requests: InboundStream<EchoRequest>,
    ) -> ServiceResult<ServiceStream<EchoResponse>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let replies = requests.filter_map(|item| async move {
            item.ok().map(|m| Ok(response(&format!("ok {}", m.text()))))
        });
        Ok(Response::new(Box::pin(replies) as ServiceStream<_>))
    }

    /// The first item's text picks how each reply is built: `ok-echo`
    /// sends received items back as they are; `ok-message` and `ok-view`
    /// send an invalid reply built with `from_message` / `from_owned_view`.
    async fn relay(
        &self,
        _ctx: RequestContext,
        mut requests: InboundStream<EchoResponse>,
    ) -> ServiceResult<ServiceStream<StreamMessage<EchoResponse>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let first = requests.next().await.unwrap()?;
        let mode = first.view().text.to_string();
        let items: Vec<Result<StreamMessage<EchoResponse>, ConnectError>> = match mode.as_str() {
            "ok-echo" => {
                let mut items = vec![Ok(first)];
                while let Some(item) = requests.next().await {
                    items.push(item);
                }
                items
            }
            "ok-message" => vec![Ok(StreamMessage::from_message(&response("BAD-MESSAGE")))],
            _ => vec![Ok(StreamMessage::from_owned_view(view("BAD-VIEW")))],
        };
        Ok(Response::new(
            Box::pin(futures::stream::iter(items)) as ServiceStream<_>
        ))
    }
}

fn service(echo: Echo) -> ConnectRpcService {
    let router = connectrpc::Router::new().add_service(Arc::new(Validated(echo)));
    ConnectRpcService::new(router)
}

/// A unary Connect JSON call: (HTTP status, body text).
async fn unary(svc: ConnectRpcService, method: &str, body: &str) -> (u16, String) {
    let request = http::Request::post(format!("/echo.v1.EchoService/{method}"))
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .unwrap();
    let response = svc.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

/// A streaming Connect JSON call: (data frames, end-of-stream frame, the
/// whole body as text).
async fn streaming(
    svc: ConnectRpcService,
    method: &str,
    items: &[&str],
) -> (Vec<serde_json::Value>, serde_json::Value, String) {
    let mut body = BytesMut::new();
    for item in items {
        body.put_u8(0);
        body.put_u32(u32::try_from(item.len()).unwrap());
        body.put_slice(item.as_bytes());
    }
    let request = http::Request::post(format!("/echo.v1.EchoService/{method}"))
        .header("content-type", "application/connect+json")
        .body(Full::new(body.freeze()))
        .unwrap();
    let response = svc.oneshot(request).await.unwrap();
    let mut bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let mut frames = Vec::new();
    let mut end = serde_json::Value::Null;
    while bytes.has_remaining() {
        let flags = bytes.get_u8();
        let len = bytes.get_u32() as usize;
        let frame: serde_json::Value = serde_json::from_slice(&bytes.split_to(len)).unwrap();
        if flags & 0x02 == 0 {
            frames.push(frame);
        } else {
            end = frame;
        }
    }
    (frames, end, text)
}

fn code(value: &serde_json::Value) -> &str {
    value["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn an_invalid_request_is_rejected_before_the_handler() {
    let echo = Echo::default();
    let (status, body) = unary(service(echo.clone()), "Echo", r#"{"text": ""}"#).await;
    assert_eq!(status, 400, "{body}");
    let error: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(code(&error), "invalid_argument");
    assert_eq!(echo.calls.load(Ordering::SeqCst), 0, "the handler ran");
}

#[tokio::test]
async fn an_invalid_response_is_internal_and_never_sent() {
    let echo = Echo::default();
    let (status, body) = unary(
        service(echo.clone()),
        "Echo",
        r#"{"text": "owned:SECRET-PAYLOAD"}"#,
    )
    .await;
    assert_eq!(status, 500, "{body}");
    let error: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(code(&error), "internal");
    assert!(!body.contains("SECRET-PAYLOAD"), "{body}");
    assert_eq!(echo.calls.load(Ordering::SeqCst), 1);
}

/// A unary Connect call in the binary proto codec, which (unlike JSON)
/// encodes view bodies: (HTTP status, decoded reply or error body).
async fn unary_proto(svc: ConnectRpcService, text: &str) -> (u16, Result<EchoResponse, String>) {
    let message = EchoRequest {
        text: text.into(),
        ..Default::default()
    };
    let request = http::Request::post("/echo.v1.EchoService/Echo")
        .header("content-type", "application/proto")
        .body(Full::new(Bytes::from(message.encode_to_vec())))
        .unwrap();
    let response = svc.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    if status == 200 {
        (status, Ok(EchoResponse::decode_from_slice(&bytes).unwrap()))
    } else {
        (status, Err(String::from_utf8_lossy(&bytes).into_owned()))
    }
}

#[tokio::test]
async fn owned_view_and_maybe_borrowed_bodies_validate() {
    // MaybeBorrowed::Owned (an owned message) and ::Borrowed (a view).
    for text in ["owned:ok owned", "view:ok view"] {
        let (status, reply) = unary_proto(service(Echo::default()), text).await;
        assert_eq!(status, 200, "{text}: {reply:?}");
        assert!(reply.unwrap().text.starts_with("ok"), "{text}");
    }
    for (text, secret) in [
        ("owned:bad owned", "bad owned"),
        ("view:bad view", "bad view"),
    ] {
        let (status, reply) = unary_proto(service(Echo::default()), text).await;
        assert_eq!(status, 500, "{text}: {reply:?}");
        let body = reply.unwrap_err();
        assert!(body.contains("internal"), "{text}: {body}");
        assert!(!body.contains(secret), "{text}: {body}");
    }
}

#[test]
fn the_bound_accepts_owned_views_and_maybe_borrowed() {
    fn accepts<T: connectrpc::Encodable<EchoResponse> + Validate + Send>() {}
    accepts::<EchoResponse>();
    accepts::<View>();
    accepts::<MaybeBorrowed<EchoResponse, View>>();
    accepts::<StreamMessage<EchoResponse>>();
}

#[tokio::test]
async fn an_invalid_server_item_ends_the_stream_with_internal() {
    let (frames, end, text) =
        streaming(service(Echo::default()), "Repeat", &[r#"{"text": "go"}"#]).await;
    assert_eq!(frames, [serde_json::json!({"text": "ok 1"})], "{text}");
    assert_eq!(code(&end["error"]), "internal", "{text}");
    assert!(!text.contains("SECRET-PAYLOAD"), "{text}");
    assert!(!text.contains("ok 3"), "the stream continued: {text}");
}

#[tokio::test]
async fn an_invalid_client_item_fails_the_call_even_if_the_handler_swallows_it() {
    let echo = Echo::default();
    let (frames, end, text) = streaming(
        service(echo.clone()),
        "Collect",
        &[r#"{"text": "a"}"#, r#"{"text": ""}"#, r#"{"text": "c"}"#],
    )
    .await;
    assert!(frames.is_empty(), "{text}");
    assert_eq!(code(&end["error"]), "invalid_argument", "{text}");
    assert_eq!(echo.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_invalid_bidi_item_ends_the_call_with_invalid_argument() {
    let (frames, end, text) = streaming(
        service(Echo::default()),
        "Chat",
        &[r#"{"text": "a"}"#, r#"{"text": ""}"#, r#"{"text": "c"}"#],
    )
    .await;
    assert_eq!(frames, [serde_json::json!({"text": "ok a"})], "{text}");
    assert_eq!(code(&end["error"]), "invalid_argument", "{text}");
}

#[tokio::test]
async fn every_outgoing_stream_message_is_validated_whatever_built_it() {
    // A received item sent back as it is: valid, so it goes through.
    let (frames, end, text) = streaming(
        service(Echo::default()),
        "Relay",
        &[r#"{"text": "ok-echo"}"#, r#"{"text": "ok second"}"#],
    )
    .await;
    assert_eq!(frames.len(), 2, "{text}");
    assert!(end.get("error").is_none(), "{text}");
    // Built with from_message / from_owned_view: invalid, so internal.
    for (mode, secret) in [("ok-message", "BAD-MESSAGE"), ("ok-view", "BAD-VIEW")] {
        let (frames, end, text) = streaming(
            service(Echo::default()),
            "Relay",
            &[&format!(r#"{{"text": "{mode}"}}"#)],
        )
        .await;
        assert!(frames.is_empty(), "{mode}: {text}");
        assert_eq!(code(&end["error"]), "internal", "{mode}: {text}");
        assert!(!text.contains(secret), "{mode}: {text}");
    }
}

#[tokio::test]
async fn an_outer_layer_that_rejects_runs_before_validation() {
    use tower::Layer as _;
    // A stand-in for an authentication layer: rejects every request.
    let deny = tower::layer::layer_fn(|_inner: ConnectRpcService| {
        tower::service_fn(|_request: http::Request<Full<Bytes>>| async {
            let body = r#"{"code":"unauthenticated","message":"no credentials"}"#;
            Ok::<_, std::convert::Infallible>(
                http::Response::builder()
                    .status(401)
                    .header("content-type", "application/json")
                    .body(Full::new(Bytes::from(body)))
                    .unwrap(),
            )
        })
    });
    let echo = Echo::default();
    let svc = deny.layer(service(echo.clone()));
    // An invalid request: validation would say invalid_argument.
    let request = http::Request::post("/echo.v1.EchoService/Echo")
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(r#"{"text": ""}"#)))
        .unwrap();
    let response = svc.oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), 401);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(code(&error), "unauthenticated");
    assert_eq!(echo.calls.load(Ordering::SeqCst), 0);
}
