use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use crate::graph::Site;
use anyhow::{Context, Result, ensure};

pub(crate) fn location(value: &str) -> Result<Site> {
    let (file, line) = value.rsplit_once(':').context("Expected --at FILE:LINE")?;
    let file = relative_key(file).context("--at requires a root-relative file path")?;
    let line = line.parse::<usize>().context("Invalid --at line number")?;
    ensure!(line > 0, "--at line numbers start at 1");
    Ok(Site::new(&file, line))
}

#[derive(Default)]
pub(crate) struct Scope {
    excluded: BTreeSet<String>,
    deployments: Option<BTreeMap<String, Vec<Deployment>>>,
}

struct Deployment {
    version: String,
    executable: String,
    row: usize,
}

impl Scope {
    pub(crate) fn load(exclude: Option<&Path>, deployment: Option<&Path>) -> Result<Self> {
        let mut excluded = BTreeSet::new();
        if let Some(path) = exclude {
            let input = fs::read_to_string(path).context("Cannot read --exclude as UTF-8")?;
            for (i, line) in input.trim_start_matches('\u{feff}').lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let key = relative_key(line.trim())
                    .with_context(|| format!("Invalid relative path in --exclude row {}", i + 1))?;
                excluded.insert(key);
            }
        }
        let deployments = deployment.map(read_deployments).transpose()?;
        Ok(Self {
            excluded,
            deployments,
        })
    }

    pub(crate) fn excludes(&self, relative: &str) -> bool {
        !self.excluded.is_empty()
            && relative_key(relative).is_some_and(|key| self.excluded.contains(&key))
    }

    pub(crate) fn deployment(&self, project: &str) -> String {
        let entries = relative_key(project).and_then(|key| self.deployments.as_ref()?.get(&key));
        match entries {
            Some(entries) => {
                let details = entries
                    .iter()
                    .map(|entry| {
                        format!(
                            "{} ({}, deployment row {})",
                            entry.executable, entry.version, entry.row
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("listed {details}")
            }
            None => "unverified".to_owned(),
        }
    }

    pub(crate) fn has_deployment(&self) -> bool {
        self.deployments.is_some()
    }
}

fn read_deployments(path: &Path) -> Result<BTreeMap<String, Vec<Deployment>>> {
    let text = fs::read_to_string(path).context("Cannot read --deployment as UTF-8")?;
    let mut projects = BTreeMap::<String, Vec<Deployment>>::new();
    for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let row = i + 1;
        if line.trim().is_empty() || (row == 1 && line == "version\texecutable\tproject") {
            continue;
        }
        let mut fields = line.split('\t').map(str::trim);
        let version = fields.next().unwrap_or_default();
        let executable = fields.next().unwrap_or_default();
        let project = fields.next().unwrap_or_default();
        ensure!(
            fields.next().is_none()
                && !version.is_empty()
                && !version.chars().any(char::is_control)
                && path_part(executable),
            "Invalid --deployment row {row}. Expected version, executable name and project path"
        );
        let key = relative_key(project)
            .with_context(|| format!("Invalid project path in --deployment row {row}"))?;
        projects.entry(key).or_default().push(Deployment {
            version: version.to_owned(),
            executable: executable.to_owned(),
            row,
        });
    }
    Ok(projects)
}

fn path_part(part: &str) -> bool {
    !part.is_empty()
        && !part.ends_with(['.', ' '])
        && !part.chars().any(|c| {
            c.is_control() || matches!(c, '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
}

pub(crate) fn relative_key(path: &str) -> Option<String> {
    if path.starts_with(['/', '\\']) {
        return None;
    }
    let mut key = String::new();
    for part in path.trim_end_matches(['/', '\\']).split(['/', '\\']) {
        if part == "." {
            continue;
        }
        if !path_part(part) {
            return None;
        }
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(part);
    }
    if key.is_empty() {
        return None;
    }
    #[cfg(windows)]
    let key = key.to_lowercase();
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exclusions_and_multiple_executables_with_row_evidence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let exclusions = dir.path().join("exclude.txt");
        let deployments = dir.path().join("deployment.tsv");
        fs::write(&exclusions, "\u{feff}Local\\Generated\\\r\nBlank.cs\r\n")?;
        fs::write(
            &deployments,
            "\u{feff}version\texecutable\tproject\r\n2026-12-12\tPanel.exe\tLocal\\Panel.csproj\r\n\r\nv1.2\tBoard.exe\tLocal/Panel.csproj\r\n",
        )?;
        let scope = Scope::load(Some(&exclusions), Some(&deployments))?;
        assert!(scope.excludes("Local/Generated"));
        assert!(scope.excludes("Blank.cs"));
        assert!(!scope.excludes("Local/GeneratedCopy"));
        #[cfg(windows)]
        assert!(scope.excludes("LOCAL/generated"));
        assert!(scope.has_deployment());
        assert_eq!(
            scope.deployment("Local/Panel.csproj"),
            "listed Panel.exe (2026-12-12, deployment row 2), Board.exe (v1.2, deployment row 4)"
        );
        assert_eq!(scope.deployment("Other.csproj"), "unverified");
        assert_eq!(scope.deployment(""), "unverified");
        assert!(!Scope::default().has_deployment());
        Ok(())
    }

    #[test]
    fn rejects_rooted_paths_and_parent_components() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("scope.txt");
        for name in ["/absolute", "\\absolute", "C:relative", "App/../Other", "."] {
            fs::write(&input, name)?;
            assert!(Scope::load(Some(&input), None).is_err(), "{name}");
        }
        fs::write(&input, "v1\tPanel.exe\t../App.csproj\n")?;
        assert!(Scope::load(None, Some(&input)).is_err());
        fs::write(&input, "v1\t../Panel.exe\tApp.csproj\n")?;
        assert!(Scope::load(None, Some(&input)).is_err());
        Ok(())
    }
}
