//! Somebody signs the app of this computer out from another device, or that of another computer,
//! after which the account takes only apps that the person signed in by the browser.

use super::super::account::lock;
use super::stand_in::App;
use super::*;

const EXCHANGE: &str = "/v1/client/dpop-token";
const LIST: &str = "/v1/environments";
const ANOTHER: &str = "the-key-of-another-computer-_0123456789abcd";

impl Stage {
    async fn new_service() -> Self {
        let stage = Self::new().await;
        stage.there.knows_apps.store(true, Ordering::SeqCst);
        stage
    }

    fn known_apps(&self) -> BTreeMap<String, App> {
        self.there.apps.lock().expect("the apps").clone()
    }
}

async fn thumbprint(account: &Account) -> String {
    let key = account.inner().key().await.expect("a key");
    key.thumbprint().to_owned()
}

/// What the app knows of the account once everything was answered.
async fn looked(account: &Account) -> Arc<Roster> {
    account.refresh();
    let waiting = async {
        while account.roster().asking {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, waiting)
        .await
        .expect("in time");
    account.roster()
}

/// The list is refused, and the app is out.
async fn is_out(account: &Account) -> String {
    let refusal = account.machines().await.expect_err("out");
    assert_eq!(refusal.kind(), Kind::SignedOut);
    let ended = account.reaches(|now| matches!(now, SignIn::Out { .. }));
    let ended = tokio::time::timeout(PATIENCE, ended).await.expect("out");
    assert_eq!(why(&ended), refusal.to_string());
    assert!(finish(account, PATIENCE).await);
    refusal.to_string()
}

#[tokio::test]
async fn an_app_that_signs_in_by_the_browser_is_confirmed() {
    let stage = Stage::new_service().await;
    // Another one was signed out before.
    stage.there.signs_out(ANOTHER);
    let account = stage.app().await;
    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    let key = thumbprint(&account).await;
    assert!(
        address.ends_with(&format!("&key={key}&client=app")),
        "{address}"
    );
    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));

    // The list alone would be refused: the key is shown first, and the code with it.
    assert_eq!(account.machines().await.expect("the machines").len(), 1);
    let own = App {
        name: "Made-up laptop".to_owned(),
        confirmed: true,
        ended: false,
    };
    assert_eq!(stage.known_apps().get(&key), Some(&own));
    let apps = looked(&account).await.apps.clone().expect("the apps");
    assert!(apps.confirmed);
    assert_eq!(apps.ended, [ANOTHER]);
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a way in");
    // What changes the account's machines shows the key as well.
    account.deregister(MACHINE).await.expect("taken out");
    // Nothing of the code is kept.
    let given = stage.there.given.lock().expect("given").clone();
    let code = given.iter().find(|one| one.contains("app-code"));
    assert!(!stage.file().contains(code.expect("a code")));
}

#[tokio::test]
async fn an_answer_that_is_lost_on_its_way_signs_nobody_out() {
    let stage = Stage::new_service().await;
    stage.there.signs_out(ANOTHER);
    let account = stage.app().await;
    let cut = |cuts: bool| {
        let mut cut = stage.there.cut.lock().expect("the cuts");
        if cuts {
            cut.insert(EXCHANGE.to_owned());
        } else {
            cut.clear();
        }
    };
    cut(true);
    stage.sign_in(&account).await;
    let refusal = account.machines().await.expect_err("not yet");
    assert_eq!(refusal.kind(), Kind::Later);
    assert_eq!(stage.times(LIST), 0, "it would have been refused");
    cut(false);
    account.machines().await.expect("the machines");
    assert!(matches!(account.sign_in_state(), SignIn::In { .. }));
}

#[tokio::test]
async fn a_lost_app_is_out_at_once_and_comes_back_with_another_key() {
    let stage = Stage::new_service().await;
    let account = stage.signed_in().await;
    account.machines().await.expect("the machines");
    let machine = stage.machine(&account).await;
    machine.pass().await.expect("a way in");
    let lost = thumbprint(&account).await;
    assert!(!stage.key_file().is_empty());

    stage.there.signs_out(&lost);
    let words = is_out(&account).await;
    assert!(
        words.starts_with("Signed out from another device."),
        "{words}"
    );
    // The tokens are gone, here and at the sign-in service, and so is the key.
    let given = stage.there.given.lock().expect("given").clone();
    assert!(given.iter().all(|secret| !stage.file().contains(secret)));
    assert_eq!(stage.there.renewable(), 0);
    assert_eq!(stage.key_file(), "");
    assert!(machine.pass().await.is_err());
    // It is still so at the next start.
    let account = stage.app().await;
    assert_eq!(account.sign_in_state(), SignIn::Out { why: None });

    stage.sign_in(&account).await;
    account.machines().await.expect("the machines");
    let new = thumbprint(&account).await;
    assert_ne!(new, lost);
    let apps = stage.known_apps();
    assert!(apps[&lost].ended && apps[&new].confirmed);
}

/// The first to hear it is what opens a machine: the list may be a while ago.
#[tokio::test]
async fn a_lost_app_is_out_when_it_opens_a_machine() {
    let stage = Stage::new_service().await;
    let account = stage.signed_in().await;
    let machine = stage.machine(&account).await;
    let status = { account.machines().await.expect("the machines") }.remove(0);
    account.status(&status).await.expect("how it is");
    stage.there.signs_out(&thumbprint(&account).await);
    let refusal = account.status(&status).await.expect_err("refused");
    assert_eq!(refusal.kind(), Kind::SignedOut);
    // Not with another token first.
    assert_eq!(stage.times(RENEWED), 0);
    let ended = account.reaches(|now| matches!(now, SignIn::Out { .. }));
    let ended = tokio::time::timeout(PATIENCE, ended).await.expect("out");
    assert!(why(&ended).starts_with("Signed out from another device."));
    assert!(machine.pass().await.is_err());
}

#[tokio::test]
async fn an_app_from_before_signs_in_once_more_and_keeps_its_key() {
    let stage = Stage::new().await;
    let account = stage.signed_in().await;
    // An older service: nothing is known, and nothing is missed.
    let roster = looked(&account).await;
    assert_eq!(
        (roster.apps.as_ref(), roster.problem.as_ref()),
        (None, None)
    );
    let key = thumbprint(&account).await;

    stage.there.knows_apps.store(true, Ordering::SeqCst);
    stage.there.end_bound();
    stage.there.later(2 * 60 * 60);
    let apps = looked(&account).await.apps.clone().expect("the apps");
    assert!(!apps.confirmed, "it has shown nothing from the browser");
    account.machines().await.expect("in as before");

    stage.there.signs_out(ANOTHER);
    let words = is_out(&account).await;
    assert!(words.contains("needs a new sign-in"), "{words}");
    stage.sign_in(&account).await;
    account.machines().await.expect("the machines");
    assert_eq!(thumbprint(&account).await, key);
    assert!(stage.known_apps()[&key].confirmed);
}

/// A key that this computer does not hand out says nothing of the app: somebody would have to sign in
/// again for a Keychain that was locked for a moment.
#[tokio::test]
async fn an_app_that_cannot_read_its_key_stays_signed_in() {
    let stage = Stage::new_service().await;
    let account = stage.signed_in().await;
    account.machines().await.expect("the machines");
    let key = thumbprint(&account).await;
    assert!(finish(&account, PATIENCE).await);
    let file = stage.folder.path().join("app/device-key.json");
    let kept = stage.key_file();
    let mut damaged: Value = serde_json::from_str(&kept).expect("the key's file");
    damaged["key"] = "%".into();
    std::fs::write(&file, damaged.to_string()).expect("damaged");

    let account = stage.app().await;
    account.machines().await.expect("no proof is asked for yet");
    stage.there.signs_out(ANOTHER);
    for refusal in [
        account.machines().await.expect_err("no proof"),
        account.deregister(MACHINE).await.expect_err("no proof"),
    ] {
        assert_eq!(refusal.kind(), Kind::Later);
        let words = refusal.to_string();
        assert!(words.starts_with("This device's key"), "{words}");
    }
    assert!(finish(&account, PATIENCE).await);
    assert!(matches!(account.sign_in_state(), SignIn::In { .. }));

    std::fs::write(&file, kept).expect("as it was");
    account.machines().await.expect("the machines");
    assert_eq!(thumbprint(&account).await, key);
}

/// Another running app has the files, or a question of the Keychain open.
#[tokio::test]
async fn the_browser_opens_while_something_else_has_the_files() {
    let stage = Stage::new_service().await;
    stage.there.signs_out(ANOTHER);
    let account = stage.signed_in().await;
    let key = thumbprint(&account).await;
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    let new = stage.app().await;

    let held = stage.store().hold_connect(PATIENCE).expect("nobody has it");
    let since = std::time::Instant::now();
    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    let (browse, unnamed) = browser();
    new.sign_in(browse);
    let unnamed = until(&unnamed).await;
    assert!(since.elapsed() < PATIENCE / 2, "{:?}", since.elapsed());
    assert!(address.contains(&format!("&key={key}&")), "{address}");
    // One that has not read its key yet signs in without it.
    assert!(!unnamed.contains("&key="), "{unnamed}");
    new.cancel();
    drop(held);

    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
    account.machines().await.expect("the machines");
    let apps = looked(&account).await.apps.clone().expect("the apps");
    assert!(apps.confirmed);
}

/// The key that was named in the browser is not the one on the disk any more: what the browser
/// brings back is of no use to the new one, and the person signs in once more.
#[tokio::test]
async fn a_sign_in_that_named_the_key_of_before_ends_once() {
    let stage = Stage::new_service().await;
    stage.there.signs_out(ANOTHER);
    let account = stage.signed_in().await;
    let before = thumbprint(&account).await;
    account.sign_out();
    assert!(finish(&account, PATIENCE).await);
    // Another running app has made another.
    std::fs::remove_file(stage.folder.path().join("app/device-key.json")).expect("removed");
    let new = thumbprint(&stage.app().await).await;
    assert_ne!(new, before);

    let held = stage.store().hold_connect(PATIENCE).expect("nobody has it");
    let (browse, address) = browser();
    account.sign_in(browse);
    let address = until(&address).await;
    assert!(address.contains(&format!("&key={before}&")), "{address}");
    drop(held);
    get(&stage.there.came_back(&address)).await;
    assert!(matches!(settled(&account).await, SignIn::In { .. }));
    let words = is_out(&account).await;
    assert!(words.contains("needs a new sign-in"), "{words}");
    assert!(!stage.known_apps()[&new].confirmed);

    stage.sign_in(&account).await;
    account.machines().await.expect("the machines");
    assert_eq!(thumbprint(&account).await, new);
    assert!(stage.known_apps()[&new].confirmed);
}

/// Two copies of the app run. The one that hears of it last does not take away what the person has
/// done in the other one since.
#[tokio::test]
async fn the_other_running_app_goes_on_with_the_new_sign_in() {
    let stage = Stage::new_service().await;
    let account = stage.signed_in().await;
    account.machines().await.expect("the machines");
    let other = stage.app().await;
    let status = { other.machines().await.expect("the machines") }.remove(0);
    other.status(&status).await.expect("how it is");
    let lost = thumbprint(&other).await;
    let of_lost = std::mem::take(&mut *lock(&other.inner().bound));
    assert!(!of_lost.is_empty());
    stage.there.signs_out(&lost);
    is_out(&account).await;
    stage.sign_in(&account).await;
    account.machines().await.expect("the machines");
    let new = thumbprint(&account).await;

    let refusal = other.machines().await.expect_err("of the sign-in before");
    assert_eq!(refusal.kind(), Kind::SignedOut);
    other.machines().await.expect("the machines");
    assert_eq!(thumbprint(&other).await, new);
    assert_eq!(other.sign_in_state(), account.sign_in_state());

    // Also when it still has the key of before in its hands, and a token of that one.
    *lock(&other.inner().bound) = of_lost;
    other.inner().shuts(
        other.inner().turn(),
        super::super::refusal::Shut::Ended,
        lost,
    );
    assert!(finish(&other, PATIENCE).await);
    assert_eq!(other.sign_in_state(), account.sign_in_state());
    assert_eq!(thumbprint(&other).await, new);
    other.status(&status).await.expect("how it is");
    other.machines().await.expect("the machines");
    assert_eq!(thumbprint(&other).await, new);
}
