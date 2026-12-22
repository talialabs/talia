//! The `workflows.*` methods (`ws.ts`). The server decodes each payload with
//! upstream's schema and checks the scope before it arrives here.

use std::sync::Arc;

use axum::http::Method;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest};
use talia_kernel::TaskHooks;

use crate::engine::RunError;
use crate::error::Error;
use crate::hooks;
use crate::service::Service;
use crate::streams::{Counts, Subscribe};

fn wire(error: &Error) -> RpcError {
    match error {
        Error::Store(error) | Error::Run(RunError::Store(error)) => {
            RpcError::Die(error.to_string())
        }
        refused => RpcError::Fail(json!({
            "_tag": "WorkflowRequestError",
            "message": refused.to_string(),
        })),
    }
}

fn answer<T: Serialize>(result: T) -> Result<Value, RpcError> {
    serde_json::to_value(result).map_err(|error| RpcError::Die(error.to_string()))
}

fn text(request: &RpcRequest, field: &str) -> String {
    request.payload[field]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// Registers a method that answers from the service and the request.
macro_rules! unary {
    ($app:ident, $service:ident, $method:literal, |$held:ident, $request:ident| $body:block) => {{
        let service = $service.clone();
        $app.unary($method, move |$request: RpcRequest| {
            let $held = service.clone();
            async move { $body }
        });
    }};
}

pub(crate) fn register(app: &mut Registry, service: &Arc<Service>) {
    let tasks = app.wants::<dyn TaskHooks>();
    app.http(
        Method::POST,
        hooks::ROUTE,
        hooks::route(service.clone(), tasks),
    );
    app.stream("workflows.subscribe", Subscribe(service.clone()));
    app.stream("workflows.counts", Counts(service.clone()));
    unary!(app, service, "workflows.get", |service, request| {
        match service.get(&text(&request, "runId")).await {
            Ok(detail) => answer(detail),
            Err(error) => Err(wire(&error)),
        }
    });
    unary!(app, service, "workflows.about", |service, request| {
        match service.about(&request.payload).await {
            Ok(about) => answer(about),
            Err(error) => Err(wire(&error)),
        }
    });
    // Questions are not built: with the switch on there is no run that asks one.
    unary!(app, service, "workflows.answer", |service, request| {
        not_built(&service, &request).await
    });
    unary!(app, service, "workflows.resume", |service, request| {
        match service.resume(&text(&request, "runId")).await {
            Ok(()) => Ok(Value::Null),
            Err(error) => Err(wire(&error)),
        }
    });
    unary!(app, service, "workflows.cancel", |service, request| {
        let reason = request.payload["reason"].as_str().map(str::to_owned);
        match service.cancel(&text(&request, "runId"), reason).await {
            Ok(()) => Ok(Value::Null),
            Err(error) => Err(wire(&error)),
        }
    });
    unary!(
        app,
        service,
        "workflows.getDefinition",
        |service, _request| { answer(service.read_definitions().await) }
    );
    unary!(
        app,
        service,
        "workflows.saveDefinition",
        |service, request| {
            let name = text(&request, "name");
            let source = text(&request, "source");
            answer(service.save_definition(&name, &source).await)
        }
    );
    unary!(
        app,
        service,
        "workflows.deleteDefinition",
        |service, request| { answer(service.delete_definition(&text(&request, "name")).await) }
    );
}

async fn not_built(service: &Service, request: &RpcRequest) -> Result<Value, RpcError> {
    match service.runnable().await {
        Ok(_) => Err(wire(&Error::RunNotFound(text(request, "runId")))),
        Err(error) => Err(wire(&error)),
    }
}
