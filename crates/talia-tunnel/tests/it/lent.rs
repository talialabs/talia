//! The server's keeper with a tunnel that another part of the server has.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Phase, PublicHost, Registry, ServerOptions, assemble};
use talia_kernel::Env;
use talia_prims::{SeededRandom, Uuids};
use talia_tunnel::{Lent, Loan, Setting, State, TunnelFeature};
use tokio_util::sync::CancellationToken;

use crate::support::{Bench, HOST, PORT, token, until};

const LENT: &str = "prod-1.example.org";
/// How often the keeper looks at the files.
const LOOK: Duration = Duration::from_secs(2);

/// What the feature needs, and what is asked of it.
struct Around<'a> {
    bench: &'a Bench,
    lent: OnceLock<Need<Lent>>,
    public: OnceLock<Need<dyn PublicHost>>,
}

impl Feature for Around<'_> {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(self.bench.clock.clone());
        let random = Arc::new(SeededRandom::from_number(1));
        app.provides(Arc::new(Env {
            uuids: Arc::new(Uuids::new(random, clock.clone())),
            clock,
        }));
        let folder = self.bench.folder.path().to_owned();
        app.provides(Arc::new(ServerOptions {
            host: None,
            port: PORT,
            base_dir: folder.clone(),
            state_dir: folder.clone(),
            cwd: folder,
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }));
        let _ = self.lent.set(app.needs());
        let _ = self.public.set(app.needs());
    }
}

struct Server {
    app: App,
    lent: Arc<Lent>,
    public: Arc<dyn PublicHost>,
}

async fn server(bench: &Bench) -> Server {
    let around = Around {
        bench,
        lent: OnceLock::new(),
        public: OnceLock::new(),
    };
    let tunnel = TunnelFeature::default().reading(Arc::clone(&bench.variables));
    let app = assemble(&[&around, &tunnel]).unwrap();
    for (_, _, hook) in app.start.iter().filter(|it| it.0 == Phase::Welcome) {
        hook(CancellationToken::new()).await.unwrap();
    }
    Server {
        app,
        lent: Arc::clone(around.lent.get().unwrap().get()),
        public: Arc::clone(around.public.get().unwrap().get()),
    }
}

impl Server {
    fn held(&self) -> Option<(String, State)> {
        let held = self.lent.held().borrow().clone();
        held.map(|held| (held.id, held.state))
    }
}

fn loan(bench: &Bench, id: &str) -> Loan {
    let token_file: PathBuf = bench.folder.path().join("secrets").join(id);
    std::fs::copy(bench.token_file(), &token_file).unwrap();
    Loan {
        setting: Setting {
            host: LENT.parse().unwrap(),
            token_file,
        },
        id: id.to_owned(),
    }
}

/// The program that was started last has the token of this name.
fn runs_with(bench: &Bench, name: &str) -> bool {
    let starts = bench.read("starts");
    starts.lines().last().is_some_and(|it| it.ends_with(name))
}

#[tokio::test]
async fn a_lent_tunnel_is_held_open_and_makes_way_for_the_users_own() {
    let bench = Bench::new().await;
    // What the program says that it hands on, for the one that comes next.
    let leads = |host: &str| {
        bench.metrics.leads(&format!(
            r#"{{"hostname":"{host}","service":"http://127.0.0.1:{PORT}"}},"#
        ));
    };
    leads(LENT);
    let server = server(&bench).await;
    assert_eq!(server.held(), None);
    assert_eq!(server.public.configured(), None);

    // Without waiting for the next look at the files.
    server.lent.lend(loan(&bench, "one"));
    let open = |id: &str| Some((id.to_owned(), State::Connected));
    until("the lent tunnel", || server.held() == open("one")).await;
    assert_eq!(server.public.serving().as_deref(), Some(LENT));
    assert!(runs_with(&bench, "/secrets/one"));
    let program = server.lent.held().borrow().clone().unwrap().program;
    let program = program.unwrap();
    assert!(program.connected && program.connections > 0, "{program:?}");
    assert_eq!(program.protocol, Some("quic"));
    // `talia tunnel status` is about the user's own.
    assert_eq!(bench.read("status.json"), "");

    // The same one again changes nothing; one with a new token does.
    server.lent.lend(loan(&bench, "one"));
    bench.clock.advance(LOOK).await;
    assert_eq!((bench.starts(), server.held()), (1, open("one")));
    server.lent.lend(loan(&bench, "two"));
    until("the second", || server.held() == open("two")).await;
    assert!(runs_with(&bench, "/secrets/two"));
    assert_eq!(bench.read("ends").lines().count(), 1);

    leads(HOST);
    let own = json!({ "host": HOST, "setUpAt": "then" });
    std::fs::write(bench.path("setting.json"), own.to_string()).unwrap();
    bench.clock.advance(LOOK).await;
    let serves_own = || server.public.serving().as_deref() == Some(HOST);
    until("the user's own", serves_own).await;
    assert_eq!(server.held(), None);
    assert!(runs_with(&bench, &bench.token_file().display().to_string()));
    let told: Value = serde_json::from_str(&bench.read("status.json")).unwrap();
    assert_eq!(
        (&told["chosen"], &told["state"]),
        (&own, &json!("connected"))
    );

    leads(LENT);
    std::fs::remove_file(bench.path("setting.json")).unwrap();
    bench.clock.advance(LOOK).await;
    until("the lent one again", || server.held() == open("two")).await;
    assert_eq!(bench.read("status.json"), "");

    server.lent.end();
    until("its end", || server.held().is_none()).await;
    assert_eq!(server.public.configured(), None);
    assert_eq!(bench.read("ends").lines().count(), 4);
    assert_eq!(bench.starts(), 4);
    for text in [bench.read("starts"), bench.read("environment")] {
        assert!(!text.contains(&token()));
    }

    server.lent.lend(loan(&bench, "three"));
    until("the third", || server.held() == open("three")).await;
    for (_, hook) in &server.app.stop {
        hook().await.unwrap();
    }
    assert_eq!(bench.read("ends").lines().count(), 5);
    assert_eq!(server.held(), None);
}

/// Whoever lent it tells people that it is closed.
#[tokio::test]
async fn a_lent_tunnel_is_held_until_its_program_is_gone() {
    let bench = Bench::new().await;
    bench.metrics.leads(&format!(
        r#"{{"hostname":"{LENT}","service":"http://127.0.0.1:{PORT}"}},"#
    ));
    std::fs::write(bench.path("lingers"), "").unwrap();
    let server = server(&bench).await;
    server.lent.lend(loan(&bench, "one"));
    let open = Some(("one".to_owned(), State::Connected));
    until("the lent tunnel", || server.held() == open).await;
    server.lent.end();
    until("it was asked to end", || {
        bench.read("ends").lines().count() == 1
    })
    .await;
    assert_eq!(server.held(), open);
    bench.clock.advance(Duration::from_secs(5)).await;
    until("its end", || server.held().is_none()).await;
    for (_, hook) in &server.app.stop {
        hook().await.unwrap();
    }
}

/// Whoever lent it may know that Cloudflare lost it, which its program does not
/// say.
#[tokio::test]
async fn the_program_of_a_lent_tunnel_starts_again_when_its_lender_asks() {
    let bench = Bench::new().await;
    bench.metrics.leads(&format!(
        r#"{{"hostname":"{LENT}","service":"http://127.0.0.1:{PORT}"}},"#
    ));
    let server = server(&bench).await;
    assert!(!server.lent.restart(1));
    server.lent.lend(loan(&bench, "one"));
    let open = Some(("one".to_owned(), State::Connected));
    until("the lent tunnel", || server.held() == open).await;
    let pid = || {
        let held = server.lent.held().borrow().clone();
        held.and_then(|held| held.program)
            .map(|program| program.pid)
    };
    let first = pid().unwrap();
    assert!(!server.lent.restart(first + 1));
    assert!(server.lent.restart(first));
    until("another program", || pid().is_some_and(|pid| pid != first)).await;
    until("its connection", || server.held() == open).await;
    assert_eq!(bench.read("ends").lines().count(), 1);
    // What was asked of the first one is not asked of the second.
    assert!(!server.lent.restart(first));
    bench.clock.advance(LOOK).await;
    assert_eq!(bench.starts(), 2);
    for (_, hook) in &server.app.stop {
        hook().await.unwrap();
    }
}
