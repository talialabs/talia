//! What a person reads when a session cannot be opened: upstream's words, and
//! never what the agent wrote.

use talia_acp::testing::{Agent, Plain, Reply, Session, open_input, usual};
use talia_provider::AdapterError;
use talia_provider::failure::{FailureInput, provider_failure};

fn shown(error: &AdapterError) -> String {
    let failure = provider_failure(FailureInput {
        cause: Some(error),
        ..FailureInput::default()
    });
    failure.message.to_string()
}

#[tokio::test]
async fn a_signed_out_agent_says_how_to_sign_in() {
    let usual = usual();
    let agent = Agent::new(move |method, params| match method {
        "session/new" => Reply::Error(-32000, "no login, token=abc123".to_owned()),
        _ => usual(method, params),
    });
    let opened = Session::open(&agent, Plain::default(), open_input("full-access", None)).await;
    let error = opened.err().expect("the agent refuses");
    assert!(matches!(
        error,
        AdapterError::OpenSession {
            requires_sign_in: true,
            ..
        }
    ));
    assert_eq!(
        shown(&error),
        "The provider needs you to sign in. Sign in from its provider settings or with its own \
         CLI or app, then retry the turn."
    );
}

#[tokio::test]
async fn an_agent_that_exits_while_it_opens_says_how_and_none_of_its_output() {
    let usual = usual();
    let agent = Agent::new(move |method, params| match method {
        "session/new" => Reply::Later,
        _ => usual(method, params),
    })
    .writing("Authorization: Bearer abc123, the key of a private project");
    let opening = Session::open(&agent, Plain::default(), open_input("full-access", None));
    let dying = async {
        agent.heard("session/new").await;
        agent.die(0);
    };
    let (opened, ()) = tokio::join!(opening, dying);
    let error = opened.err().expect("the agent is gone");
    assert_eq!(
        shown(&error),
        "The provider session could not be opened: the provider process exited after signal \
         SIGKILL. Check the server logs for the provider's output, then retry the turn."
    );
}
