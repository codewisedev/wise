//! What each agent CLI already offers on this computer: its models and its own skills.
//! Read from the CLI's own files; nothing is fetched and nothing is written.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wise_domain::Provider;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
}

impl std::fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSkill {
    pub name: String,
    pub description: String,
}

/// Claude Code has no command that lists models, so these are its documented aliases plus any
/// extra model its own cache says this account can use.
const CLAUDE_ALIASES: [(&str, &str); 4] = [
    ("fable", "Fable (latest)"),
    ("opus", "Opus (latest)"),
    ("sonnet", "Sonnet (latest)"),
    ("haiku", "Haiku (latest)"),
];

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn models(provider: Provider) -> Vec<ModelChoice> {
    home().map_or_else(Vec::new, |h| models_in(provider, &h))
}

pub fn skills(provider: Provider) -> Vec<ServiceSkill> {
    home().map_or_else(Vec::new, |h| skills_in(provider, &h))
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn models_in(provider: Provider, home: &Path) -> Vec<ModelChoice> {
    let mut out: Vec<ModelChoice> = vec![];
    let mut add = |id: &str, label: &str| {
        if !id.is_empty() && !out.iter().any(|m| m.id == id) {
            out.push(ModelChoice {
                id: id.into(),
                label: label.into(),
            });
        }
    };
    match provider {
        Provider::Codex => {
            if let Some(list) = read_json(&home.join(".codex/models_cache.json"))
                .and_then(|v| v["models"].as_array().cloned())
            {
                let mut shown: Vec<_> = list
                    .iter()
                    .filter(|m| m["visibility"] == "list")
                    .filter_map(|m| {
                        Some((
                            m["priority"].as_i64().unwrap_or(i64::MAX),
                            m["slug"].as_str()?,
                            m["display_name"].as_str().unwrap_or_default(),
                        ))
                    })
                    .collect();
                shown.sort_by_key(|m| m.0);
                for (_, slug, name) in shown {
                    add(slug, if name.is_empty() { slug } else { name });
                }
            }
        }
        Provider::Claude => {
            for (id, label) in CLAUDE_ALIASES {
                add(id, label);
            }
            let extra = read_json(&home.join(".claude.json"))
                .and_then(|v| v["additionalModelOptionsCache"].as_array().cloned())
                .unwrap_or_default();
            for m in &extra {
                if let Some(id) = m["value"].as_str() {
                    add(id, &format!("{} ({id})", m["label"].as_str().unwrap_or(id)));
                }
            }
        }
        _ => {}
    }
    out
}

/// `name:` and `description:` from a SKILL.md front matter block.
fn front_matter(text: &str) -> Option<(String, String)> {
    let body = text.strip_prefix("---")?;
    let block = &body[..body.find("\n---")?];
    let field = |key: &str| {
        block.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix(':')?.trim();
            Some(v.trim_matches(|c| c == '"' || c == '\'').to_owned())
        })
    };
    let name = field("name").filter(|n| !n.is_empty())?;
    Some((name, field("description").unwrap_or_default()))
}

/// Name and description of the skill in `dir`, if it is one.
fn skill_at(dir: &Path) -> Option<(String, String)> {
    front_matter(&std::fs::read_to_string(dir.join("SKILL.md")).ok()?)
}

/// Adds `prefix` + name for every `<dir>/*/SKILL.md`; returns how many it found.
fn skills_in_dir(dir: &Path, prefix: &str, found: &mut BTreeMap<String, String>) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut count = 0;
    for entry in entries.flatten() {
        if let Some((name, description)) = skill_at(&entry.path()) {
            found
                .entry(format!("{prefix}{name}"))
                .or_insert(description);
            count += 1;
        }
    }
    count
}

/// Skills of the plugins Claude Code would load: installed or synced, and not switched off.
fn claude_plugin_skills(home: &Path, found: &mut BTreeMap<String, String>) {
    let enabled = read_json(&home.join(".claude/settings.json"))
        .map(|v| v["enabledPlugins"].clone())
        .unwrap_or_default();
    let installed = read_json(&home.join(".claude/plugins/installed_plugins.json"))
        .and_then(|v| v["plugins"].as_object().cloned())
        .unwrap_or_default();
    let mut roots = vec![];
    for (key, installs) in &installed {
        if enabled[key.as_str()] == false {
            continue;
        }
        let name = key.split('@').next().unwrap_or(key).to_owned();
        for install in installs.as_array().into_iter().flatten() {
            if let Some(path) = install["installPath"].as_str() {
                roots.push((name.clone(), PathBuf::from(path)));
            }
        }
    }
    // Plugins synced from claude.ai: `synced/<account>/<plugin>`.
    let synced = std::fs::read_dir(home.join(".claude/plugins/synced"));
    for account in synced.into_iter().flatten().flatten() {
        for plugin in std::fs::read_dir(account.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = plugin.file_name().to_string_lossy().into_owned();
            if enabled[format!("{name}@synced").as_str()] != false {
                roots.push((name, plugin.path()));
            }
        }
    }
    // Claude names a plugin's skill `plugin:skill`.
    for (name, root) in roots {
        let prefix = format!("{name}:");
        let manifest = read_json(&root.join(".claude-plugin/plugin.json"))
            .map(|v| v["skills"].clone())
            .unwrap_or_default();
        // The manifest may name one path or several, each a skill or a folder of skills.
        let listed = manifest.as_array().cloned().unwrap_or(vec![manifest]);
        let mut count = skills_in_dir(&root.join("skills"), &prefix, found);
        for path in listed.iter().filter_map(|p| p.as_str()) {
            let dir = root.join(path);
            if let Some((skill, description)) = skill_at(&dir) {
                found
                    .entry(format!("{prefix}{skill}"))
                    .or_insert(description);
                count += 1;
            } else {
                count += skills_in_dir(&dir, &prefix, found);
            }
        }
        // Some plugins ship their skills under `.claude/skills` instead.
        if count == 0 {
            skills_in_dir(&root.join(".claude/skills"), &prefix, found);
        }
    }
}

pub(crate) fn skills_in(provider: Provider, home: &Path) -> Vec<ServiceSkill> {
    let mut found = BTreeMap::new();
    match provider {
        Provider::Codex => {
            let root = home.join(".codex/skills");
            skills_in_dir(&root, "", &mut found);
            skills_in_dir(&root.join(".system"), "", &mut found);
        }
        Provider::Claude => {
            skills_in_dir(&home.join(".claude/skills"), "", &mut found);
            claude_plugin_skills(home, &mut found);
        }
        _ => {}
    }
    found
        .into_iter()
        .map(|(name, description)| ServiceSkill { name, description })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn codex_models_list_only_visible_ones_in_priority_order() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            &tmp.path().join(".codex/models_cache.json"),
            r#"{"models":[
              {"slug":"b","display_name":"B","visibility":"list","priority":2},
              {"slug":"hidden","display_name":"H","visibility":"hide","priority":0},
              {"slug":"a","display_name":"A","visibility":"list","priority":1}]}"#,
        );
        let ids: Vec<_> = models_in(Provider::Codex, tmp.path())
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn claude_models_keep_aliases_and_add_account_models_once() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            &tmp.path().join(".claude.json"),
            r#"{"additionalModelOptionsCache":[{"value":"claude-x[1m]","label":"X"},{"value":"opus","label":"dup"}]}"#,
        );
        let ids: Vec<_> = models_in(Provider::Claude, tmp.path())
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(ids, ["fable", "opus", "sonnet", "haiku", "claude-x[1m]"]);
        assert!(models_in(Provider::Fixture, tmp.path()).is_empty());
    }

    #[test]
    fn plugin_skills_follow_the_manifest_and_skip_switched_off_plugins() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let skill = |dir: &str, name: &str| {
            write(
                &home.join(dir).join("SKILL.md"),
                &format!("---\nname: {name}\n---\n"),
            );
        };
        skill("on/skills/deep/nested", "nested");
        write(
            &home.join("on/.claude-plugin/plugin.json"),
            r#"{"skills":["./skills/deep/nested"]}"#,
        );
        skill("off/skills/gone", "gone");
        skill(".claude/plugins/synced/account/data/skills/query", "query");
        write(
            &home.join(".claude/plugins/installed_plugins.json"),
            &serde_json::json!({"plugins": {
                "on@m": [{"installPath": home.join("on")}],
                "off@m": [{"installPath": home.join("off")}],
            }})
            .to_string(),
        );
        write(
            &home.join(".claude/settings.json"),
            r#"{"enabledPlugins":{"on@m":true,"off@m":false}}"#,
        );
        let names: Vec<_> = skills_in(Provider::Claude, home)
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["data:query", "on:nested"]);
    }

    #[test]
    fn missing_files_give_empty_lists_not_errors() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(models_in(Provider::Codex, tmp.path()).is_empty());
        assert!(skills_in(Provider::Claude, tmp.path()).is_empty());
    }

    #[test]
    fn claude_skills_come_from_its_folder_and_installed_plugins_deduplicated() {
        let tmp = tempfile::tempdir().unwrap();
        let h = tmp.path();
        write(
            &h.join(".claude/skills/one/SKILL.md"),
            "---\nname: one\ndescription: \"First\"\n---\nbody",
        );
        write(&h.join(".claude/skills/broken/SKILL.md"), "no front matter");
        let plugin = h.join("p/1.0");
        let hidden = h.join("q/1.0");
        write(
            &hidden.join(".claude/skills/three/SKILL.md"),
            "---\nname: three\ndescription: Third\n---\n",
        );
        write(
            &plugin.join("skills/two/SKILL.md"),
            "---\nname: two\ndescription: Second\n---\n",
        );
        write(
            &plugin.join("skills/one/SKILL.md"),
            "---\nname: one\ndescription: Shadowed\n---\n",
        );
        write(
            &h.join(".claude/plugins/installed_plugins.json"),
            &format!(
                r#"{{"plugins":{{"p@m":[{{"installPath":"{}"}}],"q@m":[{{"installPath":"{}"}}]}}}}"#,
                plugin.display(),
                hidden.display()
            ),
        );
        let skills = skills_in(Provider::Claude, h);
        let names: Vec<_> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["one", "p:one", "p:two", "q:three"]);
        assert_eq!(skills[0].description, "First");
        assert_eq!(
            skills[1].description, "Shadowed",
            "a plugin's skill keeps its own entry"
        );
    }

    #[test]
    fn codex_skills_come_only_from_its_skills_folder() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            &tmp.path().join(".codex/skills/s/SKILL.md"),
            "---\nname: s\ndescription: d\n---\n",
        );
        write(
            &tmp.path().join(".codex/skills/.system/sys/SKILL.md"),
            "---\nname: sys\ndescription: d\n---\n",
        );
        write(
            &tmp.path().join(".claude/skills/c/SKILL.md"),
            "---\nname: c\ndescription: d\n---\n",
        );
        let names: Vec<_> = skills_in(Provider::Codex, tmp.path())
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["s", "sys"]);
    }
}
