//! The account service's key and its signatures, asked for as seldom as they
//! allow: the service takes ten questions a minute from a machine.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use talia_connect::{Account, NoPushSignature, PushSignatures};
use talia_prims::Clock;
use tokio::sync::Mutex;

use crate::seal::public_key;

const MINUTE: i64 = 60 * 1000;
/// A signature is not used in the last hour before its end.
const SPARE: i64 = 60 * MINUTE;
/// After it did not sign, at least so long nothing is asked.
const PAUSE: Duration = Duration::from_secs(5);

/// No `Debug`: whoever has the token can send as the service.
#[derive(Clone)]
pub(crate) struct Signature {
    pub account: Account,
    pub key: String,
    pub token: String,
    until: i64,
    got: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unsigned {
    /// The service has another key by now than the phone's address is good for.
    OtherKey,
    No(NoPushSignature),
}

struct Asked {
    account: Account,
    key: Result<String, NoPushSignature>,
    at: i64,
}

#[derive(Default)]
struct Signed {
    /// By the push service.
    good: HashMap<String, Signature>,
    paused_until: i64,
}

pub(crate) struct Signer {
    port: Arc<dyn PushSignatures>,
    clock: Arc<dyn Clock>,
    /// Both are held while the service is asked, so that many ask it once.
    asked: Mutex<Option<Asked>>,
    signed: Mutex<Signed>,
}

const UNREADABLE: NoPushSignature = NoPushSignature::Away { after: None };

impl Signer {
    pub(crate) fn new(port: Arc<dyn PushSignatures>, clock: Arc<dyn Clock>) -> Self {
        Self {
            port,
            clock,
            asked: Mutex::default(),
            signed: Mutex::default(),
        }
    }

    pub(crate) async fn account(&self) -> Result<Option<Account>, NoPushSignature> {
        self.port.account().await
    }

    pub(crate) fn environment_id(&self) -> Option<String> {
        self.port.environment_id()
    }

    async fn linked(&self) -> Result<Account, NoPushSignature> {
        self.port.account().await?.ok_or(NoPushSignature::NotLinked)
    }

    /// The service's key and the account it was asked for, at most once a minute.
    pub(crate) async fn key(&self) -> Result<(Account, String), NoPushSignature> {
        let mut asked = self.asked.lock().await;
        let account = self.linked().await?;
        let now = self.clock.now_millis();
        let known = asked.as_ref();
        let known =
            known.filter(|it| it.account == account && (it.at..it.at + MINUTE).contains(&now));
        if let Some(known) = known {
            return known.key.clone().map(|key| (account, key));
        }
        let key = match self.port.sign(None).await {
            Ok(given) => public_key(&given.public_key).ok_or(UNREADABLE),
            Err(why) => Err(why),
        };
        *asked = Some(Asked {
            account: account.clone(),
            key: key.clone(),
            at: self.clock.now_millis(),
        });
        key.map(|key| (account, key))
    }

    /// A signature for `origin` that goes with `key`, the one a phone's address
    /// is good for.
    pub(crate) async fn signature(&self, origin: &str, key: &str) -> Result<Signature, Unsigned> {
        let mut signed = self.signed.lock().await;
        let account = self.linked().await.map_err(Unsigned::No)?;
        let now = self.clock.now_millis();
        if let Some(good) = signed.good.get(origin)
            && good.account == account
            && good.until - SPARE > now
        {
            if good.key == key {
                return Ok(good.clone());
            }
            // The phone may know of a newer key than this machine.
            if now - good.got < MINUTE {
                return Err(Unsigned::OtherKey);
            }
        }
        if now < signed.paused_until {
            let left = u64::try_from(signed.paused_until - now).unwrap_or_default();
            let after = Some(Duration::from_millis(left));
            return Err(Unsigned::No(NoPushSignature::Away { after }));
        }
        let given = self.port.sign(Some(origin)).await;
        let now = self.clock.now_millis();
        let given = given.and_then(|given| {
            let key = public_key(&given.public_key).ok_or(UNREADABLE)?;
            let token = given.token.ok_or(UNREADABLE)?;
            Ok(Signature {
                account: given.account,
                key,
                until: token.until.millis(),
                token: token.token,
                got: now,
            })
        });
        match given {
            Ok(given) => {
                signed.good.insert(origin.to_owned(), given.clone());
                if given.key == key {
                    Ok(given)
                } else {
                    Err(Unsigned::OtherKey)
                }
            }
            Err(why) => {
                let after = match why {
                    NoPushSignature::Away { after: Some(after) } => after.max(PAUSE),
                    _ => PAUSE,
                };
                let pause = i64::try_from(after.as_millis()).unwrap_or(MINUTE);
                signed.paused_until = now.saturating_add(pause);
                Err(Unsigned::No(why))
            }
        }
    }

    /// The push service did not take it. Whether another one is worth a try: one
    /// that is not a minute old is good, and it is the address that is not. All
    /// phones of that push service share it, so one of them must not end it.
    pub(crate) async fn is_bad(&self, origin: &str, token: &str) -> bool {
        let now = self.clock.now_millis();
        let mut signed = self.signed.lock().await;
        let same = signed.good.get(origin).filter(|it| it.token == token);
        let is_new = same.is_some_and(|it| (it.got..it.got + MINUTE).contains(&now));
        if same.is_some() && !is_new {
            signed.good.remove(origin);
        }
        !is_new
    }
}
