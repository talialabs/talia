//! The widgets an agent writes for the Home Screen of the user's phone
//! (`homeWidgets.ts`): the list, the phone's taps, and deleting.
//!
//! [`Widgets::set`] is what upstream's `t3_widget_set` tool calls; upstream
//! serves the widget tools only behind its `home_widgets` flag.

mod rpc;
mod service;

use talia_app::{Feature, Registry};

pub use service::{WidgetError, Widgets};

pub struct WidgetsFeature;

impl Feature for WidgetsFeature {
    fn name(&self) -> &'static str {
        "widgets"
    }

    fn register(&self, app: &mut Registry) {
        let widgets = Widgets::new(app.needs(), app.needs());
        rpc::register(app, &widgets);
        // For the agent tools: one value, so that their changes reach the streams.
        app.provides::<Widgets>(std::sync::Arc::new(widgets));
    }
}
