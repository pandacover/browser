//! User tab groups belong to a space. The Agent panel can target tabs across spaces.

use serde_json::{Value, json};

use super::{Browser, NEW_TAB_URL, TabId, UI_ORIGIN, session};

impl Browser {
    pub(super) fn on_tab_group_message(&mut self, msg: &Value) {
        if msg["space"].as_u64() != Some(u64::from(self.space)) {
            return;
        }
        match self.change_tab_group(msg) {
            Ok(()) => self.ui_dirty = true,
            Err(text) => {
                if let Some(view) = &self.ui {
                    view.post_json(&json!({ "type": "tabGroupError", "text": text }).to_string());
                }
            }
        }
    }

    fn change_tab_group(&mut self, msg: &Value) -> Result<(), &'static str> {
        let Some(space) = self.spaces.iter_mut().find(|s| s.id == self.space) else { return Ok(()) };
        let groups = &mut space.tab_groups;
        let collapsed = &mut space.collapsed_tab_groups;
        let command = msg["cmd"].as_str().unwrap_or_default();
        let group = msg["group"].as_str();
        let tab = || msg["id"].as_u64().and_then(|id| TabId::try_from(id).ok());
        let new_name = |except: Option<&str>| {
            let name = msg["name"].as_str().and_then(session::tab_group_name).ok_or("Enter a group name other than No groups.")?;
            let lower = name.to_lowercase();
            if groups.iter().any(|g| Some(g.as_str()) != except && g.to_lowercase() == lower) {
                return Err("A group already has that name.");
            }
            Ok(name)
        };
        match command {
            "createTabGroup" | "setTabGroup" => {
                let id = tab().ok_or("That tab is unavailable.")?;
                let tab = self.tabs.iter_mut().find(|t| t.id == id && t.space == self.space && t.owner.is_none())
                    .ok_or("That tab is unavailable.")?;
                let group = if command == "createTabGroup" {
                    let name = new_name(None)?;
                    groups.push(name.clone());
                    Some(name)
                } else if msg.get("group").is_some_and(Value::is_null) {
                    None
                } else {
                    Some(groups.iter().find(|g| Some(g.as_str()) == group).ok_or("That group is unavailable.")?.clone())
                };
                tab.group = group;
            }
            "renameTabGroup" | "deleteTabGroup" => {
                let index = groups.iter().position(|g| Some(g.as_str()) == group).ok_or("That group is unavailable.")?;
                let replacement = if command == "renameTabGroup" {
                    let name = new_name(group)?;
                    groups[index] = name.clone();
                    Some(name)
                } else {
                    groups.remove(index);
                    None
                };
                if let Some(index) = collapsed.iter().position(|name| Some(name.as_str()) == group) {
                    if let Some(name) = &replacement {
                        collapsed[index] = name.clone();
                    } else {
                        collapsed.remove(index);
                    }
                }
                for tab in self.tabs.iter_mut().filter(|t| t.space == self.space && t.group.as_deref() == group) {
                    tab.group = replacement.clone();
                }
            }
            "setTabGroupCollapsed" => {
                let name = groups.iter().find(|g| Some(g.as_str()) == group).ok_or("That group is unavailable.")?;
                match msg["collapsed"].as_bool() {
                    Some(true) if !collapsed.contains(name) => collapsed.push(name.clone()),
                    Some(false) => collapsed.retain(|g| g != name),
                    _ => {}
                }
            }
            _ => return Ok(()),
        }
        Ok(())
    }

    pub(super) fn is_agent_target(&self, id: TabId) -> bool {
        self.tab(id).is_some_and(|tab| {
            tab.owner.is_none() && (tab.url == NEW_TAB_URL || !tab.url.starts_with(UI_ORIGIN)) && !self.agent.is_signin_tab(id)
        })
    }

    pub(super) fn agent_target_groups(&self) -> Vec<Value> {
        let mut result = Vec::new();
        let mut ungrouped = Vec::new();
        for space in &self.spaces {
            let mut named: Vec<_> = space.tab_groups.iter().map(|name| (name, Vec::new())).collect();
            for id in self.space_order(space.id).into_iter().filter(|&id| self.is_agent_target(id)) {
                let Some(tab) = self.tab(id) else { continue };
                let title = if tab.url == NEW_TAB_URL || tab.url.is_empty() {
                    "New tab"
                } else if tab.title.is_empty() {
                    tab.url.as_str()
                } else {
                    tab.title.as_str()
                };
                let title = if space.id == self.space { title.to_string() } else { format!("{title} · {}", space.name) };
                let entry = json!({ "id": id, "title": title, "busy": self.agent.holder(id).is_some() });
                if let Some((_, tabs)) = named.iter_mut().find(|(name, _)| Some(name.as_str()) == tab.group.as_deref()) {
                    tabs.push(entry);
                } else {
                    ungrouped.push(entry);
                }
            }
            for (name, tabs) in named.into_iter().filter(|(_, tabs)| !tabs.is_empty()) {
                let label = if space.id == self.space { name.clone() } else { format!("{name} · {}", space.name) };
                result.push(json!({ "label": label, "tabs": tabs }));
            }
        }
        if !ungrouped.is_empty() {
            result.push(json!({ "label": "No groups", "tabs": ungrouped }));
        }
        result
    }
}
