//! Validation around a Connect service: requests before the handler,
//! responses after it, and every item of a stream in both directions.
//!
//! The plugin's `validated_services` option generates, for each service
//! `Foo`, a `FooValidated` trait that mirrors connect's `Foo` trait but
//! requires every response body and stream item to implement
//! [`Validate`], and an `impl Foo for Validated<S>` for every
//! `S: FooValidated`. Register `Validated(service)` in place of the service:
//!
//! - a request that fails validation is rejected with `invalid_argument`
//!   (see [`ValidationError::into_connect_error`]) and the handler is never
//!   called;
//! - a response that fails becomes `internal`; its body is never encoded;
//! - a server-stream item that fails ends the stream with `internal`;
//! - a client-stream item that fails is yielded to the handler as an
//!   `invalid_argument` error and ends the inbound stream, and the call
//!   ends with that error whatever the handler returns afterwards.
//!
//! Response failures are reported with the field path and rule id of each
//! violation (with the `tracing` feature, as a `tracing` error event), never
//! with field values.
//!
//! Message bodies, buffa views ([`OwnedView`]), [`MaybeBorrowed`] and
//! [`StreamMessage`] all implement [`Validate`], so handlers keep returning
//! zero-copy bodies.

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use buffa::view::{OwnedView, ViewReborrow};
use connectrpc::{
    ConnectError, HasMessageView, InboundStream, MaybeBorrowed, ServiceStream, StreamMessage,
};
use futures_core::Stream;

use crate::{Validate, ValidationError};

/// A service whose requests, responses and stream items are validated.
/// See the [module docs](self).
#[derive(Debug, Clone, Copy, Default)]
pub struct Validated<S>(pub S);

impl<V> Validate for OwnedView<V>
where
    V: ViewReborrow,
    for<'b> V::Reborrowed<'b>: Validate,
{
    fn validate(&self) -> Result<(), ValidationError> {
        self.reborrow().validate()
    }
}

/// Validates whichever side it holds.
impl<M: Validate, V: Validate> Validate for MaybeBorrowed<M, V> {
    fn validate(&self) -> Result<(), ValidationError> {
        match self {
            Self::Owned(m) => m.validate(),
            Self::Borrowed(v) => v.validate(),
        }
    }
}

/// Validates through the item's view, whatever built it (a received item
/// echoed back, `from_message`, or `from_owned_view`).
impl<M> Validate for StreamMessage<M>
where
    M: HasMessageView,
    for<'b> M::View<'static>: ViewReborrow<Reborrowed<'b> = M::View<'b>>,
    for<'b> M::View<'b>: Validate,
{
    fn validate(&self) -> Result<(), ValidationError> {
        self.view().validate()
    }
}

/// A request: `invalid_argument` with the violations, or `internal` when the
/// rules themselves failed to evaluate.
///
/// # Errors
///
/// When `request` fails validation.
#[doc(hidden)]
pub fn check_request<V: Validate + ?Sized>(request: &V) -> Result<(), ConnectError> {
    request
        .validate()
        .map_err(ValidationError::into_connect_error)
}

/// A response body or stream item: `internal`, reported without values.
///
/// # Errors
///
/// When `body` fails validation.
#[doc(hidden)]
pub fn check_response<B: Validate + ?Sized>(
    service: &'static str,
    method: &'static str,
    body: &B,
) -> Result<(), ConnectError> {
    body.validate().map_err(|error| {
        report_response(service, method, &error);
        ConnectError::internal("response validation failed")
    })
}

/// Reports a response that failed validation: each violation's field path
/// and rule id, never its value.
fn report_response(service: &'static str, method: &'static str, error: &ValidationError) {
    #[cfg(feature = "tracing")]
    {
        if let Some(reason) = error
            .compile_error
            .as_deref()
            .or(error.runtime_error.as_deref())
        {
            tracing::error!(service, method, reason, "response validation could not run");
        }
        for violation in &error.violations {
            tracing::error!(
                service,
                method,
                field = %violation.field,
                rule_id = %violation.rule_id,
                "response failed validation"
            );
        }
    }
    #[cfg(not(feature = "tracing"))]
    {
        let _ = (service, method, error);
    }
}

/// Validates each item of a server stream; the first that fails is
/// replaced by an `internal` error and ends the stream.
#[doc(hidden)]
pub fn server_stream<T>(
    service: &'static str,
    method: &'static str,
    inner: ServiceStream<T>,
) -> ServiceStream<T>
where
    T: Validate + Send + 'static,
{
    Box::pin(Outbound {
        service,
        method,
        inner,
        guard: None,
        done: false,
    })
}

struct Outbound<T> {
    service: &'static str,
    method: &'static str,
    inner: ServiceStream<T>,
    /// A bidirectional call's inbound guard: once it holds an error, the
    /// call ends with it.
    guard: Option<InboundGuard>,
    done: bool,
}

impl<T: Validate> Stream for Outbound<T> {
    type Item = Result<T, ConnectError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        if let Some(error) = self.guard.as_ref().and_then(InboundGuard::error) {
            self.done = true;
            return Poll::Ready(Some(Err(error)));
        }
        let polled = self.inner.as_mut().poll_next(cx);
        match polled {
            Poll::Ready(Some(Ok(item))) => match check_response(self.service, self.method, &item) {
                Ok(()) => Poll::Ready(Some(Ok(item))),
                Err(error) => {
                    self.done = true;
                    Poll::Ready(Some(Err(error)))
                }
            },
            Poll::Ready(Some(Err(error))) => {
                self.done = true;
                Poll::Ready(Some(Err(self
                    .guard
                    .as_ref()
                    .and_then(InboundGuard::error)
                    .unwrap_or(error))))
            }
            Poll::Ready(None) => {
                self.done = true;
                Poll::Ready(self.guard.as_ref().and_then(InboundGuard::error).map(Err))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Records the first invalid item of a client stream, so the call ends with
/// it whatever the handler returns.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct InboundGuard(Arc<Mutex<Option<ConnectError>>>);

impl InboundGuard {
    fn error(&self) -> Option<ConnectError> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, error: ConnectError) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(error);
        }
    }

    /// The handler's result, unless an inbound item failed validation.
    ///
    /// # Errors
    ///
    /// The inbound item's `invalid_argument`, or the handler's own error.
    pub fn finish<T>(&self, result: Result<T, ConnectError>) -> Result<T, ConnectError> {
        self.error().map_or(result, Err)
    }

    /// Ends a bidirectional call's outbound stream with the inbound error,
    /// if any, and validates each outbound item.
    pub fn server_stream<T>(
        &self,
        service: &'static str,
        method: &'static str,
        inner: ServiceStream<T>,
    ) -> ServiceStream<T>
    where
        T: Validate + Send + 'static,
    {
        Box::pin(Outbound {
            service,
            method,
            inner,
            guard: Some(self.clone()),
            done: false,
        })
    }
}

/// Validates each item of a client stream. The first that fails is yielded
/// as an `invalid_argument` error, ends the stream, and is recorded in the
/// returned guard.
#[doc(hidden)]
pub fn client_stream<M>(inner: InboundStream<M>) -> (InboundStream<M>, InboundGuard)
where
    M: HasMessageView + Send + 'static,
    StreamMessage<M>: Validate + Send,
{
    let guard = InboundGuard::default();
    let stream = Inbound {
        inner,
        guard: guard.clone(),
        done: false,
    };
    (Box::pin(stream), guard)
}

struct Inbound<M: HasMessageView> {
    inner: InboundStream<M>,
    guard: InboundGuard,
    done: bool,
}

impl<M> Stream for Inbound<M>
where
    M: HasMessageView,
    StreamMessage<M>: Validate,
{
    type Item = Result<StreamMessage<M>, ConnectError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(Ok(item))) => match check_request(&item) {
                Ok(()) => Poll::Ready(Some(Ok(item))),
                Err(error) => {
                    self.done = true;
                    self.guard.set(error.clone());
                    Poll::Ready(Some(Err(error)))
                }
            },
            other => other,
        }
    }
}
