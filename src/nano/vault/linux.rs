//! The keyring of the desktop, such as that of GNOME or KDE, over the Secret Service. It is encrypted with a
//! password of the user, and gives what it has to any program of the session while it is open.

use anyhow::{Result, anyhow};
use oo7::dbus::{Collection, Error, Service};
use std::future::Future;

pub(super) const NAME: &str = "the keyring of the desktop";
const LABEL: &str = "Ferrus: key of the project settings";
const ATTRIBUTES: [(&str, &str); 2] = [
    ("application", "dev.ferrus"),
    ("content", "key of the project settings"),
];

/// Whether this session has a keyring. A server, and some small window managers, have none.
pub(super) fn is_there() -> bool {
    run(async { Service::new().await.map(|_| ()) }).is_ok()
}

pub(super) fn read() -> Result<Option<Vec<u8>>> {
    run(async {
        let service = Service::new().await?;
        let Some(keyring) = service.with_alias(Service::DEFAULT_COLLECTION).await? else {
            return Ok(None);
        };
        open(&keyring).await?;
        let found = keyring.search_items(&ATTRIBUTES).await?;
        let Some(item) = found.first() else {
            return Ok(None);
        };
        Ok(Some(item.secret().await?.to_vec()))
    })
}

pub(super) fn write(key: &[u8]) -> Result<()> {
    let key = key.to_vec();
    run(async {
        let service = Service::new().await?;
        // Without a keyring the user is asked to make one.
        let keyring = service.default_collection().await?;
        open(&keyring).await?;
        let made = keyring.create_item(LABEL, &ATTRIBUTES, key, true, None);
        made.await.map(|_| ())
    })
}

/// The user is asked for the password, unless signing in has opened it.
async fn open(keyring: &Collection) -> Result<(), Error> {
    match keyring.is_locked().await? {
        true => keyring.unlock(None).await,
        false => Ok(()),
    }
}

/// The callers wait, as they do for the other places, and some of them are in a runtime already.
fn run<T: Send>(work: impl Future<Output = Result<T, Error>> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        let thread = scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime
                .block_on(work)
                .map_err(|error| anyhow!("The keyring of your desktop did not open: {error}"))
        });
        thread
            .join()
            .map_err(|_| anyhow!("The keyring of your desktop did not answer"))?
    })
}
