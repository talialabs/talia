//! What talia's server says beside upstream's state of a link: how the one who asks could link this
//! machine, and what to run on it instead.

use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::Arc;
use talia_app::{Feature, Registry};
use talia_auth::{ConnectRight, ConnectRights};

use crate::apps::ID;
use crate::service::{Linked, descriptor};

/// Stands for `talia-auth`.
#[derive(Clone, Copy)]
pub struct Rights(pub Option<ConnectRight>);

#[async_trait]
impl ConnectRights for Rights {
    async fn connect_right(&self, _: &str) -> Option<ConnectRight> {
        self.0
    }
}

impl Feature for Rights {
    fn name(&self) -> &'static str {
        "rights"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ConnectRights>(Arc::new(*self));
    }
}

async fn server(right: Option<ConnectRight>) -> Linked {
    let mut server = Linked::new(ID, &[3; 32], descriptor(ID)).await;
    server.has_ids();
    server.rights = Some(Rights(right));
    server.start().await;
    server
}

#[tokio::test]
async fn it_says_how_the_one_who_asks_could_link_it_and_upstreams_apps_pass_over_that() {
    let recorded = include_str!("../upstream/expected/state.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    for (right, word) in [
        (ConnectRight::Has, "has"),
        (ConnectRight::Press, "press"),
        (ConnectRight::SignIn, "signIn"),
        (ConnectRight::Never, "never"),
    ] {
        let mut server = server(Some(right)).await;
        let state = server.state().await;
        assert_eq!(state["connectRight"], word);
        // This server's data is not where it usually is, so its call says where.
        let command = state["connectCommand"].as_str().unwrap();
        let (command, data) = command.split_once(" --base-dir ").unwrap();
        assert_eq!(command, "~/.local/share/talia-app/talia connect");
        assert!(data.contains(server.dir.path().to_str().unwrap()), "{data}");

        let names =
            |state: &Value| -> Vec<String> { state.as_object().unwrap().keys().cloned().collect() };
        assert_eq!(names(&state), names(&recorded["answer"]));
        server.stop().await;
    }
    let read = recorded["read"].as_object().unwrap();
    assert_eq!(read["linkableHere"], json!(false));
    assert!(!read.contains_key("connectRight") && !read.contains_key("connectCommand"));
}

#[tokio::test]
async fn what_it_cannot_read_it_does_not_say() {
    let mut server = server(None).await;
    assert_eq!(server.state().await.get("connectRight"), None);
    server.stop().await;
}
