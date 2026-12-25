//! Event dispatch, window listeners, and uncaught exception reporting.

use blitz_dom::NodeId;
use blitz_traits::events::{DomEvent, DomEventData, EventState};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsError, JsResult, JsString, JsValue, js_string};

use super::ScriptRuntime;
use crate::dom::event::{EventRef, create_event, create_event_for_dom_event};
use crate::dom::{dom_ctx, js_str, node_wrapper};
use crate::state::{DomCtx, Listener};

/// Report an unhandled JavaScript error: record it in the runtime state for the
/// embedder to collect via
/// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors),
/// then fire an `error` event at the window (the HTML "report an exception"
/// steps) so that `window.onerror` / `addEventListener("error")` handlers
/// observe it.
pub(super) fn report_js_error(ctx: &DomCtx, context: &mut Context, what: &str, error: &JsError) {
    #[cfg(feature = "tracing")]
    tracing::error!("Uncaught JS error in {what}: {error}");
    let already_dispatching = {
        let mut state = ctx.state.borrow_mut();
        state.record_error(format!("Uncaught JS error in {what}: {error}"));
        std::mem::replace(&mut state.dispatching_error_event, true)
    };
    if already_dispatching {
        return;
    }
    dispatch_error_event(ctx, context, error);
    ctx.state.borrow_mut().dispatching_error_event = false;
}

/// Fire an `ErrorEvent`-shaped `error` event at the window for an uncaught
/// exception. Exceptions thrown by the handlers themselves are recorded (via
/// [`report_js_error`]) but do not fire further `error` events.
fn dispatch_error_event(ctx: &DomCtx, context: &mut Context, error: &JsError) {
    let listeners: Vec<Listener> = {
        let mut state = ctx.state.borrow_mut();
        match state.window_listeners.get_mut("error") {
            Some(listeners) => {
                let cloned = listeners.clone();
                listeners.retain(|l| !l.once);
                cloned
            }
            None => Vec::new(),
        }
    };
    let onerror = context
        .global_object()
        .get(js_string!("onerror"), context)
        .ok()
        .and_then(|handler| handler.as_object().filter(|h| h.is_callable()));
    if listeners.is_empty() && onerror.is_none() {
        return;
    }

    let global: JsValue = context.global_object().into();
    let event_obj = create_event(ctx, "error", false, true, &global, context);
    crate::dom::define_value(&event_obj, "currentTarget", global.clone(), context);
    let error_value = error
        .clone()
        .into_opaque(context)
        .unwrap_or_else(|_| js_str(&error.to_string()));
    let message = error_value
        .as_object()
        .and_then(|obj| obj.get(js_string!("message"), context).ok())
        .filter(|message| message.is_string())
        .unwrap_or_else(|| js_str(&error.to_string()));
    crate::dom::define_value(&event_obj, "message", message.clone(), context);
    crate::dom::define_value(&event_obj, "filename", js_str(""), context);
    crate::dom::define_value(&event_obj, "lineno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "colno", JsValue::from(0), context);
    crate::dom::define_value(&event_obj, "error", error_value.clone(), context);

    for listener in listeners {
        if let Err(error) = listener
            .callback
            .call(&global, &[event_obj.clone().into()], context)
        {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
    // `window.onerror(message, source, lineno, colno, error)`
    if let Some(handler) = onerror {
        let args = [
            message,
            js_str(""),
            JsValue::from(0),
            JsValue::from(0),
            error_value,
        ];
        if let Err(error) = handler.call(&global, &args, context) {
            report_js_error(ctx, context, "error event listener", &error);
        }
    }
}

/// The function that is the `on<event>` property of a node, or of the window.
fn own_handler(
    ctx: &DomCtx,
    place: Option<NodeId>,
    on_name: &JsString,
    context: &mut Context,
) -> Option<JsObject> {
    let owner = match place {
        // Only what a script has had in hand can have one.
        Some(node_id) => ctx.state.borrow().node_wrappers.get(&node_id).cloned()?,
        None => context.global_object(),
    };
    let handler = owner.get(on_name.clone(), context).ok()?;
    handler.as_object().filter(|handler| handler.is_callable())
}

impl ScriptRuntime {
    /// Install the `<body onload="...">` attribute (if any) as the window's
    /// `load` event handler, per the HTML spec (event handler attributes on
    /// `<body>` apply to the window). Handlers assigned to `window.onload` by
    /// scripts take precedence.
    pub fn install_body_onload_attribute(&mut self) {
        let code: Option<String> = {
            let doc = self.ctx.doc.borrow();
            let mut stack = vec![doc.root_node().id];
            let mut code = None;
            while let Some(node_id) = stack.pop() {
                let Some(node) = doc.get_node(node_id) else {
                    continue;
                };
                if let Some(element) = node.element_data() {
                    if element.name.local == blitz_dom::local_name!("body") {
                        code = element
                            .attr(blitz_dom::local_name!("onload"))
                            .map(str::to_string);
                        break;
                    }
                }
                stack.extend(node.children.iter().rev().copied());
            }
            code
        };
        let Some(code) = code else { return };

        // Don't override a handler assigned via `window.onload = ...`
        let already_set = self
            .context
            .global_object()
            .get(js_string!("onload"), &mut self.context)
            .ok()
            .and_then(|value| value.as_object())
            .is_some_and(|obj| obj.is_callable());
        if already_set {
            return;
        }

        let script = format!("window.onload = function (event) {{\n{code}\n}};");
        self.eval_internal(&script, "<body onload attribute>");
    }

    /// Dispatch a Blitz DOM event to JavaScript event listeners registered on its target and on
    /// what that is in, up to the window.
    ///
    /// Returns `true` if any listener was invoked.
    pub fn dispatch_dom_event(&mut self, event: &DomEvent, event_state: &mut EventState) -> bool {
        if let DomEventData::PointerMove(pointer) = &event.data {
            let at = (f64::from(pointer.client_x()), f64::from(pointer.client_y()));
            let state = &mut *self.ctx.state.borrow_mut();
            let before = state.pointer_at.replace(at).unwrap_or(at);
            state.pointer_moved = (at.0 - before.0, at.1 - before.1);
        }
        let name = event.name().to_string();
        let any_called = self.dispatch_event_inner(
            event.target,
            &name,
            event.bubbles,
            |ctx, target, context| create_event_for_dom_event(ctx, event, target, context),
            event_state,
        );

        if any_called {
            self.run_jobs("event microtasks");
        }

        any_called
    }

    /// Dispatch an event named `name` to `target`, using `make_event` to lazily
    /// construct the JS event object: down from the window to the listeners that capture, and
    /// back up to the others. Returns `true` if any listener was invoked.
    fn dispatch_event_inner(
        &mut self,
        target: NodeId,
        name: &str,
        bubbles: bool,
        make_event: impl FnOnce(&DomCtx, &JsValue, &mut Context) -> JsObject,
        event_state: &mut EventState,
    ) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;
        let on_name = JsString::from(format!("on{name}"));

        // The target, what it is in, and `None` for the window. That hears nothing of what
        // happens to a node outside of the document, nor of a node that has loaded.
        let mut path: Vec<Option<NodeId>> = Vec::with_capacity(16);
        {
            let doc = ctx.doc.borrow();
            let parent = |id: &NodeId| doc.get_node(*id).and_then(|node| node.parent);
            path.extend(std::iter::successors(Some(target), parent).map(Some));
            if path.last() == Some(&Some(doc.root_node().id)) && name != "load" {
                path.push(None);
            }
        }

        // Fast path: bail if nobody hears an event of this type
        let is_registered = {
            let state = ctx.state.borrow();
            path.iter().any(|place| {
                let map = match place {
                    Some(node_id) => state.node_listeners.get(node_id),
                    None => Some(&state.window_listeners),
                };
                map.and_then(|map| map.get(name)).is_some_and(|listeners| !listeners.is_empty())
            })
        };
        let own = |place: &Option<NodeId>| own_handler(&ctx, *place, &on_name, context).is_some();
        if !is_registered && !path.iter().any(own) {
            return false;
        }

        let meant = Some(target);
        let target: JsValue = node_wrapper(&ctx, target, context).into();
        let event_obj = make_event(&ctx, &target, context);

        // `window.event`: the event being dispatched is readable from the global
        // object for the duration of the dispatch, for listeners written against
        // the old IE-style API (`window.event.keyCode`) rather than the argument.
        let window = context.global_object();
        let previous_event = window
            .get(JsString::from("event"), context)
            .unwrap_or(JsValue::undefined());
        crate::dom::define_value(&window, "event", event_obj.clone().into(), context);
        let is_set = |flag: fn(&EventRef) -> &std::cell::Cell<bool>| {
            event_obj.downcast_ref::<EventRef>().is_some_and(|event| flag(&event).get())
        };

        let mut any_called = false;
        let down = path.iter().rev().map(|place| (*place, true));
        let up = path[..if bubbles { path.len() } else { 1 }].iter().map(|place| (*place, false));
        for (place, captures) in down.chain(up) {
            if is_set(|event| &event.stopped) {
                break;
            }
            let listeners: Vec<Listener> = {
                let mut state = ctx.state.borrow_mut();
                let all = state.listeners(place, name).map_or(&[][..], |all| all);
                all.iter().filter(|one| one.capture == captures).cloned().collect()
            };
            // An `on<event>` property is heard after the others.
            let own = (!captures).then(|| own_handler(&ctx, place, &on_name, context)).flatten();
            if listeners.is_empty() && own.is_none() {
                continue;
            }

            let current: JsValue = match place {
                Some(node_id) => node_wrapper(&ctx, node_id, context).into(),
                None => window.clone().into(),
            };
            crate::dom::define_value(&event_obj, "currentTarget", current.clone(), context);
            let phase = match (place == meant, captures) {
                (true, _) => 2,
                (false, true) => 1,
                (false, false) => 3,
            };
            crate::dom::define_value(&event_obj, "eventPhase", JsValue::from(phase), context);
            for listener in listeners {
                // One before it may have taken it back.
                let is_there = {
                    let mut state = ctx.state.borrow_mut();
                    state.listeners(place, name).is_some_and(|all| {
                        let at = all.iter().position(|one| {
                            JsObject::equals(&one.callback, &listener.callback)
                                && one.capture == captures
                        });
                        if let Some(at) = at.filter(|_| listener.once) {
                            all.remove(at);
                        }
                        at.is_some()
                    })
                };
                if !is_there {
                    continue;
                }
                any_called = true;
                let given = [event_obj.clone().into()];
                if let Err(error) = listener.callback.call(&current, &given, context) {
                    report_js_error(&ctx, context, "event listener", &error);
                }
                if is_set(|event| &event.stopped_immediate) {
                    break;
                }
            }
            if let Some(own) = own.filter(|_| !is_set(|event| &event.stopped_immediate)) {
                any_called = true;
                match own.call(&current, &[event_obj.clone().into()], context) {
                    // `return false` is `preventDefault()` there.
                    Ok(answer) if answer.as_boolean() == Some(false) => {
                        if let Some(event) = event_obj.downcast_ref::<EventRef>() {
                            event.prevent();
                        }
                    }
                    Ok(_) => {}
                    Err(error) => report_js_error(&ctx, context, "event listener", &error),
                }
            }
        }

        crate::dom::define_value(&event_obj, "currentTarget", JsValue::null(), context);
        crate::dom::define_value(&event_obj, "eventPhase", JsValue::from(0), context);
        crate::dom::define_value(&window, "event", previous_event, context);

        // Feed `preventDefault` / `stopPropagation` back into Blitz
        if is_set(|event| &event.prevented) {
            event_state.prevent_default();
        }
        if is_set(|event| &event.stopped) {
            event_state.stop_propagation();
        }
        if any_called {
            event_state.request_redraw();
        }

        any_called
    }

    /// Dispatch a simple event (e.g. `DOMContentLoaded`) targeting the document node
    pub fn dispatch_document_event(&mut self, name: &str) -> bool {
        let root_id = self.ctx.doc.borrow().root_node().id;
        let mut event_state = EventState::default();
        let ran = self.dispatch_event_inner(
            root_id,
            name,
            true,
            |ctx, target, context| create_event(ctx, name, true, false, target, context),
            &mut event_state,
        );
        if ran {
            self.run_jobs("event microtasks");
        }
        ran
    }

    /// Dispatch a simple event (e.g. `load`) targeting the window
    pub fn dispatch_window_event(&mut self, name: &str) -> bool {
        let ctx = self.ctx.clone();
        let context = &mut self.context;

        let listeners: Vec<Listener> = {
            let mut state = ctx.state.borrow_mut();
            match state.window_listeners.get_mut(name) {
                Some(listeners) => {
                    let cloned = listeners.clone();
                    listeners.retain(|l| !l.once);
                    cloned
                }
                None => Vec::new(),
            }
        };

        let global: JsValue = context.global_object().into();
        let event_obj = create_event(&ctx, name, false, false, &global, context);
        crate::dom::define_value(&event_obj, "currentTarget", global.clone(), context);

        let mut any_called = false;
        for listener in listeners {
            any_called = true;
            if let Err(error) =
                listener
                    .callback
                    .call(&global, &[event_obj.clone().into()], context)
            {
                report_js_error(&ctx, context, "event listener", &error);
            }
        }

        // `window.onload = ...` style handler
        let on_name = JsString::from(format!("on{name}"));
        if let Ok(handler) = context.global_object().get(on_name, context) {
            if let Some(handler) = handler.as_object() {
                if handler.is_callable() {
                    any_called = true;
                    if let Err(error) = handler.call(&global, &[event_obj.into()], context) {
                        report_js_error(&ctx, context, "event listener", &error);
                    }
                }
            }
        }

        if any_called {
            self.run_jobs("event microtasks");
        }
        any_called
    }
}

/// `capture` and `once` of what `addEventListener` was given: a boolean, or an object with them.
pub(crate) fn listener_options(
    options: Option<&JsValue>,
    context: &mut Context,
) -> JsResult<(bool, bool)> {
    let Some(options) = options else {
        return Ok((false, false));
    };
    let Some(object) = options.as_object() else {
        return Ok((options.to_boolean(), false));
    };
    let capture = object.get(js_string!("capture"), context)?.to_boolean();
    let once = object.get(js_string!("once"), context)?.to_boolean();
    Ok((capture, once))
}

/// Adds a listener, unless it is there already.
pub(crate) fn add_listener(listeners: &mut Vec<Listener>, new: Listener) {
    let is_new = |one: &Listener| {
        !JsObject::equals(&one.callback, &new.callback) || one.capture != new.capture
    };
    if listeners.iter().all(is_new) {
        listeners.push(new);
    }
}

pub(super) fn window_add_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event_type =
        crate::dom::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let Some(callback) = args
        .get(1)
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(JsValue::undefined());
    };

    let (capture, once) = listener_options(args.get(2), context)?;
    let mut state = ctx.state.borrow_mut();
    let listeners = state.window_listeners.entry(event_type).or_default();
    add_listener(listeners, Listener { callback, capture, once });
    Ok(JsValue::undefined())
}

pub(super) fn window_remove_event_listener(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let event_type =
        crate::dom::to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let Some(callback) = args.get(1).and_then(|value| value.as_object()) else {
        return Ok(JsValue::undefined());
    };

    let (capture, _) = listener_options(args.get(2), context)?;
    let mut state = ctx.state.borrow_mut();
    if let Some(listeners) = state.window_listeners.get_mut(&event_type) {
        listeners.retain(|l| !(JsObject::equals(&l.callback, &callback) && l.capture == capture));
    }
    Ok(JsValue::undefined())
}
