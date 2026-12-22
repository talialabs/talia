//! The profiles the clients tell of, which agents choose from.

use std::sync::Arc;

use serde_json::json;
use talia_app::ClientSession;
use talia_preview::browser::reported::{Catalog, Kind, Profile, Reported};

fn catalog(profiles: &[(&str, &str, Kind)], default: &str) -> Catalog {
    Catalog {
        profiles: profiles
            .iter()
            .map(|&(id, name, kind)| Profile {
                id: id.to_owned(),
                name: name.to_owned(),
                kind,
            })
            .collect(),
        default_profile_id: default.to_owned(),
    }
}

fn client(id: &str) -> Arc<ClientSession> {
    Arc::new(ClientSession {
        client_id: id.to_owned(),
        ..ClientSession::default()
    })
}

#[test]
fn agents_choose_among_the_profiles_of_the_clients_connected() -> anyhow::Result<()> {
    let state = tempfile::tempdir()?;
    let reported = Reported::load(state.path());
    // Nothing said yet: the two that are built in, and no default.
    let built_in = json!([
        { "id": "default", "name": "Default" },
        { "id": "incognito", "name": "Incognito", "incognito": true },
    ]);
    assert_eq!(reported.status(), (built_in.clone(), None));
    assert_eq!(reported.resolve(None).ok(), Some(None));

    let laptop = client("laptop");
    let phone = client("phone");
    // An id that only claims to keep nothing keeps its data.
    assert_eq!(reported.frame_rate(), 30);
    reported.report(
        &laptop,
        catalog(&[("work", "Work", Kind::Incognito)], "work"),
        Some(60),
    );
    // A client that says no rate leaves the last one said.
    reported.report(
        &phone,
        catalog(&[("home", "Home", Kind::Persistent)], "gone"),
        None,
    );
    assert_eq!(reported.frame_rate(), 60);
    let (listed, default) = reported.status();
    assert_eq!(
        listed,
        json!([
            built_in[0],
            built_in[1],
            { "id": "work", "name": "Work" },
            { "id": "home", "name": "Home" },
        ])
    );
    // The latest report says the default, and one nobody has is the first.
    assert_eq!(default.as_deref(), Some("default"));
    assert_eq!(
        reported.resolve(Some("HOME")).ok(),
        Some(Some("home".to_owned()))
    );
    assert_eq!(
        reported.resolve(Some("play")).err().map(|e| e.message),
        Some(
            "No browser profile is named \"play\". Use one of: Default (id default), \
             Incognito (id incognito), Work (id work), Home (id home)."
                .to_owned()
        )
    );

    // A client that leaves takes its profiles with it.
    drop(phone);
    let (_, default) = reported.status();
    assert_eq!(default.as_deref(), Some("work"));
    assert!(reported.resolve(Some("home")).is_err());

    // The last one is remembered, also after a restart.
    drop(laptop);
    assert_eq!(reported.resolve(None).ok(), Some(Some("work".to_owned())));
    let later = Reported::load(state.path());
    // What was saved is what stood at the last report.
    assert!(later.resolve(Some("home")).is_ok());
    Ok(())
}
