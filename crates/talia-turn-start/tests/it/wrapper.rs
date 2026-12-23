//! The session of a run whose first turn carries context is wrapped, and the
//! wrapper answers for the agent's session.

use crate::world::{Scenario, World};

#[tokio::test]
async fn a_run_with_context_learns_whether_the_agents_login_is_still_current() {
    let carried = include_str!("../upstream/recorded/context-with-notes.json");
    let world = World::new(Scenario::read(carried));
    assert_eq!(world.play().await["failed"], false);
    assert_eq!(*world.login_current.lock().unwrap(), Some(true));
}

/// A method with a default that the wrapper leaves out answers for the agent.
#[test]
fn the_delivery_session_passes_every_method_on() {
    let trait_source = include_str!("../../../talia-provider/src/session.rs");
    let (_, rest) = trait_source.split_once("pub trait SessionRuntime").unwrap();
    let (body, _) = rest.split_once("\n}\n").unwrap();
    let methods: Vec<&str> = body
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter_map(|line| {
            line.strip_prefix("async ")
                .unwrap_or(line)
                .strip_prefix("fn ")
        })
        .filter_map(|line| line.split(['(', '<']).next())
        .collect();
    assert!(methods.len() > 40, "{methods:?}");
    let wrapper = include_str!("../../src/delivery.rs");
    let left_out: Vec<&str> = methods
        .into_iter()
        // A helper of the default bodies.
        .filter(|name| *name != "unsupported")
        .filter(|name| !wrapper.contains(&format!("fn {name}(")))
        .collect();
    assert_eq!(left_out, [""; 0]);
}
