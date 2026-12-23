//! Why there is no connection, in the web app's words (`connection/diagnosis.ts`), as far as a
//! server that is reached directly goes.

use crate::connection::State;

/// What the client says when the server refuses the session.
pub const SIGN_IN: &str = "This server needs a new pairing link.";

/// Which part failed. None while nothing has, and where the reason itself says it best.
#[must_use]
pub fn headline(state: &State, host: &str, last_reason: Option<&str>) -> Option<String> {
    let silent = || Some(format!("talia on {host} did not answer"));
    match state {
        State::Connected { .. } | State::Connecting { failures: 0 } => None,
        State::Connecting { .. } => last_reason.and_then(|_| silent()),
        State::Waiting { .. } => silent(),
        State::Blocked { reason, .. } if reason == SIGN_IN => {
            Some(format!("talia on {host} did not accept this device"))
        }
        State::Blocked { .. } => None,
    }
}

/// The countdown to the next attempt, `left` milliseconds from now.
#[must_use]
pub fn countdown(left: i64) -> String {
    let seconds = (left + 999).div_euclid(1_000);
    if seconds > 0 {
        format!("Trying again in {seconds}s")
    } else {
        "Trying again".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seconds_left_are_counted_up_to_the_next_one() {
        assert_eq!(countdown(4_000), "Trying again in 4s");
        assert_eq!(countdown(3_001), "Trying again in 4s");
        assert_eq!(countdown(1), "Trying again in 1s");
        assert_eq!(countdown(0), "Trying again");
        assert_eq!(countdown(-5), "Trying again");
    }
}
