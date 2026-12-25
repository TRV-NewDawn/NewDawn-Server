//! Erases the accounts whose players asked for it on the account page a week ago
//! (`Store::ask_erasure`).

use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use tracing::{debug, info, warn};

use crate::admin::Backend;
use crate::server::Shared;

/// How often the accounts that are due are looked for. One that is in the game or restricted then
/// waits for the next time.
const LOOK: Duration = Duration::from_secs(600);

/// Erases them until trvd stops.
pub(crate) fn serve(shared: &Arc<Shared>) {
    let task = Arc::clone(shared);
    shared.tracker.spawn(async move {
        let mut looks = tokio::time::interval(LOOK);
        loop {
            tokio::select! {
                () = task.shutdown.cancelled() => return,
                _ = looks.tick() => erase_due(&task).await,
            }
        }
    });
}

async fn erase_due(shared: &Arc<Shared>) {
    let now = OffsetDateTime::now_utc();
    let due = match shared
        .store
        .call(move |store| store.erasures_due(now))
        .await
    {
        Ok(Ok(due)) => due,
        Ok(Err(error)) => return warn!(%error, "the accounts to erase were not read"),
        Err(_) => return,
    };
    let backend = Backend::new(Arc::clone(shared));
    for account in due {
        let erase = move |store: &mut libretrv_store::Store| store.erase_own_account(account, now);
        match backend.erase(account, erase).await {
            Ok(Some(erased)) => {
                info!(%account, deleted = erased.deleted, "account erased as its player asked");
            }
            Ok(None) => {
                debug!(%account, "an account to erase is in the game or restricted; it waits")
            }
            Err(error) => warn!(%account, %error, "an account was not erased"),
        }
    }
}
