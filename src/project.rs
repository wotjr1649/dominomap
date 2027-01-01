use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Project {
    sdk: bool,
    compiles: Vec<String>,
    references: Vec<String>,
}

// Read literal start tags and attributes without expanding MSBuild expressions.
pub(crate) fn extract(mut source: &str) -> Project {
    let mut project = Project::default();
    while let Some((_, rest)) = source.split_once('<') {
        if let Some(comment) = rest.strip_prefix("!--") {
            let Some((_, after)) = comment.split_once("-->") else {
                break;
            };
            source = after;
            continue;
        }
        if let Some(cdata) = rest.strip_prefix("![CDATA[") {
            let Some((_, after)) = cdata.split_once("]]>") else {
                break;
            };
            source = after;
            continue;
        }
        let mut quote = None;
        let Some(end) = rest.char_indices().find_map(|(index, ch)| {
            match (quote, ch) {
                (Some(open), ch) if open == ch => quote = None,
                (None, '\'' | '"') => quote = Some(ch),
                (None, '>') => return Some(index),
                _ => {}
            }
            None
        }) else {
            break;
        };
        source = &rest[end + 1..];
        let tag = &rest[..end];
        let name_end = tag
            .find(|ch: char| ch.is_whitespace() || ch == '/')
            .unwrap_or(tag.len());
        let (name, attrs) = tag.split_at(name_end);
        match name {
            "Project" => project.sdk |= attribute(attrs, "Sdk").is_some(),
            "Sdk" => project.sdk = true,
            "Compile" | "ProjectReference" => {
                if let Some(value) = attribute(attrs, "Include") {
                    let items = if name == "Compile" {
                        &mut project.compiles
                    } else {
                        &mut project.references
                    };
                    items.extend(value.split(';').map(str::trim).map(str::to_owned));
                }
            }
            _ => {}
        }
    }
    project
}

fn attribute<'a>(mut attrs: &'a str, name: &str) -> Option<&'a str> {
    while !attrs.trim_start().is_empty() {
        let (key, rest) = attrs.trim_start().split_once('=')?;
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|ch| matches!(*ch, '\'' | '"'))?;
        let (value, after) = rest[1..].split_once(quote)?;
        if key.trim_end() == name {
            return Some(value);
        }
        attrs = after;
    }
    None
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

pub(crate) fn path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn include(directory: &str, value: &str) -> Option<String> {
    if value.is_empty()
        || value.starts_with(['/', '\\'])
        || value.contains([':', '*', '?', '$', '%', '&', '@'])
    {
        return None;
    }
    let mut parts: Vec<_> = directory.split('/').filter(|s| !s.is_empty()).collect();
    for part in value.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| path_key(&parts.join("/")))
}

#[derive(Default)]
pub(crate) struct Projects {
    directories: BTreeMap<String, Vec<(String, bool)>>,
    explicit: BTreeMap<String, BTreeSet<String>>,
    references: BTreeMap<String, BTreeSet<String>>,
}

impl Projects {
    pub fn new(manifests: BTreeMap<String, Project>) -> Self {
        let mut projects = Self::default();
        for (id, project) in manifests {
            let directory = parent(&id);
            projects
                .directories
                .entry(path_key(directory))
                .or_default()
                .push((id.clone(), project.sdk || project.compiles.is_empty()));
            for file in project
                .compiles
                .iter()
                .filter_map(|value| include(directory, value))
            {
                projects
                    .explicit
                    .entry(file)
                    .or_default()
                    .insert(id.clone());
            }
            let references = project
                .references
                .iter()
                .filter_map(|value| include(directory, value))
                .collect();
            projects.references.insert(id, references);
        }
        projects
    }

    pub fn owners(&self, file: &str) -> Vec<String> {
        // A source-only example has one implicit project. Once manifests
        // exist, a loose file stays searchable without becoming a caller.
        if self.directories.is_empty() {
            return vec![String::new()];
        }
        let file = path_key(file);
        let mut owners = self.explicit.get(&file).cloned().unwrap_or_default();
        let mut directory = parent(&file);
        loop {
            if let Some(projects) = self.directories.get(directory) {
                owners.extend(
                    projects
                        .iter()
                        .filter(|(_, implicit)| *implicit)
                        .map(|(id, _)| id.clone()),
                );
                break;
            }
            if directory.is_empty() {
                break;
            }
            directory = parent(directory);
        }
        owners.into_iter().collect()
    }

    pub fn references(&self, from: &str, to: &str) -> bool {
        from == to
            || self
                .references
                .get(from)
                .is_some_and(|refs| refs.contains(&path_key(to)))
    }

    pub(crate) fn links(&self) -> impl Iterator<Item = (String, &str)> {
        self.references
            .iter()
            .flat_map(|(from, refs)| refs.iter().map(move |to| (path_key(from), to.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_files_and_nested_projects_have_distinct_owners() {
        let projects = Projects::new(BTreeMap::from([
            (
                "A/Same.csproj".into(),
                extract(
                    r#"<Project><ItemGroup>
                    <Compile Include="Entry.cs;..\Shared.cs" />
                    <Compile Include="..\..\Outside.cs" />
                    <!-- <Compile Include="Ignored.cs" /> -->
                    <ProjectReference Include = '../B/Same.csproj' />
                </ItemGroup></Project>"#,
                ),
            ),
            (
                "B/Same.csproj".into(),
                extract(
                    r#"<Project Sdk="Microsoft.NET.Sdk"><ItemGroup>
                    <Compile Include='..\Shared.cs' Link="Shared.cs" />
                </ItemGroup></Project>"#,
                ),
            ),
            ("B/Nested/Other.csproj".into(), Project::default()),
        ]));

        assert_eq!(
            projects.owners("Shared.cs"),
            ["A/Same.csproj", "B/Same.csproj"]
        );
        assert_eq!(projects.owners("A/Entry.cs"), ["A/Same.csproj"]);
        assert!(projects.owners("A/Ignored.cs").is_empty());
        assert_eq!(
            projects.owners("B/Nested/Entry.cs"),
            ["B/Nested/Other.csproj"]
        );
        assert!(projects.owners("Outside.cs").is_empty());
        assert_eq!(Projects::default().owners("Outside.cs"), [""]);
        assert!(projects.references("A/Same.csproj", "B/Same.csproj"));
        assert!(!projects.references("B/Same.csproj", "A/Same.csproj"));
    }
}
