//! Picked vault items → `session.create` grants (spec 010 T025).

use divider_proto::rpc::Grant;

use super::{Item, Project};

/// The grants for `picked` (item names or variable names) of `project`,
/// for a session on the host whose project folder is `folder` (the vault
/// location's path). Keys that need domains are refused by name.
pub fn grants_for(project: &Project, folder: &str, picked: &[&str]) -> Result<Vec<Grant>, String> {
    let mut out = Vec::new();
    for p in picked {
        let item =
            find(project, p).ok_or_else(|| format!("no key {p:?} in project {}", project.name))?;
        if item.needs_domains() {
            return Err(format!(
                "key {:?} needs domains before it can be given to a session",
                item.name
            ));
        }
        out.push(grant(item, folder));
    }
    Ok(out)
}

/// An item by name or variable name (case-insensitive).
pub fn find<'a>(project: &'a Project, name: &str) -> Option<&'a Item> {
    project
        .items
        .iter()
        .find(|i| i.name.eq_ignore_ascii_case(name))
        .or_else(|| project.items.iter().find(|i| i.env == name))
}

pub fn grant(item: &Item, folder: &str) -> Grant {
    Grant {
        item: item.id.clone(),
        version: item.version,
        name: item.name.clone(),
        env: item.env.clone(),
        mode: item.mode,
        value: item.value.clone(),
        project: folder.to_owned(),
        hosts: item.inject.hosts.clone(),
        methods: item.inject.methods.clone(),
        header: item.inject.header.clone(),
    }
}

#[cfg(test)]
mod tests {
    use divider_proto::rpc::{GrantMode, Secret};

    use super::super::{Inject, Location};
    use super::*;

    fn item(name: &str, env: &str, mode: GrantMode, hosts: &[&str]) -> Item {
        Item {
            id: format!("id-{name}"),
            name: name.into(),
            env: env.into(),
            value: Secret::new("v".into()),
            mode,
            inject: Inject {
                hosts: hosts.iter().map(|h| h.to_string()).collect(),
                methods: Some(vec!["POST".into()]),
                header: None,
            },
            version: 4,
            created_ms: 1,
            updated_ms: 2,
            updated_by: "owner".into(),
            origin: "typed".into(),
        }
    }

    #[test]
    fn maps_items_and_refuses_needs_domains() {
        let project = Project {
            id: "p".into(),
            name: "shop".into(),
            locations: vec![Location {
                host: "vps".into(),
                path: "/srv/shop".into(),
            }],
            recipients: vec!["age1x".into()],
            items: vec![
                item(
                    "OpenAI",
                    "OPENAI_API_KEY",
                    GrantMode::Hidden,
                    &["api.openai.com"],
                ),
                item("Db", "DATABASE_URL", GrantMode::Env, &[]),
                item("Raw", "RAW", GrantMode::Hidden, &[]),
            ],
        };
        let g = grants_for(&project, "/srv/shop", &["openai", "DATABASE_URL"]).unwrap();
        assert_eq!(g[0].env, "OPENAI_API_KEY");
        assert_eq!(g[0].version, 4);
        assert_eq!(g[0].project, "/srv/shop");
        assert_eq!(g[0].methods.as_deref(), Some(&["POST".to_owned()][..]));
        assert_eq!(g[1].mode, GrantMode::Env);
        assert!(
            grants_for(&project, "/srv/shop", &["Raw"])
                .unwrap_err()
                .contains("needs domains")
        );
        assert!(grants_for(&project, "/srv/shop", &["nope"]).is_err());
    }
}
