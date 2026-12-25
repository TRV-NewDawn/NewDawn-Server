//! Signing in on other websites with an account of this server: OpenID Connect Core 1.0 over [`super::oauth`]. An app
//! that asks for the scope `openid` gets an `id_token`, which says who the player is by account number and In-Game Name
//! and nothing else. The key that signs it is made here, kept with the site's secrets, and never shown.

use std::sync::Arc;

use base64ct::{Base64UrlUnpadded, Encoding};
use libretrv_admin::http::{Request, Response};
use libretrv_admin::{AdminError, ApiOpenIdKey, ApiPart, ApiScope, Timestamp};
use libretrv_store::oauth::{App, SignIn};
use libretrv_store::{AccountId, Actor, SiteSecret};
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use rsa::signature::{SignatureEncoding, Signer as _};
use rsa::traits::PublicKeyParts;
use rsa::{PrivateKey, PublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use time::{Duration, OffsetDateTime};
use tokio::sync::Mutex;
use tracing::{info, warn};
use zeroize::{Zeroize, Zeroizing};

use super::{busy, error, kept, oauth};
use crate::server::Shared;

/// Where a website reads the addresses of all this.
pub(super) const CONFIG: &str = "/.well-known/openid-configuration";

/// The public keys that `id_token`s are checked with.
pub(super) const KEYS: &str = "/oauth/jwks";

pub(super) const USERINFO: &str = "/oauth/userinfo";

/// How long an `id_token` counts.
const LIFE: Duration = Duration::minutes(10);

/// How long a key stays public after the last `id_token` it signed.
const SLACK: Duration = Duration::minutes(1);

const KEY_BITS: usize = 2048;

/// The keys as [`SiteSecret::OpenIdKeys`] keeps them.
#[derive(Serialize, Deserialize)]
struct Kept {
    /// PKCS#8 PEM.
    private: String,
    /// Unix seconds.
    made_at: i64,
    old: Vec<Old>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.private.zeroize();
    }
}

/// The public half of a key that signs no more, for the `id_token`s it signed.
#[derive(Clone, Serialize, Deserialize)]
struct Old {
    key: Value,
    until: i64,
}

struct Signer {
    key: SigningKey<Sha256>,
    id: String,
    public: Value,
    made_at: i64,
    old: Vec<Old>,
}

/// The key in use, read or made when it is first needed.
#[derive(Default)]
pub(crate) struct Keys(Mutex<Option<Arc<Signer>>>);

/// `key` as a JSON Web Key, and its id: the key's thumbprint (RFC 7638).
fn public_of(key: &PublicKey) -> (String, Value) {
    let n = Base64UrlUnpadded::encode_string(&key.n_bytes());
    let e = Base64UrlUnpadded::encode_string(&key.e_bytes());
    let named = format!("{{\"e\":\"{e}\",\"kty\":\"RSA\",\"n\":\"{n}\"}}");
    let id = Base64UrlUnpadded::encode_string(&libretrv_store::auth::digest(&named));
    let public = json!({"kty": "RSA", "use": "sig", "alg": "RS256", "kid": id, "n": n, "e": e});
    (id, public)
}

impl Signer {
    fn read(text: &str) -> Result<Self, String> {
        let mut kept: Kept = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let key = PrivateKey::from_pkcs8_pem(&kept.private).map_err(|error| error.to_string())?;
        let (id, public) = public_of(key.as_ref());
        Ok(Self {
            key: SigningKey::new(key),
            id,
            public,
            made_at: kept.made_at,
            old: std::mem::take(&mut kept.old),
        })
    }

    /// `claims` as a signed JSON Web Token.
    fn sign(&self, claims: &Value) -> Result<String, String> {
        let head = json!({"alg": "RS256", "typ": "JWT", "kid": self.id});
        let part = |value: &Value| Base64UrlUnpadded::encode_string(value.to_string().as_bytes());
        let text = format!("{}.{}", part(&head), part(claims));
        let signed = (self.key.try_sign(text.as_bytes())).map_err(|error| error.to_string())?;
        let signed = Base64UrlUnpadded::encode_string(&signed.to_bytes());
        Ok(format!("{text}.{signed}"))
    }
}

/// A new key beside the public halves `old`, as [`Kept`] has it.
async fn new_key(old: Vec<Old>) -> Result<Zeroizing<String>, String> {
    let made = tokio::task::spawn_blocking(move || {
        let key = PrivateKey::new(&mut getrandom::SysRng, KEY_BITS).map_err(|e| e.to_string())?;
        let pem = key
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|e| e.to_string())?;
        let kept = Kept {
            private: (*pem).clone(),
            made_at: OffsetDateTime::now_utc().unix_timestamp(),
            old,
        };
        let text = serde_json::to_string(&kept).map_err(|e| e.to_string())?;
        Ok(Zeroizing::new(text))
    });
    made.await.map_err(|error| error.to_string())?
}

/// The key that the store has, if any.
async fn stored(shared: &Shared) -> Result<Option<Signer>, String> {
    let read = shared
        .store
        .call(|store| store.moderation().site_secret(SiteSecret::OpenIdKeys));
    match read.await {
        Ok(Ok(Some(text))) => Signer::read(&text).map(Some),
        Ok(Ok(None)) => Ok(None),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

async fn first(shared: &Shared) -> Result<Signer, String> {
    if let Some(signer) = stored(shared).await? {
        return Ok(signer);
    }
    let text = new_key(Vec::new()).await?;
    let signer = Signer::read(&text)?;
    let keep = shared.store.call(move |store| {
        let mut kept = store.moderation();
        kept.renew_openid_keys(Actor::server(), &text, "the first key")
    });
    match keep.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error.to_string()),
        Err(error) => return Err(error.to_string()),
    }
    info!(key = signer.id, "sign-in for other websites: a key is made");
    Ok(signer)
}

impl Keys {
    async fn signer(&self, shared: &Shared) -> Option<Arc<Signer>> {
        let mut held = self.0.lock().await;
        if held.is_none() {
            match first(shared).await {
                Ok(signer) => *held = Some(Arc::new(signer)),
                Err(error) => warn!(%error, "the key for sign-ins on other websites is not there"),
            }
        }
        held.clone()
    }

    /// Puts another key in the place of the one that signs. That one stays public until its last `id_token` is over,
    /// or no longer at all with `drop_old`.
    pub(crate) async fn renew(
        &self,
        shared: &Shared,
        actor: Actor,
        drop_old: bool,
    ) -> Result<ApiOpenIdKey, AdminError> {
        let mut held = self.0.lock().await;
        let now = OffsetDateTime::now_utc();
        let until = (now + LIFE + SLACK).unix_timestamp();
        let mut old = Vec::new();
        if !drop_old {
            let last = match &*held {
                Some(signer) => Some(Arc::clone(signer)),
                None => (stored(shared).await)
                    .map_err(|error| {
                        AdminError::internal(format!(
                            "the key in use cannot be read ({error}); drop the old key to go on"
                        ))
                    })?
                    .map(Arc::new),
            };
            if let Some(last) = last {
                old.extend(still(&last.old, now).cloned());
                let key = last.public.clone();
                old.push(Old { key, until });
            }
        }
        let old_until = old.iter().map(|old| old.until).max();
        let text = new_key(old).await.map_err(AdminError::internal)?;
        let signer = Signer::read(&text).map_err(AdminError::internal)?;
        let note = if drop_old {
            "a new key; the old one is dropped"
        } else {
            "a new key"
        };
        let keep = shared.store.call(move |store| {
            let mut kept = store.moderation();
            kept.renew_openid_keys(actor, &text, note)
        });
        match keep.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(AdminError::internal(error.to_string())),
            Err(error) => return Err(AdminError::internal(error.to_string())),
        }
        let renewed = ApiOpenIdKey {
            key: signer.id.clone(),
            made_at: Timestamp::from_unix_seconds(signer.made_at).unwrap_or_else(Timestamp::now),
            old_until: old_until.and_then(Timestamp::from_unix_seconds),
        };
        *held = Some(Arc::new(signer));
        info!(
            key = renewed.key,
            drop_old, "an admin made a new key for sign-ins on other websites"
        );
        Ok(renewed)
    }
}

fn still(old: &[Old], now: OffsetDateTime) -> impl Iterator<Item = &Old> {
    let now = now.unix_timestamp();
    old.iter().filter(move |old| old.until > now)
}

/// Whether websites may sign players in now.
pub(super) fn on(shared: &Shared) -> bool {
    shared.api_part_on(ApiPart::Own(ApiScope::Openid))
}

/// `GET` [`CONFIG`].
pub(super) fn config(shared: &Shared, request: &Request) -> Response {
    let Some(site) = &shared.auth.public_url else {
        return error(404, "not_found", "auth.public_url is not set");
    };
    let mut whole = oauth::addresses(shared, site);
    let own = json!({
        "userinfo_endpoint": format!("{site}{USERINFO}"),
        "jwks_uri": format!("{site}{KEYS}"),
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "claims_supported": [
            "iss", "sub", "aud", "exp", "iat", "auth_time", "nonce", "name", "preferred_username",
        ],
        "prompt_values_supported": ["none", "login", "consent", "select_account"],
        "request_parameter_supported": false,
        "request_uri_parameter_supported": false,
    });
    if let (Some(whole), Value::Object(own)) = (whole.as_object_mut(), own) {
        whole.extend(own);
    }
    kept(request, &whole)
}

/// `GET` [`KEYS`].
pub(super) async fn keys(shared: &Shared) -> Response {
    let Some(signer) = shared.openid.signer(shared).await else {
        return busy();
    };
    let old = still(&signer.old, OffsetDateTime::now_utc()).map(|old| old.key.clone());
    let keys: Vec<Value> = std::iter::once(signer.public.clone()).chain(old).collect();
    // Not kept: a website that meets a key it does not know reads this again at once.
    Response::json(200, &json!({ "keys": keys }))
}

/// Who `account` is to an app: its number, and its In-Game Name once it has one.
pub(super) async fn who(shared: &Shared, account: AccountId) -> Option<Value> {
    let read = shared
        .store
        .call(move |store| store.accounts().get(account))
        .await;
    let Ok(Ok(Some(player))) = read else {
        return None;
    };
    let mut who = json!({"sub": account.0.to_string()});
    if let Some(name) = player.display_name {
        who["name"] = json!(name);
        who["preferred_username"] = json!(name);
    }
    Some(who)
}

/// The `id_token` that tells `app` of `account`, who signed in as `sign_in` says.
async fn id_token(
    shared: &Shared,
    app: &App,
    account: AccountId,
    sign_in: SignIn,
) -> Option<String> {
    let site = shared.auth.public_url.as_deref()?;
    let signer = shared.openid.signer(shared).await?;
    let mut claims = who(shared, account).await?;
    let now = OffsetDateTime::now_utc();
    claims["iss"] = json!(site);
    claims["aud"] = json!(app.client_id);
    claims["iat"] = json!(now.unix_timestamp());
    claims["exp"] = json!((now + LIFE).unix_timestamp());
    if let Some(at) = sign_in.at {
        claims["auth_time"] = json!(at.unix_timestamp());
    }
    if let Some(nonce) = sign_in.nonce {
        claims["nonce"] = json!(nonce);
    }
    signer
        .sign(&claims)
        .inspect_err(|error| warn!(%error, "an id_token cannot be signed"))
        .ok()
}

/// The answer that gives `app` the tokens `access` and `refresh` for `scopes` of `account`, with an `id_token` when
/// `openid` is one of them.
pub(super) async fn issued(
    shared: &Shared,
    app: &App,
    (account, scopes): (AccountId, &[String]),
    sign_in: SignIn,
    (access, refresh): (&str, &str),
) -> Response {
    let mut answer = oauth::tokens(access, refresh, scopes);
    let wants = scopes.iter().any(|scope| scope == ApiScope::Openid.name());
    if wants && on(shared) {
        let Some(token) = id_token(shared, app, account, sign_in).await else {
            return oauth::refused("temporarily_unavailable", "the server failed");
        };
        answer["id_token"] = json!(token);
    }
    Response::json(200, &answer)
}

#[cfg(test)]
mod tests {
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::signature::Verifier;

    use super::*;

    #[tokio::test]
    async fn a_token_is_signed_with_the_key_that_is_kept() {
        let old = Old {
            key: json!({"kid": "zq"}),
            until: 50,
        };
        let text = new_key(vec![old]).await.unwrap();
        let signer = Signer::read(&text).unwrap();
        assert_eq!(Signer::read(&text).unwrap().public, signer.public);
        assert_eq!(signer.public["kid"], json!(signer.id));
        assert!(signer.public.get("d").is_none());
        let at = |seconds| OffsetDateTime::from_unix_timestamp(seconds).unwrap();
        assert_eq!(still(&signer.old, at(49)).count(), 1);
        assert_eq!(still(&signer.old, at(50)).count(), 0);

        let token = signer.sign(&json!({"sub": "1"})).unwrap();
        let (text, signed) = token.rsplit_once('.').unwrap();
        let signed = Base64UrlUnpadded::decode_vec(signed).unwrap();
        let signed = Signature::try_from(&*signed).unwrap();
        let key = PrivateKey::from_pkcs8_pem(
            &serde_json::from_str::<Kept>(&new_key(Vec::new()).await.unwrap())
                .unwrap()
                .private,
        )
        .unwrap();
        let other = VerifyingKey::<Sha256>::new(key.as_ref().clone());
        assert!(other.verify(text.as_bytes(), &signed).is_err());
        let own: &PrivateKey = signer.key.as_ref();
        let own = VerifyingKey::<Sha256>::new(own.as_ref().clone());
        own.verify(text.as_bytes(), &signed).unwrap();
        assert!(own.verify(b"else", &signed).is_err());
        assert!(Signer::read("{}").is_err());
    }
}
