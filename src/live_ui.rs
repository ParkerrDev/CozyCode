//! The desktop assembles existing controls in the order named here. Neither
//! a layout nor a preview carries executable code, bindings or permissions.
use crate::{Error, Result, Store, check, extensions::Look};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};

pub const FILE: &str = "live-ui.json";
const PREVIOUS: &str = "live-ui.previous.json";
const LIMIT: u64 = 16_384;
const COLORS: &[&str] = &[
    "background",
    "surface",
    "sidebar",
    "line",
    "text",
    "muted",
    "accent",
    "selection",
    "link",
    "error",
    "bubble",
    "edge",
];

/// Defaults double as the whitelist and as the agent's discovery schema.
const AREAS: &[(&str, &[&str], &[&str])] = &[
    ("toolbar", &["details", "split", "popout", "side"], &[]),
    (
        "sidebar",
        &["search", "projects", "usage", "extensions", "tools"],
        &["projects", "tools"],
    ),
    (
        "tools",
        &[
            "settings",
            "pulls",
            "issues",
            "usage",
            "notices",
            "computers",
            "extensions",
        ],
        &["settings"],
    ),
    (
        "composer",
        &[
            "attach",
            "prompts",
            "actions",
            "access",
            "history",
            "extensions",
        ],
        &["access"],
    ),
    ("model_tools", &["model", "fallback", "voice"], &["model"]),
    (
        "tabs",
        &["changes", "activity", "tokens", "experiments"],
        &["changes"],
    ),
    ("tasks", &["checklist", "checkout"], &["checklist"]),
];

const SIZES: &[(&str, u16, u16, u16)] = &[
    ("message_gap", 16, 0, 48),
    ("chat_padding", 18, 4, 48),
    ("reading_width", 736, 480, 1800),
    ("composer_gap", 8, 0, 20),
    ("composer_corner", 16, 0, 32),
    ("toolbar_gap", 4, 0, 12),
    ("sidebar_padding", 12, 4, 24),
    ("sidebar_gap", 5, 0, 16),
    ("tool_gap", 4, 0, 12),
    ("task_gap", 8, 0, 24),
    ("activity_indent", 16, 0, 64),
    ("activity_gap", 2, 0, 16),
    ("usage_height", 25, 20, 44),
    ("segment_gap", 3, 0, 8),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    fields: Map<String, Value>,
    pub look: Look,
}

fn invalid(why: impl Into<String>) -> Error {
    Error::Invalid(why.into())
}

fn area(name: &str, value: &Value, keys: &[&str], required: &[&str]) -> Result<()> {
    let list = value
        .as_array()
        .ok_or_else(|| invalid(format!("{name} needs a list of controls")))?;
    let mut seen = BTreeSet::new();
    for item in list.iter().take(keys.len().saturating_add(1)) {
        let key = item.as_str().unwrap_or_default();
        check(
            keys.contains(&key),
            &format!("Unknown control in {name}. Choose from {}", keys.join(", ")),
        )?;
        check(
            seen.insert(key),
            &format!("Duplicate control {key} in {name}"),
        )?;
    }
    for key in required {
        check(seen.contains(key), &format!("Keep {key} in {name}"))?;
    }
    Ok(())
}

fn look_field(look: &mut Look, name: &str, value: &Value) -> Result<()> {
    let raw = value
        .as_str()
        .ok_or_else(|| invalid(format!("{name} needs text")))?;
    if name == "placeholder" {
        check(
            raw.len() <= 240 && !raw.chars().any(char::is_control),
            "Invalid placeholder",
        )?;
        look.placeholder = Some(raw.into());
    } else if let Some(color) = name.strip_prefix("color.") {
        check(COLORS.contains(&color), "Unknown color")?;
        look.colors.insert(color.into(), raw.into());
        check(
            raw.len() == 7 && look.color(color).is_some(),
            "Use #rrggbb for colors",
        )?;
    } else {
        return Err(invalid(format!("Unknown live UI field {name}")));
    }
    Ok(())
}

impl Layout {
    /// Validate a complete set of layout overrides, including control dependencies.
    /// # Errors
    /// Returns the first unsupported field, control or value.
    pub fn parse(mut fields: Map<String, Value>) -> Result<Self> {
        // Keep custom layouts saved with the former benchmark button usable.
        if let Some(Value::Array(tools)) = fields.get_mut("model_tools") {
            tools.retain(|tool| tool != "scores");
        }
        let mut look = Look::default();
        for (key, value) in &fields {
            if let Some((_, keys, required)) = AREAS.iter().find(|a| a.0 == key) {
                area(key, value, keys, required)?;
            } else if let Some((_, _, lo, hi)) = SIZES.iter().find(|s| s.0 == key) {
                let n = value.as_u64().and_then(|n| u16::try_from(n).ok());
                check(
                    n.is_some_and(|n| (*lo..=*hi).contains(&n)),
                    &format!("{key} needs an integer from {lo} to {hi}"),
                )?;
            } else {
                look_field(&mut look, key, value)?;
            }
        }
        Ok(Self { fields, look })
    }

    /// Missing keys use the current build's defaults, even across updates.
    #[must_use]
    pub fn order(&self, name: &str) -> Vec<&str> {
        if let Some(list) = self.fields.get(name).and_then(Value::as_array) {
            return list.iter().filter_map(Value::as_str).collect();
        }
        AREAS
            .iter()
            .find(|a| a.0 == name)
            .map_or_else(Vec::new, |a| a.1.to_vec())
    }

    #[must_use]
    pub fn size(&self, name: &str) -> f32 {
        let default = SIZES.iter().find(|s| s.0 == name).map_or(0, |s| s.1);
        let n = self
            .fields
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok());
        f32::from(n.unwrap_or(default))
    }

    fn revision(&self) -> String {
        blake3::hash(Value::Object(self.fields.clone()).to_string().as_bytes())
            .to_hex()
            .to_string()
    }

    fn read(path: &Path) -> Result<Self> {
        check(path.metadata()?.is_file(), "Expected a regular layout file")?;
        let file = File::open(path)?;
        let mut bytes = Vec::new();
        file.take(LIMIT.saturating_add(1)).read_to_end(&mut bytes)?;
        check(
            u64::try_from(bytes.len()).is_ok_and(|n| n <= LIMIT),
            "Layout exceeds 16 KiB",
        )?;
        Self::parse(serde_json::from_slice(&bytes)?)
    }

    fn write(&self, dir: &Path, name: &str) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.fields)?;
        check(
            u64::try_from(bytes.len()).is_ok_and(|n| n <= LIMIT),
            "Layout exceeds 16 KiB",
        )?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(name)).map_err(|e| e.error)?;
        Ok(())
    }

    fn merged(&self, patch: &Value) -> Result<Self> {
        let changes = patch
            .as_object()
            .ok_or_else(|| invalid("Use a layout object, null or undo"))?;
        let mut fields = self.fields.clone();
        for (name, value) in changes {
            if name == "if_revision" {
                check(
                    value.as_str() == Some(&self.revision()),
                    "Layout changed. Read live_ui again",
                )?;
            } else if value.is_null() {
                let valid = AREAS.iter().any(|a| a.0 == name)
                    || SIZES.iter().any(|s| s.0 == name)
                    || name == "placeholder"
                    || name
                        .strip_prefix("color.")
                        .is_some_and(|k| COLORS.contains(&k));
                check(valid, "Unknown live UI field")?;
                fields.remove(name);
            } else {
                fields.insert(name.clone(), value.clone());
            }
        }
        Self::parse(fields)
    }
}

impl Store {
    /// Read one complete layout. A missing file means stock controls.
    /// # Errors
    /// Rejects invalid settings so a window can retain its last good layout.
    pub fn live_ui(&self) -> Result<Layout> {
        match Layout::read(&self.directory().join(FILE)) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(Layout::default()),
            result => result,
        }
    }

    pub(crate) fn describe_ui(&self) -> Value {
        let areas: Map<_, _> = AREAS
            .iter()
            .map(|(k, keys, required)| {
                ((*k).to_owned(), json!({"default":keys,"required":required}))
            })
            .collect();
        let sizes: Map<_, _> = SIZES
            .iter()
            .map(|(k, default, min, max)| {
                (
                    (*k).to_owned(),
                    json!({"default":default,"min":min,"max":max}),
                )
            })
            .collect();
        let (revision, value, error) = match self.live_ui() {
            Ok(current) => (Some(current.revision()), Some(current.fields), None),
            Err(e) => (None, None, Some(e.to_string())),
        };
        json!({"name":"live_ui", "areas":areas, "sizes":sizes, "revision":revision,
            "value":value, "error":error, "colors":COLORS,
            "about":"Patch fields by name. Lists set order and visibility. Use color.accent and other color names with #rrggbb, or placeholder with text. Null resets a field or the whole layout. Use undo for the previous layout. Supply if_revision to guard a patch."})
    }

    pub(crate) fn change_ui(&self, patch: &Value) -> Result<Value> {
        let dir = self.directory();
        let lock = File::options()
            .create(true)
            .append(true)
            .open(dir.join("live-ui.lock"))?;
        lock.try_lock()
            .map_err(|_| invalid("Layout is being saved. Try again"))?;
        let undo = patch.as_str() == Some("undo");
        let old = self.live_ui();
        let new = if undo {
            Layout::read(&dir.join(PREVIOUS))?
        } else if patch.is_null() {
            Layout::default()
        } else {
            old.as_ref()
                .map_err(|e| invalid(e.to_string()))?
                .merged(patch)?
        };
        if old.as_ref().ok() != Some(&new) {
            if let Ok(previous) = &old {
                previous.write(dir, PREVIOUS)?;
            }
            new.write(dir, FILE)?;
        }
        Ok(json!({"name":"live_ui","before":old.ok().map(|v| v.fields),
                  "now":new.fields,"revision":new.revision()}))
    }
}

#[test]
fn legacy_score_buttons_do_not_reset_custom_model_tools() -> anyhow::Result<()> {
    let layout = Layout::parse(Map::from_iter([(
        "model_tools".into(),
        json!(["voice", "scores", "model"]),
    )]))?;
    assert_eq!(layout.order("model_tools"), ["voice", "model"]);
    assert!(!Layout::default().order("model_tools").contains(&"scores"));
    Ok(())
}
