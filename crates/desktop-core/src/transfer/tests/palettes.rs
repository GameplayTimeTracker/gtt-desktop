//! The user's own chart palettes in a file (ADR 0101 § 2): the rules of the themes.

use super::*;
use crate::ids::ChartPaletteId;
use crate::palettes::{ChartPalette, MAX_CUSTOM_PALETTES};

fn palette_id(n: u128) -> ChartPaletteId {
    ChartPaletteId::from_uuid(Uuid::from_u128(n))
}

/// The palettes of the user without the built-in ones, by name.
async fn own(core: &Core) -> Vec<ChartPalette> {
    let mut palettes = core.palettes().list().await.expect("palettes");
    palettes.retain(|p| !p.is_builtin);
    palettes
}

async fn builtin(core: &Core) -> ChartPalette {
    core.palettes().list().await.expect("palettes").remove(0)
}

fn palette_events(rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>) -> usize {
    drain(rx)
        .iter()
        .filter(|e| matches!(e, CoreEvent::PalettesChanged(_)))
        .count()
}

#[tokio::test]
async fn palettes_merge_by_id_and_get_a_number_for_a_taken_name() {
    let core = core().await;
    let default = builtin(&core).await;
    let mine = core
        .palettes()
        .duplicate(default.id, Some("Warm"))
        .await
        .expect("copy");
    let mut events = core.events().subscribe();

    let mut file = base();
    push(&mut file, "palettes", palette(10, "WARM", "#aabbcc"));
    push(&mut file, "palettes", palette(11, &default.name, "#010203"));
    let mut fake = palette(12, "Fake", "#010203");
    fake["id"] = json!(default.id);
    push(&mut file, "palettes", fake);
    let mut renamed = palette(13, "Cold", "#112233");
    renamed["id"] = json!(mine.id);
    push(&mut file, "palettes", renamed);

    let summary = imported(&core, &file, ImportMode::Merge).await;
    assert_eq!(
        summary.palettes,
        ImportCounts {
            new: 2,
            changed: 1,
            unchanged: 0,
            skipped: 1
        }
    );
    assert_eq!(
        summary.skipped,
        [SkippedEntry {
            kind: ImportKind::Palette,
            id: default.id.as_uuid(),
            reason: SkipReason::BuiltinPalette,
        }]
    );
    let after = own(&core).await;
    let names: Vec<_> = after.iter().map(|p| (p.name.clone(), p.id)).collect();
    assert_eq!(
        names,
        [
            ("Cold".to_owned(), mine.id),
            (format!("{} (2)", default.name), palette_id(11)),
            ("WARM (2)".to_owned(), palette_id(10)),
        ]
    );
    assert_eq!(after[2].colors, vec!["#AABBCC"; 10]);
    assert_eq!((after[2].created_at, after[2].updated_at), (1_000, 2_000));
    // Later than before, so that a palette sync takes the change.
    assert!(after[0].updated_at > mine.updated_at);
    assert_eq!(builtin(&core).await, default);
    assert_eq!(palette_events(&mut events), 1);

    // An export of this state changes nothing here.
    let before = snapshot(&core).await;
    let text: Value = serde_json::from_str(&export_text(&core).await).expect("json");
    let summary = imported(&core, &text, ImportMode::Merge).await;
    assert_eq!(summary.palettes.unchanged, 3);
    assert_eq!(snapshot(&core).await, before);
    assert_eq!(palette_events(&mut events), 0);
}

#[tokio::test]
async fn a_replace_deletes_the_palettes_and_keeps_the_choice_that_the_file_has() {
    for file_has_it in [false, true] {
        let core = core().await;
        let default = builtin(&core).await;
        for name in ["Mine", "Other"] {
            core.palettes()
                .duplicate(default.id, Some(name))
                .await
                .expect("copy");
        }
        let mine = own(&core).await.remove(0);
        core.palettes()
            .set_active(Some(mine.id))
            .await
            .expect("pick");
        let mut file = base();
        if file_has_it {
            // The name of a palette that goes is free.
            let mut entry = palette(1, "Other", "#0a0b0c");
            entry["id"] = json!(mine.id);
            push(&mut file, "palettes", entry);
        }
        let mut events = core.events().subscribe();
        let summary = imported(&core, &file, ImportMode::Replace).await;
        assert_eq!(summary.deleted.map(|d| d.palettes), Some(2));
        assert_eq!(palette_events(&mut events), 1);
        let active = core.palettes().active().await.expect("active");
        if file_has_it {
            assert_eq!(active.selected_id, Some(mine.id));
            assert_eq!(active.palette.name, "Other");
            assert_eq!(own(&core).await.len(), 1);
        } else {
            assert_eq!(active.selected_id, None);
            assert_eq!(active.palette, default);
            assert!(own(&core).await.is_empty());
        }
    }
}

#[test]
fn a_palette_gets_the_checks_of_the_editor() {
    let bad = |field: &str, value: Value| {
        let mut file = base();
        let mut entry = palette(1, "Warm", "#102030");
        entry[field] = value;
        push(&mut file, "palettes", entry);
        assert_eq!(field_of(&refused(&file)).as_deref(), Some(field));
    };
    bad("id", json!("x"));
    bad("name", json!(" "));
    bad("name", json!("a\u{202e}b"));
    bad("colors", json!(vec!["#102030"; 9]));
    bad("colors", json!(vec!["#102030"; 11]));
    bad("colors", json!(vec!["red"; 10]));
    bad("colors", json!(vec!["#10203g"; 10]));
    bad("colors", json!(vec!["url(x)"; 10]));
    bad("colors", json!(null));
    bad("created_at", json!(-1));
    bad("updated_at", json!(null));
    let mut file = base();
    push(&mut file, "palettes", palette(1, "A", "#102030"));
    push(&mut file, "palettes", palette(1, "B", "#102030"));
    assert_eq!(field_of(&refused(&file)).as_deref(), Some("id"));
}

#[tokio::test]
async fn the_file_and_the_palettes_here_share_the_limit() {
    let core = core().await;
    let max = u128::try_from(MAX_CUSTOM_PALETTES).expect("positive");
    let mut file = base();
    for n in 1..=max {
        push(
            &mut file,
            "palettes",
            palette(n, &format!("P{n}"), "#102030"),
        );
    }
    let summary = imported(&core, &file, ImportMode::Merge).await;
    assert_eq!(u128::from(summary.palettes.new), max);
    let mut one_more = base();
    push(&mut one_more, "palettes", palette(max + 1, "Q", "#102030"));
    let error = import(&core, &one_more, ImportMode::Merge)
        .await
        .expect_err("over the limit");
    assert_eq!(error.code(), "transfer.invalid_file");
    assert!(error.to_string().contains("200"));
    imported(&core, &one_more, ImportMode::Replace).await;
    assert_eq!(own(&core).await.len(), 1);
}
