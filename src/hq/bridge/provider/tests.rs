//! Tests for the providers of a project.

use super::*;

const SERVER: &str = "http://127.0.0.1:1234";

fn server(base_url: &str) -> Provider {
    Provider {
        base_url: base_url.into(),
        ..Provider::default()
    }
}

fn key(key: &str) -> KeyChange {
    KeyChange::Set(Secret(key.into()))
}

/// Run it after a change to how Ferrus asks Copilot, and enter the code with an account that has a subscription. It
/// shows the models that the account gets in Settings. The token is not saved.
#[tokio::test]
#[ignore = "asks github.com, and somebody to sign in"]
async fn copilot_lists_the_models_of_an_account() {
    let (sign_in, pending) = github::start().await.unwrap();
    println!("Open {} and enter {}", sign_in.url, sign_in.code);
    let account = Account {
        kind: ProviderKind::GithubCopilot,
        key: Some(pending.finish().await.unwrap()),
        ..Account::default()
    };
    let catalog = catalog::list(&account).await.unwrap();
    let (hidden, shown): (Vec<_>, Vec<_>) =
        catalog.models.iter().partition(|listed| listed.is_hidden);
    println!("{}", catalog.endpoint.as_deref().unwrap_or("usual address"));
    for listed in &shown {
        println!("- {}", listed.shown.id);
    }
    println!("{} shown, {} hidden", shown.len(), hidden.len());
}

#[test]
fn a_key_stays_with_its_own_server() {
    let mut accounts = Accounts::default();
    let id = put(&mut accounts, &server(SERVER), &key(" fixture-key ")).unwrap();
    let saved = accounts.account(&id).unwrap().clone();
    assert_eq!(saved.base_url, "http://127.0.0.1:1234/v1");
    assert_eq!(saved.name, "LM Studio");
    assert_eq!(saved.key, Some(Secret("fixture-key".into())));

    let change = |base_url: &str, key: &KeyChange| {
        let mut accounts = accounts.clone();
        let provider = Provider {
            id: id.clone(),
            name: "Mine".into(),
            ..server(base_url)
        };
        assert_eq!(put(&mut accounts, &provider, key).unwrap(), id);
        assert_eq!(accounts.providers.len(), 1);
        assert_eq!(accounts.providers[0].name, "Mine");
        accounts.providers.remove(0).key.map(|key| key.0)
    };
    let same = "http://127.0.0.1:1234/v1/";
    assert_eq!(
        change(same, &KeyChange::Keep).as_deref(),
        Some("fixture-key")
    );
    assert_eq!(change(same, &KeyChange::Remove), None);
    assert_eq!(change("http://127.0.0.1:9000", &KeyChange::Keep), None);
    assert_eq!(change(same, &key("other")).as_deref(), Some("other"));
}

#[test]
fn a_provider_is_one_that_can_be_asked() {
    let mut accounts = Accounts::default();
    for wrong in ["", "ftp://127.0.0.1", "http://example.com/v1"] {
        assert!(put(&mut accounts, &server(wrong), &KeyChange::Keep).is_err());
    }
    let hosted = |kind, base_url: &str| Provider {
        kind,
        ..server(base_url)
    };
    let claude = hosted(ProviderKind::Anthropic, "");
    let refusal = put(&mut accounts, &claude, &KeyChange::Keep).unwrap_err();
    assert_eq!(refusal.to_string(), "Anthropic needs a key");
    let refusal = put(&mut accounts, &claude, &key("two\nlines")).unwrap_err();
    assert!(!format!("{refusal:#}").contains("lines"));
    put(&mut accounts, &claude, &key("fixture-key")).unwrap();
    let gone = Provider {
        id: "gone".into(),
        ..server(SERVER)
    };
    assert!(put(&mut accounts, &gone, &KeyChange::Keep).is_err());
    let names: Vec<_> = accounts.providers.iter().map(|own| &own.name).collect();
    assert_eq!(names, ["Anthropic"]);
}

#[test]
fn a_provider_in_use_is_not_removed() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let [local, claude] = [
        (server(SERVER), KeyChange::Keep),
        (
            Provider {
                kind: ProviderKind::Anthropic,
                ..Provider::default()
            },
            key("fixture-key"),
        ),
    ]
    .map(|(provider, key)| save(data_dir, &provider, &key).unwrap());
    let choice = |provider: &str, effort: Option<&str>| ModelChoice {
        provider: provider.into(),
        model: "small".into(),
        reasoning_effort: effort.map(str::to_owned),
    };
    let roles = |executor: ModelChoice| Roles {
        executor,
        session_minutes: Some(30),
        ..Roles::default()
    };
    save_roles(data_dir, &roles(choice(&local, Some("low")))).unwrap();
    for wrong in [
        roles(choice("gone", None)),
        roles(choice(&local, Some("lots"))),
        roles(ModelChoice::default()),
        Roles {
            session_tokens: Some(0),
            ..roles(choice(&local, None))
        },
    ] {
        assert!(save_roles(data_dir, &wrong).is_err());
    }
    let refusal = remove(data_dir, &local).unwrap_err().to_string();
    assert!(refusal.starts_with("The Executor uses"), "{refusal}");
    save_roles(data_dir, &roles(choice(&claude, None))).unwrap();
    remove(data_dir, &local).unwrap();

    let settings = read(data_dir).unwrap();
    assert!(settings.saved && settings.is_ready());
    assert_eq!(settings.roles, roles(choice(&claude, None)));
    assert_eq!(settings.providers.len(), 1);
    assert!(settings.providers[0].has_key);
    let sealed = std::fs::read(accounts::file(data_dir)).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("small"));
    // The last one takes the roles with it.
    remove(data_dir, &claude).unwrap();
    assert!(!read(data_dir).unwrap().is_ready());
}

#[test]
fn a_project_without_providers_has_the_server_of_the_user() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nano.toml");
    assert_eq!(of_host(&path).unwrap(), Accounts::default());
    let key = directory.path().join("key");
    private::replace(&key, b"fixture-key").unwrap();
    let text = format!(
        "base_url = 'http://127.0.0.1:9000/v1'\nmodel = 'small'\napi_key_file = {:?}\nsession_minutes = 5\n\
         [supervisor]\nmodel = 'big'\nreasoning_effort = 'high'\n",
        key.to_str().unwrap()
    );
    private::replace(&path, text.as_bytes()).unwrap();
    let accounts = of_host(&path).unwrap();
    let shown = show(&accounts, false, &HashMap::new());
    assert_eq!(shown.providers.len(), 1);
    assert_eq!(shown.providers[0].name, "127.0.0.1:9000");
    assert!(shown.providers[0].has_key && !shown.saved);
    let choice = |model: &str, effort: Option<&str>| ModelChoice {
        provider: USER_SERVER.into(),
        model: model.into(),
        reasoning_effort: effort.map(str::to_owned),
    };
    assert_eq!(shown.roles.executor, choice("small", None));
    assert_eq!(shown.roles.supervisor, Some(choice("big", Some("high"))));
    assert_eq!(shown.roles.session_minutes, Some(5));
    let saved = accounts.providers[0].key.as_ref().unwrap();
    assert_eq!(saved.0, "fixture-key");
}

#[test]
fn a_new_sign_in_replaces_the_one_before() {
    let directory = tempfile::tempdir().unwrap();
    let data_dir = directory.path();
    let sign_in = |id: &str, token: &str| {
        let provider = Provider {
            id: id.into(),
            ..Provider::default()
        };
        save_sign_in(data_dir, provider, Secret(token.into())).unwrap()
    };
    let id = sign_in("", "fixture-token");
    let business = "https://api.business.githubcopilot.com";
    change(data_dir, |accounts| {
        accounts.providers[0].endpoint = Some(business.into());
        Ok(())
    })
    .unwrap();
    let shown = read(data_dir).unwrap().providers.remove(0);
    assert_eq!(shown.endpoint.as_deref(), Some(business));
    let renamed = Provider {
        name: "Work".into(),
        ..shown
    };
    save(data_dir, &renamed, &KeyChange::Keep).unwrap();
    let (accounts, _) = load(data_dir).unwrap();
    assert_eq!(accounts.providers[0].endpoint.as_deref(), Some(business));

    assert_eq!(sign_in(&id, "fixture-next"), id);
    let (accounts, _) = load(data_dir).unwrap();
    // The other account may have another plan.
    assert_eq!(accounts.providers[0].endpoint, None);
    assert_eq!(accounts.providers.len(), 1);
    let account = &accounts.providers[0];
    assert_eq!(account.kind, ProviderKind::GithubCopilot);
    assert_eq!(account.name, "GitHub Copilot");
    assert_eq!(account.key, Some(Secret("fixture-next".into())));
    assert_ne!(sign_in("gone", "fixture-token"), id);
}
