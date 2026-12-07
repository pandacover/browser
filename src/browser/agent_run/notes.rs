//! Site notes (05) in the browser: loading them, giving a page's note to the model once per
//! chat, and the panel's list and editor (Settings → Site notes).

use serde_json::{Value, json};

use super::AgentUi;
use crate::{
    agent::skills::{self, Skill},
    browser::Browser,
    session,
};

impl AgentUi {
    /// Built-ins overlaid by the user's files; files that can't be read are kept as errors to
    /// show in Settings.
    pub(super) fn reload_skills(&mut self) {
        let mut user = Vec::new();
        self.skill_errors.clear();
        self.skill_files.clear();
        for (file, text) in session::load_skill_files() {
            match skills::parse(&text, false) {
                Ok(s) => {
                    self.skill_files.push((s.name.clone(), file));
                    user.push(s);
                }
                Err(e) => self.skill_errors.push((file, e)),
            }
        }
        self.skills = skills::merge(skills::built_ins(), user);
    }

    /// Add the note for `url` to `text` if this chat hasn't had it yet. Returns its title.
    pub(in crate::browser) fn site_note(&mut self, url: &str, text: &mut String) -> Option<String> {
        skills::attach(text, url, &self.skills, &self.settings.skills_off, &mut self.t.chat.notes_sent)
    }

    fn user_note(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name && !s.built_in)
    }

    /// Remove the files a user note was read from.
    fn delete_note_files(&self, name: &str) {
        for (_, file) in self.skill_files.iter().filter(|(n, _)| n == name) {
            session::delete_skill_file(file);
        }
    }

    pub(super) fn notes_json(&self, page_url: &str) -> Value {
        if !self.notes_open {
            return Value::Null;
        }
        let list: Vec<Value> = self
            .skills
            .iter()
            .map(|s| {
                json!({
                    "name": s.name,
                    "title": s.title,
                    "builtIn": s.built_in,
                    "copy": !s.built_in && skills::is_built_in(&s.name),
                    "learned": s.learned,
                    "on": !self.settings.skills_off.contains(&s.name),
                    "matches": s.matches,
                    "text": s.text,
                })
            })
            .collect();
        json!({
            "list": list,
            "errors": self.skill_errors.iter().map(|(f, e)| json!({ "file": f, "error": e })).collect::<Vec<_>>(),
            "template": skills::template(page_url),
            "saved": self.notes_saved,
            "failed": self.notes_failed,
            "error": self.notes_error,
        })
    }
}

impl Browser {
    /// The panel's site-notes messages.
    pub(super) fn notes_message(&mut self, cmd: &str, msg: &Value) {
        let text = |k: &str| msg[k].as_str().unwrap_or_default().to_string();
        let a = &mut self.agent;
        match cmd {
            "notes" => {
                a.notes_open = true;
                a.reload_skills();
            }
            "closeNotes" => a.notes_open = false,
            "noteSave" => {
                let seq = msg["seq"].as_u64().unwrap_or(0);
                match skills::parse(&text("text"), false) {
                    Ok(s) => {
                        // The note's file is <name>.md: the file it came from goes, if it was
                        // another (renamed, or a file the user named themselves). A built-in
                        // isn't a file and stays.
                        let new_file = format!("{}.md", s.name);
                        for old in [text("name"), s.name.clone()] {
                            if a.user_note(&old).is_some() {
                                for (_, file) in a.skill_files.iter().filter(|(n, f)| *n == old && *f != new_file) {
                                    session::delete_skill_file(file);
                                }
                            }
                        }
                        session::save_skill(&s.name, &s.text);
                        a.reload_skills();
                        a.notes_saved = seq;
                        a.notes_error.clear();
                    }
                    Err(e) => {
                        a.notes_failed = seq;
                        a.notes_error = e;
                    }
                }
            }
            "noteOff" => {
                let name = text("name");
                if a.skills.iter().any(|s| s.name == name) {
                    a.settings.skills_off.retain(|n| *n != name);
                    if msg["off"] == true {
                        a.settings.skills_off.push(name);
                    }
                    a.save_settings();
                }
            }
            // Deleting the user's copy of a built-in is Reset: the built-in is back.
            "noteDelete" => {
                let name = text("name");
                if a.user_note(&name).is_some() {
                    a.delete_note_files(&name);
                    a.reload_skills();
                }
            }
            _ => return,
        }
        a.dirty = true;
    }
}
