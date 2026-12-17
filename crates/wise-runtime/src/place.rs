//! Where a run or workflow works: one folder resource of the project, or a private scratch folder.
use crate::git;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use wise_domain::{Error, Project, ResourceKind, Result, RunExtra};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A Git checkout is made from `top` for the run; `inside` is where the agent starts in it
    /// (empty when the chosen folder is the repository itself).
    Isolated { top: PathBuf, inside: PathBuf },
    /// A folder that is not a Git repository: the agent edits it directly.
    InPlace(PathBuf),
    /// No folder chosen: an empty private repository made for the run.
    Scratch,
}

/// How the chosen resource will be used, in words for the picker and the run detail.
pub fn describe(path: &Path) -> &'static str {
    match git::toplevel(path) {
        Some(top) if top == path => "Git repository: works in an isolated copy",
        Some(_) => "Inside a Git repository: works in an isolated copy of it",
        None => "Not a Git repository: edited directly",
    }
}

/// Resolves the choice. `None` is scratch space; remote resources, links and documents are context
/// for the agent, not places it can work in.
pub fn resolve(project: &Project, resource_id: Option<Uuid>, data_root: &Path) -> Result<Place> {
    let Some(id) = resource_id else {
        return Ok(Place::Scratch);
    };
    let resource = project
        .resources
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| Error("That resource no longer belongs to this project".into()))?;
    if resource.kind != ResourceKind::Folder {
        return Err(Error(format!(
            "\"{}\" is a {}: agents can read about it but not work in it. Choose a folder, or no folder.",
            resource.title,
            resource.kind.label().to_lowercase()
        )));
    }
    let path = PathBuf::from(&resource.location);
    if !path.is_dir() {
        return Err(Error(format!(
            "The folder \"{}\" is missing ({}). Re-add it on the Projects page.",
            resource.title, resource.location
        )));
    }
    Ok(match git::toplevel(&path) {
        Some(top) => {
            let inside = path
                .strip_prefix(&top)
                .unwrap_or(Path::new(""))
                .to_path_buf();
            Place::Isolated { top, inside }
        }
        None => {
            // A folder edited directly must never hold, or sit inside, Wise's own data.
            let (folder, data) = (
                path.canonicalize().unwrap_or(path.clone()),
                data_root.canonicalize().unwrap_or(data_root.to_path_buf()),
            );
            if data.starts_with(&folder) || folder.starts_with(&data) {
                return Err(Error(format!(
                    "\"{}\" contains Wise's own data, so agents must not edit it directly. Choose another folder.",
                    resource.title
                )));
            }
            Place::InPlace(path)
        }
    })
}

/// A task's other folder, resolved but not yet prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraPlace {
    pub title: String,
    pub place: Place,
}

/// The folders after the main one that a task works in. A nil id (no folder), the main one,
/// duplicates and anything that is not a folder of the project are skipped.
pub fn resolve_extras(
    project: &Project,
    chosen: &[Uuid],
    main: Option<Uuid>,
    data_root: &Path,
) -> Result<Vec<ExtraPlace>> {
    let mut seen = vec![];
    let mut out = vec![];
    for id in chosen {
        if id.is_nil() || Some(*id) == main || seen.contains(id) {
            continue;
        }
        let Some(resource) = project
            .resources
            .iter()
            .find(|r| r.id == *id && r.kind == ResourceKind::Folder)
        else {
            continue;
        };
        seen.push(*id);
        out.push(ExtraPlace {
            title: resource.title.clone(),
            place: resolve(project, Some(*id), data_root)?,
        });
    }
    Ok(out)
}

/// Makes the extras' working copies under `dir` (a Git folder gets its own isolated copy, a plain
/// folder is used as it is). With `branch`, each copy is on its own new branch `branch-xN`.
pub async fn prepare_extras(
    places: &[ExtraPlace],
    dir: &Path,
    branch: Option<&str>,
) -> Result<Vec<RunExtra>> {
    let mut out = vec![];
    for (n, extra) in places.iter().enumerate() {
        out.push(match &extra.place {
            Place::Isolated { top, inside } => {
                let tree = dir.join(format!("extra-{}", n + 1));
                let base = match branch {
                    Some(branch) => {
                        git::prepare_branch(top, &tree, &format!("{branch}-x{}", n + 1)).await?
                    }
                    None => git::prepare(top, &tree).await?,
                };
                RunExtra {
                    title: extra.title.clone(),
                    path: tree.join(inside),
                    root: tree,
                    base,
                    in_place: false,
                }
            }
            Place::InPlace(path) => RunExtra {
                title: extra.title.clone(),
                root: path.clone(),
                path: path.clone(),
                base: String::new(),
                in_place: true,
            },
            Place::Scratch => continue,
        });
    }
    Ok(out)
}

/// The prompt lines that tell an agent about the folders next to its own.
pub fn extras_note(main_title: &str, extras: &[RunExtra]) -> String {
    if extras.is_empty() {
        return String::new();
    }
    let mut out =
        String::from("\n\nThis task spans more than one folder. You start in the main one");
    if !main_title.is_empty() {
        out.push_str(&format!(" ({main_title})"));
    }
    out.push_str("; you may also read and change these:\n");
    for e in extras {
        out.push_str(&format!(
            "- {}: {} ({})\n",
            e.title,
            e.path.display(),
            if e.in_place {
                "edited directly"
            } else {
                "isolated copy"
            }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use wise_domain::Resource;

    fn project(resources: Vec<Resource>) -> Project {
        Project {
            id: Uuid::new_v4(),
            name: "P".into(),
            description: String::new(),
            color: String::new(),
            repository: None,
            resources,
            created_at: Utc::now(),
        }
    }
    fn folder(path: &Path) -> Resource {
        Resource {
            id: Uuid::new_v4(),
            title: "Folder".into(),
            kind: ResourceKind::Folder,
            location: path.display().to_string(),
        }
    }

    #[test]
    fn no_resource_is_scratch_and_a_project_needs_no_repository() {
        assert_eq!(
            resolve(&project(vec![]), None, Path::new("/data")).unwrap(),
            Place::Scratch
        );
    }

    #[test]
    fn folders_resolve_to_a_checkout_a_subfolder_of_one_or_an_in_place_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let repo = tmp.path().join("mono");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("backend")).unwrap();
        let plain = tmp.path().join("campaign");
        std::fs::create_dir(&plain).unwrap();
        let (a, b, c) = (folder(&repo), folder(&repo.join("backend")), folder(&plain));
        let p = project(vec![a.clone(), b.clone(), c.clone()]);
        assert_eq!(
            resolve(&p, Some(a.id), &data).unwrap(),
            Place::Isolated {
                top: repo.clone(),
                inside: PathBuf::new()
            }
        );
        assert_eq!(
            resolve(&p, Some(b.id), &data).unwrap(),
            Place::Isolated {
                top: repo,
                inside: PathBuf::from("backend")
            }
        );
        assert_eq!(
            resolve(&p, Some(c.id), &data).unwrap(),
            Place::InPlace(plain)
        );
    }

    #[test]
    fn remote_missing_and_foreign_resources_are_refused_with_a_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let link = Resource {
            id: Uuid::new_v4(),
            title: "Brief".into(),
            kind: ResourceKind::Link,
            location: "https://example.test/brief".into(),
        };
        let gone = folder(&tmp.path().join("gone"));
        let p = project(vec![link.clone(), gone.clone()]);
        assert!(
            resolve(&p, Some(link.id), &data)
                .unwrap_err()
                .0
                .contains("a link")
        );
        assert!(
            resolve(&p, Some(gone.id), &data)
                .unwrap_err()
                .0
                .contains("is missing")
        );
        assert!(
            resolve(&p, Some(Uuid::new_v4()), &data)
                .unwrap_err()
                .0
                .contains("no longer")
        );
    }

    #[test]
    fn a_folder_that_holds_or_sits_inside_the_data_folder_is_never_edited_directly() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("home/wise-data");
        std::fs::create_dir_all(&data).unwrap();
        let (home, inside) = (folder(&tmp.path().join("home")), folder(&data));
        let p = project(vec![home.clone(), inside.clone()]);
        for r in [&home, &inside] {
            let error = resolve(&p, Some(r.id), &data).unwrap_err().0;
            assert!(error.contains("Wise's own data"), "{error}");
        }
        let beside = tmp.path().join("home/media");
        std::fs::create_dir(&beside).unwrap();
        let ok = folder(&beside);
        assert!(resolve(&project(vec![ok.clone()]), Some(ok.id), &data).is_ok());
    }
}
