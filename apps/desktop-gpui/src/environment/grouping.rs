//! Which projects on different environments are the same project
//! (`client-runtime/src/state/projectGrouping.ts`): checkouts of one repository group by its
//! identity unless the "Project grouping" setting keeps them apart.

use crate::model::shell::Project;
use serde_json::Value;

/// `SidebarProjectGroupingMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupingMode {
    Repository,
    RepositoryPath,
    Separate,
}

impl GroupingMode {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("repository_path") => Self::RepositoryPath,
            Some("separate") => Self::Separate,
            _ => Self::Repository,
        }
    }
}

fn is_windows_like(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || path.starts_with("\\\\")
}

/// `normalizeProjectPathForComparison`, for the paths the grouping compares.
pub fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    let windows = is_windows_like(trimmed);
    let mut normalized = if windows {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    };
    let separator = if windows { '\\' } else { '/' };
    while normalized.len() > 1 && normalized.ends_with(separator) && !normalized.ends_with(":\\") {
        normalized.pop();
    }
    normalized
}

/// `repositoryGroupingKeyOf`: the upstream's key when the clone has an origin.
fn repository_key(identity: &Value) -> Option<&str> {
    identity
        .pointer("/origin/canonicalKey")
        .or_else(|| identity.get("canonicalKey"))
        .and_then(Value::as_str)
        .filter(|key| !key.contains('\0'))
}

/// `deriveRepositoryRelativeProjectPath`: where the project sits inside its repository.
fn relative_path(project: &Project) -> Option<String> {
    let root = project
        .repository_identity
        .as_ref()?
        .get("rootPath")
        .and_then(Value::as_str)?
        .trim();
    if root.is_empty() {
        return None;
    }
    let path = normalize_path(&project.workspace_root);
    let root = normalize_path(root);
    if path.is_empty() || root.is_empty() {
        return None;
    }
    if path == root {
        return Some(String::new());
    }
    let separator = if is_windows_like(&root) { '\\' } else { '/' };
    let prefix = if root.ends_with(separator) {
        root
    } else {
        format!("{root}{separator}")
    };
    let relative = path.strip_prefix(&prefix)?;
    Some(relative.replace('\\', "/"))
}

/// `derivePhysicalProjectKey`: one folder on one environment.
pub fn physical_key(project: &Project) -> String {
    format!(
        "{}:{}",
        project.environment_id,
        normalize_path(&project.workspace_root)
    )
}

/// `deriveLogicalProjectKey`: the key the sidebar groups projects under.
pub fn logical_key(project: &Project, mode: GroupingMode) -> String {
    if mode == GroupingMode::Separate {
        return physical_key(project);
    }
    let Some(key) = project.repository_identity.as_ref().and_then(repository_key) else {
        return physical_key(project);
    };
    if mode == GroupingMode::Repository {
        return key.to_owned();
    }
    match relative_path(project) {
        Some(relative) if !relative.is_empty() => format!("{key}::{relative}"),
        _ => key.to_owned(),
    }
}

/// `isRepositoryRootProject`.
pub fn is_repository_root(project: &Project) -> bool {
    relative_path(project).is_some_and(|relative| relative.is_empty())
}

/// The projects grouped with `project`, on every environment, the repository root first on
/// each (`resolveGroupDefaultProject`'s choice).
pub fn members<'a>(project: &Project, projects: &'a [Project], mode: GroupingMode) -> Vec<&'a Project> {
    let key = logical_key(project, mode);
    let mut members: Vec<&Project> = projects
        .iter()
        .filter(|p| p.archived_at.is_none() && logical_key(p, mode) == key)
        .collect();
    members.sort_by_key(|p| !is_repository_root(p));
    members
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::EnvId;
    use serde_json::json;

    fn project(env: &str, id: &str, root: &str, identity: Option<Value>) -> Project {
        let mut project: Project = serde_json::from_value(json!({
            "id": id, "title": id, "workspaceRoot": root, "repositoryIdentity": identity,
        }))
        .unwrap();
        project.environment_id = EnvId::new(env);
        project
    }

    #[test]
    fn clones_of_one_repository_group_across_environments() {
        let identity = |root: &str| {
            Some(json!({
                "canonicalKey": "github.com/me/fork",
                "origin": {"canonicalKey": "github.com/org/app"},
                "rootPath": root,
            }))
        };
        let here = project("primary", "a", "/home/me/app", identity("/home/me/app"));
        let there = project("box", "b", "/srv/app/", identity("/srv/app"));
        let sub = project("box", "c", "/srv/app/web", identity("/srv/app"));
        let loose = project("box", "d", "/srv/other", None);
        let all = vec![here.clone(), there.clone(), sub.clone(), loose.clone()];
        assert_eq!(logical_key(&here, GroupingMode::Repository), "github.com/org/app");
        assert_eq!(
            logical_key(&sub, GroupingMode::RepositoryPath),
            "github.com/org/app::web"
        );
        assert_eq!(logical_key(&there, GroupingMode::RepositoryPath), "github.com/org/app");
        assert_eq!(logical_key(&loose, GroupingMode::Repository), "box:/srv/other");
        assert_ne!(
            logical_key(&here, GroupingMode::Separate),
            logical_key(&there, GroupingMode::Separate)
        );
        let group = members(&here, &all, GroupingMode::Repository);
        assert_eq!(group.len(), 3);
        let on_box = group.iter().find(|p| p.environment_id == EnvId::new("box")).unwrap();
        assert_eq!(on_box.id, "b", "the repository root, not the subfolder");
    }

    #[test]
    fn paths_compare_without_trailing_separators() {
        assert_eq!(normalize_path("/srv/app/"), "/srv/app");
        assert_eq!(normalize_path("C:/Users/Me/App\\"), "c:\\users\\me\\app");
        assert_eq!(normalize_path("/"), "/");
    }
}
