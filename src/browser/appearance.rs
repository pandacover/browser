//! Space appearance is persisted separately from the in-progress editor transaction.
//! The UI never chooses a path. Only the six bundled IDs and local UUIDs are valid.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{fs, io::Write};

const SCENES: [&str; 6] = ["reverie", "afterglow", "solitude", "celestial", "eden", "drift"];
const JPEG: &str = "data:image/jpeg;base64,";
const MAX_ASSET: usize = 5 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Editor {
    pub token: u32,
    pub space: Option<SpaceId>,
    pub draft: Value,
    pub choosing: bool,
    pub presets: Vec<Value>,
    // Only the current draft's image is kept in memory between slider events.
    image: Option<(String, String)>,
    pub frame: frame_scene::Frame,
    pub sent: HashMap<String, (u64, String)>,
    pages: Vec<TabId>,
}

fn local(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == b'-' } else { c.is_ascii_hexdigit() })
}

fn percent(v: &Value, default: u64, lo: u64, hi: u64) -> u64 {
    v.as_f64().map(|n| n.round() as u64).unwrap_or(default).clamp(lo, hi)
}

/// Normalize each field independently, including sessions from older releases.
pub(crate) fn parse(v: &Value) -> Value {
    if !v.is_object() || v["version"].as_u64().is_some_and(|n| n != 1) {
        return Value::Null;
    }
    let points: Vec<_> = v["points"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let hex = p["color"].as_str()?.strip_prefix('#')?;
            if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let xy = |k: &str| p[k].as_f64().unwrap_or(0.5).clamp(0., 1.);
            Some(json!({"color":p["color"],"x":xy("x"),"y":xy("y")}))
        })
        .take(3)
        .collect();
    if points.is_empty() {
        return Value::Null;
    }
    let wallpaper = v["wallpaper"].as_str().filter(|s| SCENES.contains(s) || local(s)).unwrap_or("");
    let material = v["material"].as_str().filter(|s| matches!(*s, "glass" | "frosted")).unwrap_or("solid");
    let opacity = |key: &str| percent(&v["opacity"][key], if key == "tabs" { 0 } else { 100 }, 0, 100);
    json!({
        "version":1, "points":points, "wallpaper":wallpaper, "material":material,
        "intensity":percent(&v["intensity"],40,0,100), "grain":percent(&v["grain"],0,0,100),
        "x":percent(&v["x"],50,0,100), "y":percent(&v["y"],50,0,100),
        "dim":percent(&v["dim"],0,0,100), "blur":percent(&v["blur"],0,0,32),
        "zoom":percent(&v["zoom"],100,100,250),
        "opacity":{"sidebar":opacity("sidebar"),"toolbar":opacity("toolbar"),"tabs":opacity("tabs"),"agent":opacity("agent")}
    })
}

fn preset(v: &Value) -> Option<Value> {
    let id = v["id"].as_str().filter(|s| local(s))?;
    let name: String = v["name"].as_str()?.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    let appearance = parse(&v["appearance"]);
    if name.is_empty() || appearance.is_null() {
        return None;
    }
    Some(json!({"id":id,"name":name,"appearance":appearance}))
}

pub(crate) fn presets(v: &Value) -> Vec<Value> {
    v.as_array().into_iter().flatten().filter_map(preset).take(64).collect()
}

fn asset_dir() -> std::path::PathBuf {
    session::user_data_dir().join("wallpapers")
}

fn read_image(id: &str) -> Option<String> {
    if !local(id) {
        return None;
    }
    let path = asset_dir().join(id);
    if fs::metadata(&path).ok()?.len() > MAX_ASSET as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    bytes.starts_with(&[0xff, 0xd8, 0xff]).then(|| format!("{JPEG}{}", STANDARD.encode(bytes)))
}

/// Reclaim only app-owned images unreferenced by either recoverable snapshot.
/// Run before any editing, so an in-flight save can never race collection.
pub(super) fn collect_images() {
    let dir = asset_dir();
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut keep = std::collections::HashSet::new();
    for file in ["session.json", "session.json.bak"] {
        let path = session::user_data_dir().join(file);
        if !path.exists() {
            continue;
        }
        let Some(saved) = fs::read_to_string(path).ok().and_then(|s| session::parse(&s)) else { return };
        for a in saved.spaces.iter().map(|sp| &sp.appearance).chain(saved.presets.iter().map(|p| &p["appearance"])) {
            if let Some(id) = a["wallpaper"].as_str() {
                keep.insert(id.to_string());
            }
        }
    }
    for entry in entries.flatten() {
        if let Some(id) = entry.file_name().to_str()
            && local(id)
            && !keep.contains(id)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

impl Editor {
    fn commit_image(&self, appearance: &Value) -> Result<(), &'static str> {
        let Some(id) = appearance["wallpaper"].as_str().filter(|s| local(s)) else { return Ok(()) };
        let path = asset_dir().join(id);
        if path.is_file() {
            return Ok(());
        }
        let Some((_, data)) = self.image.as_ref().filter(|(key, _)| key == id) else {
            return Err("Choose the missing image again.");
        };
        let bytes = STANDARD.decode(&data[JPEG.len()..]).map_err(|_| "Invalid image.")?;
        if bytes.len() > MAX_ASSET || !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err("Invalid image.");
        }
        fs::create_dir_all(asset_dir()).map_err(|_| "Couldn’t create the wallpaper folder.")?;
        let mut file = fs::File::create_new(&path).map_err(|_| "Couldn’t save the image.")?;
        if file.write_all(&bytes).and_then(|_| file.sync_all()).is_err() {
            drop(file);
            let _ = fs::remove_file(path);
            return Err("Couldn’t save the image. Check available disk space.");
        }
        Ok(())
    }
}

impl Browser {
    pub(super) fn appearance<'a>(&'a self, space: &'a Space) -> &'a Value {
        if self.editor.space == Some(space.id) { &self.editor.draft } else { &space.appearance }
    }

    pub(super) fn accent<'a>(&'a self, space: &'a Space) -> &'a str {
        self.appearance(space)["points"][0]["color"].as_str().unwrap_or(&space.color)
    }

    pub(super) fn open_editor(&mut self) -> Value {
        self.editor.token = self.editor.token.wrapping_add(1);
        self.editor.space = Some(self.space);
        self.editor.draft = self.current_space().map(|s| s.appearance.clone()).unwrap_or_default();
        let mut assets = serde_json::Map::new();
        if let Some(id) = self.editor.draft["wallpaper"].as_str()
            && let Some(data) = read_image(id)
        {
            assets.insert(id.to_string(), Value::String(data));
        }
        let space = self.current_space();
        json!({"type":"open","mode":"appearance","token":self.editor.token,"colors":SPACE_COLORS,
            "space":{"id":self.space,"name":space.map(|s| &s.name),"color":space.map(|s| &s.color)},
            "appearance":self.editor.draft,"presets":self.editor.presets,"assets":assets})
    }

    pub(super) fn editor_message(&mut self, cmd: &str, msg: &Value) -> Result<(), &'static str> {
        if self.editor.space != Some(self.space) || msg["token"] != self.editor.token {
            return Ok(());
        }
        let id = msg["id"].as_str().unwrap_or_default();
        match cmd {
            "choosingWallpaper" => self.editor.choosing = msg["active"] == true,
            "loadWallpaper" => {
                if self.editor.presets.iter().any(|p| p["appearance"]["wallpaper"] == id)
                    && let Some(view) = &self.command
                {
                    view.post_json(
                        &json!({"type":"wallpaper","token":self.editor.token,"id":id,"data":read_image(id)}).to_string(),
                    );
                }
            }
            "importWallpaper" => {
                let Some(data) =
                    msg["data"].as_str().filter(|data| data.len() <= MAX_ASSET * 4 / 3 + 32 && data.starts_with(JPEG))
                else {
                    return Err("Choose a smaller image.");
                };
                if !local(id) || asset_dir().join(id).exists() {
                    return Err("Choose the image again.");
                }
                self.editor.image = Some((id.to_owned(), data.to_owned()));
            }
            "savePreset" => {
                let item = preset(msg).ok_or("Check the theme name and colors.")?;
                let index = self.editor.presets.iter().position(|p| p["id"] == id);
                if index.is_none() && self.editor.presets.len() >= 64 {
                    return Err("Remove a theme before saving another.");
                }
                self.editor.commit_image(&item["appearance"])?;
                if let Some(i) = index {
                    self.editor.presets[i] = item;
                } else {
                    self.editor.presets.push(item);
                }
                self.queue_session();
            }
            "deletePreset" => {
                self.editor.presets.retain(|p| p["id"] != id);
                self.queue_session();
            }
            "previewAppearance" | "applyAppearance" => {
                let next = parse(&msg["appearance"]);
                if next.is_null() && !msg["appearance"].is_null() {
                    return Err("Choose a valid color.");
                }
                if cmd == "applyAppearance" {
                    self.editor.commit_image(&next)?;
                    if let Some(space) = self.space_mut(self.space) {
                        space.appearance = next;
                    }
                    self.close_command_bar(true);
                    self.queue_session();
                } else if next != self.editor.draft {
                    self.editor.draft = next;
                    self.refresh_appearance();
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn end_editor(&mut self) {
        if self.editor.space.take().is_some() {
            self.editor.choosing = false;
            self.editor.image = None;
            self.editor.draft = Value::Null;
            // The editor only previews visible pages. Commit or roll back the rest now.
            self.theme_sent = None;
            self.refresh_appearance();
            self.ui_dirty = true;
        }
    }

    pub(super) fn update_frame_scene(&mut self, msg: &Value) {
        if self.theme_sent.is_none()
            || self.theme_sent.map(|rev| rev.to_string()).as_deref() != msg["revision"].as_str()
            || self.current_space().is_none_or(|space| self.appearance(space).is_null())
        {
            return;
        }
        let Some(encoded) = msg["pixels"].as_str().filter(|s| s.len() <= 55_000) else { return };
        let Ok(pixels) = STANDARD.decode(encoded) else { return };
        let grain = self.current_space().and_then(|space| self.appearance(space)["grain"].as_u64()).unwrap_or(0);
        if self.editor.frame.set(pixels, grain as u8) {
            self.layout();
        }
    }

    // The layout path updates only offsets. Slider edits update the webviews directly
    // without rebuilding the sidebar's tab tree or serializing a session snapshot.
    fn refresh_appearance(&mut self) {
        self.sync_space_theme();
    }

    pub(super) fn sync_scenery(&mut self) {
        let Some(space) = self.current_space() else { return };
        let a = self.appearance(space);
        if a.is_null() && self.editor.sent.is_empty() {
            return;
        }
        let area = self.host.client_rect();
        let scale = f64::from(self.host.scale(1000)) / 1000.;
        let rects = self.pane_rects();
        let sidebar = self.sidebar_rect();
        let agent = self.agent_rect();
        let toggle_x = self.host.scale(SIDEBAR_TOGGLE_LEFT_DIP);
        let toggle_y = sidebar.top + (self.host.scale(TOOLBAR_HEIGHT_DIP) - self.host.scale(SIDEBAR_TOGGLE_HEIGHT_DIP)) / 2;
        let mut surfaces = vec![
            ("sidebar".to_string(), "sidebar", self.ui.as_ref(), sidebar.left, sidebar.top),
            (
                "toggle".into(),
                if sidebar.right > 0 { "sidebar" } else { "toolbar" },
                self.sidebar_toggle.as_ref(),
                toggle_x,
                toggle_y,
            ),
            ("agent".into(), "agent", self.agent.views[0].as_ref(), agent.left, agent.top),
        ];
        for (i, rect) in rects.iter().enumerate() {
            surfaces.push((format!("toolbar{i}"), "toolbar", self.toolbars[i].as_ref(), rect.left, rect.top));
        }
        let mut pages = Vec::new();
        for id in self.visible_tabs() {
            if let Some(t) = self.tab(id).filter(|t| t.url == NEW_TAB_URL && t.space == self.space) {
                if !a.is_null() {
                    pages.push(id);
                }
                let rect = rects[self.pane_index(id)];
                surfaces.push((format!("page{id}"), "page", t.view.as_ref(), rect.left, rect.top + self.toolbar_height()));
            }
        }
        // Drop the backing image of hidden tabs. On return, layout sends a fresh crop.
        for &id in &self.editor.pages {
            if !pages.contains(&id)
                && let Some(view) = self.tab(id).filter(|t| t.url == NEW_TAB_URL).and_then(|t| t.view.as_ref())
            {
                view.eval(&format!(
                    "if (location.href === {NEW_TAB_URL:?}) window.__setScenery?.('page',[],{{appearance:null}})"
                ));
            }
        }
        let wallpaper = a["wallpaper"].as_str().unwrap_or_default();
        let mut image = None;
        let mut sent = HashMap::new();
        let mut base = DefaultHasher::new();
        (area, self.theme_sent, self.space, scale.to_bits(), self.editor.space).hash(&mut base);
        let data = json!({"revision":self.theme_sent.map(|n| n.to_string()), "appearance":a, "preview":self.editor.space.is_some(),
            "chrome":crate::theme::css_color(self.chrome_color()),
            "surface":self.space_surface().map(crate::theme::css_color),
            "page":crate::theme::css_color(self.navigation_background(self.space, NEW_TAB_URL))});
        for (key, role, view, x, y) in surfaces {
            let Some(view) = view else { continue };
            let mut hash = base.clone();
            (role, x, y).hash(&mut hash);
            let revision = hash.finish();
            let previous = self.editor.sent.get(&key);
            if !a.is_null() {
                sent.insert(key, (revision, wallpaper.to_string()));
            }
            if previous.is_some_and(|(old, _)| *old == revision) {
                continue;
            }
            let geometry = json!([area.width() as f64 / scale, area.height() as f64 / scale, x as f64 / scale, y as f64 / scale]);
            let asset = if local(wallpaper) && previous.is_none_or(|(_, id)| id != wallpaper) {
                image
                    .get_or_insert_with(|| {
                        let bytes = self
                            .editor
                            .image
                            .as_ref()
                            .filter(|(id, _)| id == wallpaper)
                            .map(|(_, data)| data.clone())
                            .or_else(|| read_image(wallpaper));
                        json!(bytes).to_string()
                    })
                    .as_str()
            } else {
                "null"
            };
            let guard = if role == "page" {
                format!("location.href === {NEW_TAB_URL:?}")
            } else {
                format!("location.href.startsWith({UI_ORIGIN:?})")
            };
            view.eval(&format!("if ({guard}) window.__setScenery?.({role:?},{geometry},{data},{asset})"));
        }
        self.editor.sent = sent;
        self.editor.pages = pages;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_limits_and_invalid_sources() {
        let theme = parse(&json!({"points":[{"color":"#aFb165","x":12,"y":-1},{"color":"pink"}],
            "wallpaper":"../../private", "opacity":{"sidebar":500}, "zoom":1, "dim":135}));
        assert_eq!(theme["points"], json!([{"color":"#aFb165","x":1.0,"y":0.0}]));
        assert_eq!(theme["wallpaper"], "");
        assert_eq!(theme["opacity"]["sidebar"], 100);
        assert_eq!(theme["dim"], 100);
        assert_eq!(theme["zoom"], 100);
        assert_eq!(parse(&theme), theme);
        assert_eq!(parse(&json!({"points":[{"color":"#12;red"}]})), Value::Null);
        assert!(!local("../000000000000000000000000000000000"));
    }

    #[test]
    fn sessions_preserve_distinct_themes_and_presets() {
        let id = "d5aa96a7-405f-4658-bf3a-0123456789ab";
        let theme = parse(&json!({"wallpaper":"solitude","points":[{"color":"#eaeafe"}]}));
        let original = json!({"tabs":[],"spaces":[{"appearance":theme},{"color":"#b9c3f1"}],
            "appearancePresets":[{"id":id,"name":"Morning","appearance":theme}]});
        let saved = session::parse(&original.to_string()).unwrap();
        let read = session::parse(&session::serialize(&saved).to_string()).unwrap();
        assert_eq!(read.spaces[0].appearance, theme);
        assert_eq!(read.spaces[1].appearance, Value::Null);
        assert_eq!(read.presets, saved.presets);
        assert_eq!(read.presets[0]["appearance"], theme);
    }
}
