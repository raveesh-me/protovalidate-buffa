//! Response failures are logged with each violation's field path and rule
//! id, never the field value. In a test binary of its own: `tracing` caches
//! callsite interest process-wide, so a concurrent test could hide events.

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

use bytes::Bytes;
use connectrpc::{
    ConnectError, ConnectRpcService, InboundStream, RequestContext, Response, ServiceRequest,
    ServiceResult, ServiceStream, StreamMessage,
};
use http_body_util::{BodyExt as _, Full};
use protovalidate_buffa::validated::Validated;
use protovalidate_buffa_connect_tests::generated::echo::v1::{EchoRequest, EchoResponse};
use protovalidate_buffa_connect_tests::pv::echo::v1::EchoServiceValidated;
use tower::ServiceExt as _;

/// Replies with the request's text, so `SECRET-PAYLOAD` fails `^ok`.
struct Echo;

fn none<T>() -> ServiceResult<T> {
    Err(ConnectError::unimplemented("not used"))
}

impl EchoServiceValidated for Echo {
    async fn echo(
        &self,
        _ctx: RequestContext,
        request: ServiceRequest<'_, EchoRequest>,
    ) -> ServiceResult<EchoResponse> {
        Ok(Response::new(EchoResponse {
            text: request.text.into(),
            ..Default::default()
        }))
    }
    async fn repeat(
        &self,
        _ctx: RequestContext,
        _request: ServiceRequest<'_, EchoRequest>,
    ) -> ServiceResult<ServiceStream<EchoResponse>> {
        none()
    }
    async fn collect(
        &self,
        _ctx: RequestContext,
        _requests: InboundStream<EchoRequest>,
    ) -> ServiceResult<EchoResponse> {
        none()
    }
    async fn chat(
        &self,
        _ctx: RequestContext,
        _requests: InboundStream<EchoRequest>,
    ) -> ServiceResult<ServiceStream<EchoResponse>> {
        none()
    }
    async fn relay(
        &self,
        _ctx: RequestContext,
        _requests: InboundStream<EchoResponse>,
    ) -> ServiceResult<ServiceStream<StreamMessage<EchoResponse>>> {
        none()
    }
}

async fn unary(body: &str) -> u16 {
    let router = connectrpc::Router::new().add_service(Arc::new(Validated(Echo)));
    let request = http::Request::post("/echo.v1.EchoService/Echo")
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .unwrap();
    let response = ConnectRpcService::new(router)
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status().as_u16();
    let _ = response.into_body().collect().await.unwrap();
    status
}

/// Records every `tracing` event's fields as text.
#[derive(Clone, Default)]
struct Capture(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for Capture {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::always()
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!("{}={value:?} ", field.name()));
            }
        }
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn a_response_failure_logs_the_field_and_rule_never_the_value() {
    let capture = Capture::default();
    let _guard = tracing::subscriber::set_default(capture.clone());
    tracing::callsite::rebuild_interest_cache();
    let status = unary(r#"{"text": "SECRET-PAYLOAD"}"#).await;
    assert_eq!(status, 500);
    let events = capture.0.lock().unwrap().join("\n");
    assert!(events.contains("rule_id=string.pattern"), "{events}");
    assert!(events.contains("field=text"), "{events}");
    assert!(events.contains("method=\"Echo\""), "{events}");
    assert!(!events.contains("SECRET-PAYLOAD"), "{events}");
}
