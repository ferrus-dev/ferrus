//! Updates of an application in a temporary folder, with releases that the tests make up.

use super::*;

/// An application whose programs are not real ones.
pub fn write_app(app: &Path, version: &str) {
    for name in ["ferrus-desktop", "ferrus"] {
        let program = program(app, name);
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, format!("#!/bin/sh\necho ferrus {version}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

/// An installed application, and one that was downloaded for it.
pub fn downloaded(folder: &Path) -> Installed {
    let app = folder.join(LAYOUT[0]);
    write_app(&app, "1.0.0");
    write_app(&folder.join(FRESH).join(LAYOUT[0]), "2.0.0");
    Installed { app }
}

pub fn version(installed: &Installed) -> String {
    let text = fs::read_to_string(program(&installed.app, "ferrus")).unwrap();
    text.trim().rsplit(' ').next().unwrap().to_owned()
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

#[test]
fn only_an_installed_application_is_updated() {
    let folder = Path::new("/apps");
    let app = folder.join(LAYOUT[0]);
    let found = Installed::around(&program(&app, "ferrus-desktop")).unwrap();
    assert_eq!(found.app, app);
    for other in [
        "target/debug",
        "ferrus-desktop-x86_64-unknown-linux-gnu/bin",
    ] {
        assert!(Installed::around(&folder.join(other).join("ferrus-desktop")).is_none());
    }
}

/// Windows needs the second way, and it does the same everywhere.
#[test]
fn the_new_application_takes_the_place_of_the_old_one() {
    for each_file in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let installed = downloaded(folder.path());
        fs::write(installed.app.join("gone"), "").unwrap();
        installed.replace_by(each_file).unwrap();
        assert_eq!(version(&installed), "2.0.0");
        assert!(!installed.app.join("gone").exists());

        installed.clean();
        assert_eq!(names(folder.path()), [LAYOUT[0]]);
        assert!(installed.entry().exists());
    }
}

#[test]
fn an_update_that_fails_changes_nothing() {
    for each_file in [false, true] {
        let folder = tempfile::tempdir().unwrap();
        let installed = downloaded(folder.path());
        fs::remove_dir_all(folder.path().join(FRESH)).unwrap();
        installed.replace_by(each_file).unwrap_err();
        assert_eq!(version(&installed), "1.0.0");
    }

    // The second of three moves fails.
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    fs::write(at("a"), "a").unwrap();
    fs::write(at("c"), "c").unwrap();
    let moves = [("a", "old"), ("b", "a"), ("c", "b")].map(|(from, to)| (at(from), at(to)));
    let error = move_all(&moves).unwrap_err();
    assert!(error.to_string().starts_with("Cannot move"), "{error}");
    assert_eq!(names(folder.path()), ["a", "c"]);
}

/// The way from here to the script and back, which is another one on Windows.
#[test]
fn the_script_gets_its_settings_and_its_error_is_shown() {
    const SCRIPT: &str = if cfg!(windows) {
        "if ($env:FERRUS_INSTALL_COMPONENTS -ne 'desktop' -or $env:FERRUS_INSTALL_MENU -ne '0') { throw 'bad settings' }\nthrow \"no release $env:FERRUS_INSTALL_VERSION`nhint: try later\""
    } else {
        "test \"$FERRUS_INSTALL_COMPONENTS$FERRUS_INSTALL_MENU\" = desktop0 || exit 1\necho \"error: no release $FERRUS_INSTALL_VERSION\" >&2\necho 'hint: try later' >&2\nexit 1\n"
    };
    let folder = tempfile::tempdir().unwrap();
    let installed = downloaded(folder.path());
    let ferrus = Ferrus::at("ferrus".into());
    let error = installed.download_with(&ferrus, "2.0.0", SCRIPT);
    assert_eq!(error.unwrap_err().to_string(), "no release v2.0.0");
    assert_eq!(version(&installed), "1.0.0");

    assert_eq!(problem("a\nb\n"), "b");
    assert!(problem("").contains("did not say why"));
}

/// The real script, with a `curl` that has the release in a folder.
#[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]
#[test]
fn a_release_is_downloaded_checked_and_installed() {
    use std::os::unix::fs::PermissionsExt;

    const CURL: &str = "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in -o) out=$2; shift 2;; -w) shift 2;; -*) shift;; *) url=$1; shift;; esac; done\nfile=\"${0%/*}/${url##*/}\"\ncase \"$url\" in */v2.0.0/*) ;; *) file=none;; esac\nif [ -e \"$file\" ]; then cp \"$file\" \"$out\"; printf 200; else printf 404; fi\n";
    let folder = tempfile::tempdir().unwrap();
    let release = folder.path().join("release");
    let arch = std::env::consts::ARCH;
    let (target, entry) = match cfg!(target_os = "macos") {
        true => (format!("{arch}-apple-darwin"), LAYOUT[0].to_owned()),
        false => {
            let target = format!("{arch}-unknown-linux-gnu");
            let entry = format!("ferrus-desktop-{target}");
            (target, entry)
        }
    };
    write_app(&release.join(&entry), "2.0.0");
    for file in ["Contents/Info.plist", "ferrus.svg"] {
        let file = release.join(&entry).join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    fs::write(release.join("curl"), CURL).unwrap();
    fs::set_permissions(release.join("curl"), fs::Permissions::from_mode(0o755)).unwrap();
    let pack = format!(
        "tar -czf A {entry} && {{ command -v sha256sum >/dev/null && sha256sum A || shasum -a 256 A; }} > A.sha256"
    )
    .replace('A', &format!("ferrus-desktop-{target}.tar.gz"));
    let packed = Command::new("sh")
        .args(["-c", &pack])
        .current_dir(&release)
        .status();
    assert!(packed.unwrap().success());

    let apps = folder.path().join("apps");
    let installed = Installed {
        app: apps.join(LAYOUT[0]),
    };
    write_app(&installed.app, "1.0.0");
    let ferrus = Ferrus::at("ferrus".into()).with_programs_of(&release);
    let error = installed.download(&ferrus, "3.0.0").unwrap_err();
    assert!(error.to_string().contains("was not found"), "{error}");
    assert_eq!(names(&apps), [LAYOUT[0]]);

    installed.download(&ferrus, "2.0.0").unwrap();
    assert_eq!(version(&installed), "1.0.0");
    installed.replace().unwrap();
    assert_eq!(version(&installed), "2.0.0");
    installed.clean();
    assert_eq!(names(&apps), [LAYOUT[0]]);

    // What the release says of itself counts, and not only its name.
    write_app(&release.join(&entry), "1.5.0");
    let packed = Command::new("sh")
        .args(["-c", &pack])
        .current_dir(&release)
        .status();
    assert!(packed.unwrap().success());
    let error = installed.download(&ferrus, "2.0.0").unwrap_err();
    assert!(error.to_string().contains("ferrus 1.5.0"), "{error}");
}
