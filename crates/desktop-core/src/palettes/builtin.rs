//! The built-in chart palettes, embedded from `packages/ui/src/chart/palettes.json` ([ADR 0099]
//! § 3). The page imports the same file, so both sides always have the same palettes and ids.
//!
//! The file is part of the build, not input: [`BUILTINS`] may panic on a bad one, and the test
//! `the_embedded_palettes_parse` finds that before a release does.
//!
//! [ADR 0099]: ../../../docs/decisions/0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md

use std::sync::LazyLock;

use serde::Deserialize;
use uuid::Uuid;

use super::checked_colors;
use crate::ids::ChartPaletteId;
use crate::themes::checked_name;

const PALETTES_JSON: &str = include_str!("../../../../packages/ui/src/chart/palettes.json");

/// The version of the file that this build reads.
const VERSION: u64 = 1;

#[derive(Debug, Deserialize)]
struct PaletteFile {
    version: u64,
    /// The id of the default palette.
    default: Uuid,
    palettes: Vec<RawPalette>,
}

#[derive(Debug, Deserialize)]
struct RawPalette {
    id: Uuid,
    name: String,
    colors: Vec<String>,
}

/// One built-in palette.
#[derive(Debug)]
pub(super) struct Builtin {
    pub(super) id: ChartPaletteId,
    pub(super) name: String,
    pub(super) colors: Vec<String>,
}

/// The built-in palettes, in list order.
#[derive(Debug)]
pub(super) struct Builtins {
    pub(super) all: Vec<Builtin>,
    default: usize,
}

impl Builtins {
    fn parse(text: &str) -> Result<Self, String> {
        let file: PaletteFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if file.version != VERSION {
            return Err(format!(
                "palettes.json has version {}, not {VERSION}",
                file.version
            ));
        }
        let mut all: Vec<Builtin> = Vec::with_capacity(file.palettes.len());
        for raw in file.palettes {
            let id = ChartPaletteId::from_uuid(raw.id);
            let name = checked_name(&raw.name).map_err(|e| e.to_string())?;
            let colors = checked_colors(&raw.colors).map_err(|e| e.to_string())?;
            if all.iter().any(|other| other.id == id || other.name == name) {
                return Err(format!("{name} has an id or a name that is taken"));
            }
            all.push(Builtin { id, name, colors });
        }
        let default = all
            .iter()
            .position(|builtin| builtin.id.as_uuid() == file.default)
            .ok_or("the default palette is not in the list")?;
        Ok(Self { all, default })
    }

    /// The palette that `NULL` stands for.
    pub(super) fn default(&self) -> &Builtin {
        &self.all[self.default]
    }

    /// The place of a built-in palette in the list, or `None` for a palette of the user.
    pub(super) fn position(&self, id: ChartPaletteId) -> Option<usize> {
        self.all.iter().position(|builtin| builtin.id == id)
    }
}

/// The built-in palettes. See the module documentation for why `expect` is safe here.
pub(super) static BUILTINS: LazyLock<Builtins> =
    LazyLock::new(|| Builtins::parse(PALETTES_JSON).expect("palettes.json is valid"));

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape only. The colors are the design's business, and `packages/ui` tests them.
    #[test]
    fn the_embedded_palettes_parse() {
        let builtins = Builtins::parse(PALETTES_JSON).expect("parse");
        let names: Vec<&str> = builtins.all.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Pastel", "Vivid"]);
        assert_eq!(builtins.default().name, "Pastel");
        for builtin in &builtins.all {
            assert_eq!(builtin.colors.len(), super::super::COLORS);
        }
    }

    #[test]
    fn malformed_palette_files_are_refused() {
        const ID: &str = "00000000-0000-4000-8000-00000000000";
        let colors = serde_json::to_string(&["#112233"; 10]).expect("JSON");
        let one = |id: u8, name: &str| {
            format!(r#"{{"id":"{ID}{id}","name":"{name}","colors":{colors}}}"#)
        };
        let file = |version: u8, default: u8, palettes: &[String]| {
            format!(
                r#"{{"version":{version},"default":"{ID}{default}","palettes":[{}]}}"#,
                palettes.join(",")
            )
        };
        assert!(Builtins::parse(&file(1, 2, &[one(1, "A"), one(2, "B")])).is_ok());
        for text in [
            String::new(),
            "[]".to_owned(),
            file(1, 1, &[]),
            file(2, 1, &[one(1, "A")]),
            file(1, 2, &[one(1, "A")]),
            file(1, 1, &[one(1, "A"), one(1, "B")]),
            file(1, 1, &[one(1, "A"), one(2, "A")]),
            file(1, 1, &[one(1, "")]),
            file(1, 1, &[one(1, "A").replace("#112233", "red")]),
            file(1, 1, &[one(1, "A").replacen(r##""#112233","##, "", 1)]),
        ] {
            assert!(Builtins::parse(&text).is_err(), "{text}");
        }
    }
}
