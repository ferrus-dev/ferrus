//! Forget a project: delete what Ferrus keeps about it, and nothing that belongs to the user.

use super::*;
use crate::git;
use std::{fs, io};

const METADATA: &str = "project.toml";

/// Delete all data of a registered project, for good. The result is its name. The files of the project stay, and so
/// do its specifications, its skills, and `ferrus.toml`, which can be in the repository.
pub async fn delete_project(project_id: &str) -> Result<String> {
    let (id, data_dir) = (project_id.to_owned(), project_data_dir(project_id)?);
    let global = global_dir()?;
    tokio::task::spawn_blocking(move || delete_project_at(&id, &data_dir, &global)).await?
}

/// `global` is the folder with the data of all projects.
pub(super) fn delete_project_at(id: &str, data_dir: &Path, global: &Path) -> Result<String> {
    let text = match fs::read_to_string(data_dir.join(METADATA)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            anyhow::bail!("There is no project {id}")
        }
        text => text.with_context(|| format!("Cannot read the project {id}"))?,
    };
    let metadata: ProjectMetadata =
        toml::from_str(&text).with_context(|| format!("Cannot read the project {id}"))?;
    anyhow::ensure!(
        !is_working(&data_dir.join("ferrus.db")),
        "An agent is working in {}. Stop it first.",
        metadata.name
    );

    let workspace = Path::new(&metadata.workspace_dir);
    forget_in_git(workspace, data_dir, id);
    // The project is listed by its metadata. They go last, so that it can be deleted again when something fails.
    let entries = fs::read_dir(data_dir)
        .with_context(|| format!("Cannot read {}", data_dir.display()))?
        .collect::<io::Result<Vec<_>>>()?;
    for entry in entries {
        if entry.file_name() != METADATA {
            remove(&entry.path())?;
        }
    }
    forget_in_workspace(workspace, id, global)?;
    remove(data_dir)?;
    Ok(metadata.name)
}

/// Whether the process of a run is alive. A database that cannot be read has no work that could be lost.
fn is_working(database: &Path) -> bool {
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY);
    let tasks = connection.map(|connection| live_active_run_task_ids_from_database(&connection));
    matches!(tasks, Ok(Ok(tasks)) if !tasks.is_empty())
}

/// Have the repository forget the worktrees of the tasks, and the trees they were made from. It may be gone itself,
/// and what it still knows then does no harm.
fn forget_in_git(workspace: &Path, data_dir: &Path, id: &str) {
    for entry in fs::read_dir(data_dir.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if entry.file_name() != BASELINE_WORKTREE_METADATA_DIR
            && let Some(path) = path.to_str()
        {
            let _ = git::output(workspace, &["worktree", "remove", "--force", path]);
        }
    }

    let own = format!("refs/ferrus/projects/{id}/");
    let list = ["for-each-ref", "--format=delete %(refname)", &own];
    if let Ok(orders) = git::output(workspace, &list) {
        let _ = git::run(workspace, &["update-ref", "--stdin"], &orders);
    }
}

/// Delete the `.ferrus` folder of the workspace, if it is of this project: the folder can be a copy of another one.
fn forget_in_workspace(workspace: &Path, id: &str, global: &Path) -> Result<()> {
    let folder = workspace.join(".ferrus");
    let reference = workspace.join(LOCAL_PROJECT_TOML);
    let owner = fs::read_to_string(&reference).ok();
    let owner = owner.and_then(|text| toml::from_str::<LocalProjectRef>(&text).ok());
    if owner.is_none_or(|owner| owner.project_id != id) {
        return Ok(());
    }

    // In the home directory the same folder has the data of all projects.
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    match real(global).starts_with(real(&folder)) {
        true => remove(&reference),
        false => remove(&folder),
    }
}

/// A file, or a folder with all that is in it. That it is not there is fine.
fn remove(path: &Path) -> Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("Cannot delete {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "P-shop";

    /// A repository that is a project, and the folder with the data of all projects.
    struct Shop {
        dir: tempfile::TempDir,
    }

    impl Shop {
        fn new() -> Self {
            let shop = Self {
                dir: tempfile::tempdir().unwrap(),
            };
            shop.register(&shop.workspace(), ID);
            fs::write(shop.workspace().join("ferrus.toml"), "").unwrap();
            fs::write(shop.workspace().join(".gitignore"), ".ferrus/\n").unwrap();
            shop.git(&["init", "--quiet"]);
            shop.git(&["add", "."]);
            let me = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
            shop.git(&[&me[..], &["commit", "--quiet", "-m", "first"]].concat());
            shop
        }

        fn workspace(&self) -> PathBuf {
            self.dir.path().join("shop")
        }

        fn global(&self) -> PathBuf {
            self.dir.path().join("home/.ferrus")
        }

        fn data(&self, id: &str) -> PathBuf {
            self.global().join("projects").join(id)
        }

        fn register(&self, workspace: &Path, id: &str) {
            let data_dir = self.data(id);
            fs::create_dir_all(data_dir.join("worktrees/.baseline-trees")).unwrap();
            fs::create_dir_all(workspace.join(".ferrus/tasks")).unwrap();
            let reference = LocalProjectRef {
                project_id: id.into(),
                name: "shop".into(),
                data_dir: path_string(&data_dir),
            };
            let metadata = ProjectMetadata {
                id: id.into(),
                name: "shop".into(),
                workspace_dir: path_string(workspace),
                ferrus_dir: path_string(&workspace.join(".ferrus")),
                vcs: None,
                origin_repo: None,
                default_branch: None,
                current_head: None,
                created_at: timestamp(),
                last_opened_at: timestamp(),
                version: PROJECT_VERSION,
            };
            let reference = toml::to_string(&reference).unwrap();
            fs::write(workspace.join(LOCAL_PROJECT_TOML), reference).unwrap();
            let metadata = toml::to_string(&metadata).unwrap();
            fs::write(data_dir.join(METADATA), metadata).unwrap();
        }

        fn git(&self, arguments: &[&str]) -> String {
            let output = git::output(&self.workspace(), arguments).unwrap();
            String::from_utf8(output).unwrap()
        }

        fn delete(&self) -> Result<String> {
            delete_project_at(ID, &self.data(ID), &self.global())
        }
    }

    #[test]
    fn nothing_of_a_deleted_project_is_left_but_the_files_of_the_user() {
        let shop = Shop::new();
        let task = shop.data(ID).join("worktrees/t-001");
        let path = task.to_str().unwrap();
        shop.git(&["worktree", "add", "--quiet", "--detach", path]);
        fs::write(task.join("unfinished"), "").unwrap();
        let own = format!("refs/ferrus/projects/{ID}/baselines/t-001");
        let other = "refs/ferrus/projects/P-shop-2/baselines/t-001";
        for name in [&own, other] {
            shop.git(&["update-ref", name, "HEAD^{tree}"]);
        }
        shop.register(&shop.dir.path().join("other"), "P-shop-2");

        assert_eq!(shop.delete().unwrap(), "shop");
        assert!(!shop.data(ID).exists() && !shop.workspace().join(".ferrus").exists());
        assert!(shop.workspace().join("ferrus.toml").exists());
        assert_eq!(shop.git(&["status", "--porcelain"]), "");
        assert_eq!(shop.git(&["worktree", "list"]).lines().count(), 1);
        let references = shop.git(&["for-each-ref", "--format=%(refname)", "refs/ferrus"]);
        assert_eq!(references.trim(), other);
        assert!(shop.data("P-shop-2").join(METADATA).exists());

        let again = shop.delete().unwrap_err().to_string();
        assert_eq!(again, "There is no project P-shop");
    }

    #[test]
    fn a_project_whose_folder_is_gone_can_be_deleted() {
        let shop = Shop::new();
        fs::remove_dir_all(shop.workspace()).unwrap();
        shop.delete().unwrap();
        assert!(!shop.data(ID).exists());
    }

    /// `~/.ferrus` is then the folder of the project and that of all projects.
    #[test]
    fn a_project_in_the_home_directory_takes_no_other_with_it() {
        let shop = Shop::new();
        let home = shop.dir.path().join("home");
        shop.register(&home, ID);
        shop.register(&shop.dir.path().join("other"), "P-other");
        fs::write(shop.global().join("nano.toml"), "").unwrap();

        shop.delete().unwrap();
        assert!(!shop.data(ID).exists() && !home.join(LOCAL_PROJECT_TOML).exists());
        assert!(shop.data("P-other").join(METADATA).exists());
        assert!(shop.global().join("nano.toml").exists());
    }

    #[test]
    fn a_folder_that_became_another_project_keeps_its_data() {
        let shop = Shop::new();
        shop.register(&shop.workspace(), "P-later");
        shop.delete().unwrap();
        assert!(shop.workspace().join(LOCAL_PROJECT_TOML).exists());
        assert!(shop.data("P-later").exists());
    }

    #[tokio::test]
    async fn a_project_at_work_is_not_deleted() {
        let shop = Shop::new();
        let database = shop.data(ID).join("ferrus.db");
        initialize_database(&database).await.unwrap();
        let connection = open_runtime_database(&database).unwrap();
        connection
            .execute(
                "INSERT INTO tasks (id, path, status) VALUES ('t-001', 'a', 'executing')",
                [],
            )
            .unwrap();
        connection
            .execute("INSERT INTO runs (id, task_id, role, agent, status, started_at, updated_at, pid, workspace_path) VALUES ('r', 't-001', 'executor', 'nano', 'running', '2027', '2027', ?1, '/')", [std::process::id()])
            .unwrap();
        let refused = shop.delete().unwrap_err().to_string();
        assert_eq!(refused, "An agent is working in shop. Stop it first.");
        assert!(database.exists() && shop.workspace().join(LOCAL_PROJECT_TOML).exists());

        connection
            .execute("UPDATE runs SET status = 'finished'", [])
            .unwrap();
        drop(connection);
        shop.delete().unwrap();
        assert!(!database.exists());
    }
}
