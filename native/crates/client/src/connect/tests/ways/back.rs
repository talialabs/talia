//! Tailscale goes off, a farther way takes over, and Tailscale comes back: the client goes over to it
//! by itself, and what was sent meanwhile is done once. The door is the machine's Tailscale address.

use tokio::task::LocalSet;

use super::*;
use crate::keys::Gate;
use crate::{Call, Event};

/// As the way over SSH is saved.
const SSH: &str = "http://workshop.ssh.invalid";

struct Outage {
    both: Both,
    farther: &'static str,
    /// Tailscale is on at this computer.
    is_on: watch::Sender<bool>,
    /// The other end of SSH.
    _tunnel: Door,
}

impl Outage {
    /// Connected over Tailscale, with this way behind it.
    async fn begin(farther: &'static str) -> Self {
        let stage = Stage::new().await;
        let door = Door::to(&stage.there.machine, true).await;
        let tunnel = Door::to(&stage.there.machine, true).await;
        *stage.there.paired.lock().expect("the token") = Some(PAIRED.to_owned());
        let account = stage.signed_in().await;
        let behind = if farther == SSH {
            let session = Session {
                origin: tunnel.origin.clone(),
                environment_id: MACHINE.to_owned(),
                label: "A machine".to_owned(),
                token: PAIRED.into(),
            };
            Route::paired(SSH, session)
        } else {
            Route::over_connect(farther, stage.machine(&account).await)
        };
        let gate = Gate::by(door.paired(PAIRED), vec![behind], stage.trust.clone());
        let (is_on, on) = watch::channel(true);
        let numbers = move || -> Vec<std::net::IpAddr> {
            let number = std::net::IpAddr::from([100, 64, 0, 1]);
            on.borrow().then_some(number).into_iter().collect()
        };
        let client = Client::launch_here(gate, numbers);
        let both = Both {
            stage,
            account,
            door,
            client,
        };
        let mut outage = Self {
            both,
            farther,
            is_on,
            _tunnel: tunnel,
        };
        let own = outage.both.door.origin.clone();
        outage.both.over(&own).await;
        outage
    }

    fn sends(&self, number: u64, id: &str) {
        let delete = json!({"type": "thread.delete", "threadId": "thread", "commandId": id});
        let call = Call::command(delete);
        self.both.client.act(Action::Call { number, call });
    }

    /// The commands that the machine got, once there are so many.
    async fn got(&self, count: usize) -> Vec<String> {
        let there = Arc::clone(&self.both.stage.there);
        let got = || there.commands.lock().expect("the commands").clone();
        waits("the commands", || got().len() >= count).await;
        got()
    }

    async fn is_answered(&mut self, number: u64) {
        let answered = async {
            loop {
                match self.both.client.next_event().await.expect("an event") {
                    Event::Answered { number: of, answer } if of == number => return answer,
                    _ => {}
                }
            }
        };
        let answer = tokio::time::timeout(PATIENCE, answered).await;
        answer.expect("in time").expect("it is done");
    }

    fn sockets(&self) -> usize {
        self.both.stage.times("machine/ws")
    }

    /// The whole of it. Tailscale is off at this computer, so its address there does not answer.
    async fn goes_and_comes_back(&mut self) {
        self.is_on.send_replace(false);
        self.both.door.open.send_replace(false);
        self.both.over(self.farther).await;
        self.sends(1, "sent-meanwhile");
        assert_eq!(self.got(1).await, ["sent-meanwhile"]);

        let before = self.sockets();
        self.both.door.open.send_replace(true);
        self.is_on.send_replace(true);
        // The system says nothing, and nobody presses anything.
        passes(10).await;
        let there = Arc::clone(&self.both.stage.there);
        waits("the better way", || there.count("machine/ws") > before).await;
        // The machine may be doing it: it is not cut off, and not asked twice.
        let way = self.both.over(self.farther).await;
        assert_eq!(way.saved, self.farther);
        self.both.stage.there.confirms.send_replace(true);
        self.is_answered(1).await;

        let own = self.both.door.origin.clone();
        let mut broke = false;
        self.both
            .until("the way over Tailscale", |view| {
                broke |= !matches!(view.connection, State::Connected { .. });
                view.way.as_ref().is_some_and(|way| way.saved == own)
            })
            .await;
        assert!(!broke, "the connection ended before the next one was open");
        self.sends(2, "sent-after");
        self.is_answered(2).await;
        assert_eq!(self.got(2).await, ["sent-meanwhile", "sent-after"]);
    }
}

impl Outage {
    /// Tailscale goes and comes back while nothing is sent, and stays for longer than it takes to
    /// be trusted.
    async fn goes_there_and_back(&mut self) {
        self.is_on.send_replace(false);
        self.both.door.open.send_replace(false);
        self.both.over(self.farther).await;
        self.both.door.open.send_replace(true);
        self.is_on.send_replace(true);
        passes(10).await;
        let own = self.both.door.origin.clone();
        self.both.over(&own).await;
        for number in 0..4 {
            passes(10).await;
            // An answer shows that the connection lives, before more time passes.
            self.sends(number, "a-sign-of-life");
            self.is_answered(number).await;
        }
    }
}

/// Until it is so, which takes a moment.
async fn waits(what: &str, done: impl Fn() -> bool) {
    let done = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let done = tokio::time::timeout(PATIENCE, done).await;
    done.unwrap_or_else(|_| panic!("not in time: {what}"));
}

/// So many seconds pass at once.
async fn passes(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

#[tokio::test]
async fn from_ssh_it_goes_back_to_tailscale_and_nothing_is_lost_or_doubled() {
    let story = async { Outage::begin(SSH).await.goes_and_comes_back().await };
    LocalSet::new().run_until(story).await;
}

#[tokio::test]
async fn it_goes_back_a_second_time_from_the_same_ssh() {
    let story = async {
        let mut outage = Outage::begin(SSH).await;
        outage.both.stage.there.confirms.send_replace(true);
        for _ in 0..2 {
            outage.goes_there_and_back().await;
        }
    };
    LocalSet::new().run_until(story).await;
}

#[tokio::test]
async fn from_talia_connect_it_goes_back_to_tailscale_and_nothing_is_lost_or_doubled() {
    let story = async {
        let mut outage = Outage::begin(ACCOUNT).await;
        outage.goes_and_comes_back().await;
        outage.both.nothing_was_mixed();
    };
    LocalSet::new().run_until(story).await;
}
