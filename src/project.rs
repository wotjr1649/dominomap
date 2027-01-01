use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Project {
    sdk: bool,
    compiles: Vec<String>,
    references: Vec<String>,
    // It opens its internal types to another assembly.
    #[serde(default)]
    friends: bool,
}

// Read literal start tags and attributes without expanding MSBuild expressions.
// A damaged file must not replace the indexed ownership, so the XML structure
// is checked: closed constructs, matching tags, quoted attributes and one root.
pub(crate) fn extract(mut source: &str) -> Result<Project> {
    const DAMAGED: &str = "Malformed project XML";
    let mut project = Project::default();
    let mut open = Vec::new();
    let mut rooted = false;
    loop {
        let (text, rest) = match source.split_once('<') {
            Some((text, rest)) => (text, Some(rest)),
            None => (source, None),
        };
        ensure!(!open.is_empty() || text.trim().is_empty(), DAMAGED);
        let Some(rest) = rest else {
            break;
        };
        // A comment, CDATA section or processing instruction holds no element.
        let skipped = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
            .into_iter()
            .find_map(|(start, end)| Some((rest.strip_prefix(start)?, end)));
        if let Some((body, end)) = skipped {
            source = body.split_once(end).context(DAMAGED)?.1;
            continue;
        }
        let mut quote = None;
        let end = rest
            .char_indices()
            .find_map(|(index, ch)| {
                match (quote, ch) {
                    (Some(open), ch) if open == ch => quote = None,
                    (None, '\'' | '"') => quote = Some(ch),
                    (None, '>') => return Some(index),
                    _ => {}
                }
                None
            })
            .context(DAMAGED)?;
        source = &rest[end + 1..];
        let tag = &rest[..end];
        if tag.starts_with("!DOCTYPE") {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            ensure!(open.pop() == Some(name.trim_end()), DAMAGED);
            continue;
        }
        let (tag, empty) = match tag.strip_suffix('/') {
            Some(tag) => (tag, true),
            None => (tag, false),
        };
        let name_end = tag.find(char::is_whitespace).unwrap_or(tag.len());
        let (name, attrs) = tag.split_at(name_end);
        ensure!(is_name(name) && (!open.is_empty() || !rooted), DAMAGED);
        rooted = true;
        if !empty {
            open.push(name);
        }
        let attrs = attributes(attrs).context(DAMAGED)?;
        let value = |key| attrs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        match name {
            "Project" => project.sdk |= value("Sdk").is_some(),
            "Sdk" => project.sdk = true,
            "InternalsVisibleTo" => project.friends = true,
            "AssemblyAttribute" => {
                project.friends |=
                    value("Include").is_some_and(|to| to.contains("InternalsVisibleTo"));
            }
            "Compile" | "ProjectReference" => {
                if let Some(value) = value("Include") {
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
    ensure!(rooted && open.is_empty(), DAMAGED);
    Ok(project)
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == ':')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "_-.:".contains(c))
}

// `None` unless every attribute is a separate `name="value"` pair.
fn attributes(mut attrs: &str) -> Option<Vec<(&str, &str)>> {
    let mut found = Vec::new();
    while !attrs.trim_start().is_empty() {
        if !attrs.starts_with(char::is_whitespace) {
            return None;
        }
        let (key, rest) = attrs.trim_start().split_once('=')?;
        let key = key.trim_end();
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|ch| matches!(*ch, '\'' | '"'))?;
        let (value, after) = rest[1..].split_once(quote)?;
        if !is_name(key) || value.contains('<') {
            return None;
        }
        found.push((key, value));
        attrs = after;
    }
    Some(found)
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

#[derive(Clone, Default)]
pub(crate) struct Projects {
    directories: BTreeMap<String, Vec<(String, bool)>>,
    explicit: BTreeMap<String, BTreeSet<String>>,
    references: BTreeMap<String, BTreeSet<String>>,
    // Projects that declare `InternalsVisibleTo`.
    friends: BTreeSet<String>,
}

impl Projects {
    pub fn new(manifests: BTreeMap<String, Project>) -> Self {
        let mut projects = Self::default();
        for (id, project) in manifests {
            if project.friends {
                projects.friends.insert(id.clone());
            }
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

    // A source file declares `InternalsVisibleTo`, as a project file can.
    pub fn befriend(&mut self, id: &str) {
        self.friends.insert(id.to_owned());
    }

    pub fn friends(&self) -> &BTreeSet<String> {
        &self.friends
    }

    // Whether `viewer` can name a type that `owner` declares. A friend is not
    // matched to its name, so a link to its internal type stays inferred.
    pub fn shows(&self, viewer: &str, owner: &str, public: bool) -> bool {
        self.references(viewer, owner)
            && (public || viewer == owner || self.friends.contains(owner))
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
                )
                .unwrap(),
            ),
            (
                "B/Same.csproj".into(),
                extract(
                    r#"<Project Sdk="Microsoft.NET.Sdk"><ItemGroup>
                    <Compile Include='..\Shared.cs' Link="Shared.cs" />
                </ItemGroup></Project>"#,
                )
                .unwrap(),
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

    #[test]
    fn damaged_xml_is_rejected() {
        for source in [
            "",
            "<!-- only a comment -->",
            "<Project>",
            "<Project><ItemGroup></Project>",
            "<Project></Project",
            "<Project><Compile Include=\"A.cs\"",
            "<Project><Compile Include=\"A.cs /></Project>",
            "<Project><Compile Include=A.cs /></Project>",
            "<Project><Compile Include=\"A.cs\"Link=\"B\" /></Project>",
            "<Project><!-- </Project>",
            "<Project><![CDATA[x</Project>",
            "<?xml version=\"1.0\"?",
            "<Project/><Project/>",
            "<Project/>left over",
            "<Project>\n<<<<<<< HEAD\n<Compile Include=\"A.cs\" />\n</Project>",
        ] {
            assert!(extract(source).is_err(), "{source}");
        }
        for source in [
            "<Project />",
            "<?xml version=\"1.0\"?>\n<Project\n  Sdk = 'x'\n></Project >\n<!-- end -->\n",
            "<Project><A Condition=\"'$(B)' > '1'\">a > b</A><C/></Project>",
        ] {
            assert!(extract(source).is_ok(), "{source}");
        }
    }
}
