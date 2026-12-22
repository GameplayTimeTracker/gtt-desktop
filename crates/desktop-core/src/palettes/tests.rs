//! Tests of the palettes service on real in-memory SQLite. None of them names a built-in color:
//! the colors are the design's business (`packages/ui`), and only the shape is the core's.

use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::TryRecvError;

use super::*;
use crate::Core;
use crate::events::CoreEvent;

async fn core() -> Core {
    Core::open_temporary().await.expect("open core")
}

/// Ten colors that differ from every built-in palette.
fn colors(last: &str) -> Vec<String> {
    let mut colors: Vec<String> = (0..9).map(|n| format!("#00000{n}")).collect();
    colors.push(last.to_owned());
    colors
}

fn pastel() -> ChartPaletteId {
    BUILTINS.default().id
}

fn vivid() -> ChartPaletteId {
    BUILTINS.all[1].id
}

fn rename(name: &str) -> PalettePatch {
    PalettePatch {
        name: Some(name.to_owned()),
        colors: None,
    }
}

fn recolor(colors: Vec<String>) -> PalettePatch {
    PalettePatch {
        name: None,
        colors: Some(colors),
    }
}

/// The `active_id` of every `palettes-changed` received so far.
fn palette_events(rx: &mut Receiver<CoreEvent>) -> Vec<ChartPaletteId> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(CoreEvent::PalettesChanged(changed)) => out.push(changed.active_id),
            Ok(_) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return out,
            Err(TryRecvError::Lagged(_)) => panic!("lagged"),
        }
    }
}

async fn names(core: &Core) -> Vec<String> {
    let list = core.palettes().list().await.expect("list");
    list.into_iter().map(|p| p.name).collect()
}

async fn set_updated_at(core: &Core, id: ChartPaletteId, at: Timestamp) {
    sqlx::query("UPDATE chart_palette SET updated_at = ?2 WHERE id = ?1")
        .bind(id)
        .bind(at)
        .execute(core.pool())
        .await
        .expect("set updated_at");
}

#[track_caller]
fn assert_invalid(error: &CoreError, wanted: &str) {
    assert!(
        matches!(error, CoreError::Validation { field: Some(field), .. } if field == wanted),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_new_install_has_the_two_built_in_palettes_and_uses_the_default() {
    let core = core().await;
    let list = core.palettes().list().await.expect("list");
    assert_eq!(names(&core).await, ["Pastel", "Vivid"]);
    for (palette, builtin) in list.iter().zip(&BUILTINS.all) {
        assert!(palette.is_builtin);
        assert_eq!(palette.id, builtin.id);
        assert_eq!(palette.colors, builtin.colors);
        assert_eq!(palette.colors.len(), COLORS);
    }
    let active = core.palettes().active().await.expect("active");
    assert_eq!(active.selected_id, None);
    assert_eq!(active.palette, list[0]);
}

#[tokio::test]
async fn built_in_palettes_are_read_only() {
    let core = core().await;
    let mut events = core.events().subscribe();
    for id in [pastel(), vivid()] {
        let error = core
            .palettes()
            .update(id, rename("Mine"))
            .await
            .expect_err("update");
        assert_eq!(error.code(), "palette.read_only");
        let error = core.palettes().delete(id).await.expect_err("delete");
        assert_eq!(error.code(), "palette.read_only");
    }
    assert_eq!(names(&core).await, ["Pastel", "Vivid"]);
    assert_eq!(palette_events(&mut events), []);
}

#[tokio::test]
async fn a_duplicate_is_an_own_palette_with_a_free_name() {
    let core = core().await;
    let mut events = core.events().subscribe();
    let palettes = core.palettes();
    let before = db::now();
    let first = palettes.duplicate(vivid(), None).await.expect("first");
    assert_eq!(first.name, "Vivid (copy)");
    assert!(!first.is_builtin);
    assert_eq!(first.colors, BUILTINS.all[1].colors);
    assert!(first.created_at >= before);
    assert_eq!(first.updated_at, first.created_at);
    let second = palettes.duplicate(vivid(), None).await.expect("second");
    assert_eq!(second.name, "Vivid (copy) (2)");
    let named = palettes
        .duplicate(first.id, Some("  Autumn "))
        .await
        .expect("named");
    assert_eq!(named.name, "Autumn");

    // The built-in ones first, then by name.
    assert_eq!(
        names(&core).await,
        [
            "Pastel",
            "Vivid",
            "Autumn",
            "Vivid (copy)",
            "Vivid (copy) (2)"
        ]
    );
    let stored = palettes.list().await.expect("list");
    assert_eq!(stored[2], named, "the answer is what is stored");
    assert_eq!(palette_events(&mut events), [pastel(); 3]);

    let error = palettes
        .duplicate(ChartPaletteId::generate(), None)
        .await
        .expect_err("unknown");
    assert_eq!(error.code(), "palette.not_found");
}

#[tokio::test]
async fn names_are_checked_and_unique_without_regard_to_case() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes
        .duplicate(pastel(), Some("Émile"))
        .await
        .expect("mine");
    for taken in ["pastel", "VIVID", "éMILE"] {
        let error = palettes
            .duplicate(vivid(), Some(taken))
            .await
            .expect_err("taken");
        assert_eq!(error.code(), "palette.conflict", "{taken}");
    }
    let long = "x".repeat(101);
    for bad in ["", "   ", "a\nb", "a\u{202E}b", "a\u{2028}b", long.as_str()] {
        let error = palettes
            .duplicate(pastel(), Some(bad))
            .await
            .expect_err("duplicate");
        assert_invalid(&error, "name");
        let error = palettes
            .update(mine.id, rename(bad))
            .await
            .expect_err("update");
        assert_invalid(&error, "name");
    }
    // Its own name in another case is no conflict.
    let renamed = palettes
        .update(mine.id, rename("ÉMILE"))
        .await
        .expect("rename");
    assert_eq!(renamed.name, "ÉMILE");
}

#[tokio::test]
async fn colors_are_checked_and_stored_in_upper_case() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes.duplicate(pastel(), None).await.expect("mine");
    let updated = palettes
        .update(mine.id, recolor(colors("#abCdeF")))
        .await
        .expect("update");
    assert_eq!(updated.colors[9], "#ABCDEF");
    assert_eq!(updated.name, mine.name, "a field that is left out stays");

    let mut eleven = colors("#ABCDEF");
    eleven.push("#ABCDEF".to_owned());
    for bad in [
        Vec::new(),
        colors("#ABCDEF")[..9].to_vec(),
        eleven,
        colors(""),
        colors("#ABC"),
        colors("#ABCDEF00"),
        colors("ABCDEF0"),
        colors("#ABCDEG"),
        colors(" #ABCDE"),
        colors("#ABCDE;"),
        colors("#12345é"),
        colors("red"),
        colors("var(--x)"),
        colors("#ABCDEF;} body{display:none"),
    ] {
        let error = palettes
            .update(mine.id, recolor(bad))
            .await
            .expect_err("refused");
        assert_invalid(&error, "colors");
    }
    let stored = &palettes.list().await.expect("list")[2];
    assert_eq!(*stored, updated);
}

#[tokio::test]
async fn every_change_moves_updated_at_forward_and_no_change_leaves_it() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes.duplicate(pastel(), None).await.expect("mine");
    set_updated_at(&core, mine.id, 5).await;
    let mut events = core.events().subscribe();

    // The same name and colors again: no change, no event.
    let same = palettes
        .update(
            mine.id,
            PalettePatch {
                name: Some(mine.name.clone()),
                colors: Some(mine.colors.clone()),
            },
        )
        .await
        .expect("same");
    assert_eq!(same.updated_at, 5);
    palettes
        .update(mine.id, PalettePatch::default())
        .await
        .expect("nothing");
    assert_eq!(palette_events(&mut events), []);

    let before = db::now();
    let renamed = palettes
        .update(mine.id, rename("New name"))
        .await
        .expect("rename");
    assert!(renamed.updated_at >= before);
    assert_eq!(renamed.created_at, mine.created_at);
    // The clock moved back since the last change: the new time is still later.
    let future = db::now() + 3_600_000;
    set_updated_at(&core, mine.id, future).await;
    let recolored = palettes
        .update(mine.id, recolor(colors("#FFFFFF")))
        .await
        .expect("recolor");
    assert_eq!(recolored.updated_at, future + 1);
    assert_eq!(palette_events(&mut events), [pastel(); 2]);
}

#[tokio::test]
async fn picking_a_palette_and_going_back_to_the_default() {
    let core = core().await;
    let palettes = core.palettes();
    let mut events = core.events().subscribe();
    palettes.set_active(Some(vivid())).await.expect("pick");
    let active = palettes.active().await.expect("active");
    assert_eq!(active.selected_id, Some(vivid()));
    assert_eq!(active.palette.id, vivid());
    // Again: no change, no event.
    palettes.set_active(Some(vivid())).await.expect("again");
    palettes.set_active(None).await.expect("default");
    let active = palettes.active().await.expect("active");
    assert_eq!((active.selected_id, active.palette.id), (None, pastel()));
    assert_eq!(palette_events(&mut events), [vivid(), pastel()]);

    let error = palettes
        .set_active(Some(ChartPaletteId::generate()))
        .await
        .expect_err("unknown");
    assert_eq!(error.code(), "palette.not_found");
}

#[tokio::test]
async fn deleting_the_palette_in_use_goes_back_to_the_default() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes.duplicate(vivid(), None).await.expect("mine");
    palettes.set_active(Some(mine.id)).await.expect("pick");
    let mut events = core.events().subscribe();
    palettes.delete(mine.id).await.expect("delete");
    let active = palettes.active().await.expect("active");
    assert_eq!((active.selected_id, active.palette.id), (None, pastel()));
    assert_eq!(palette_events(&mut events), [pastel()]);
    assert_eq!(names(&core).await, ["Pastel", "Vivid"]);

    let error = palettes.delete(mine.id).await.expect_err("gone");
    assert_eq!(error.code(), "palette.not_found");
    let error = palettes
        .update(mine.id, rename("x"))
        .await
        .expect_err("gone");
    assert_eq!(error.code(), "palette.not_found");
}

#[tokio::test]
async fn a_user_has_at_most_200_own_palettes() {
    let core = core().await;
    let palettes = core.palettes();
    let mut last = pastel();
    for n in 0..MAX_CUSTOM_PALETTES {
        last = palettes
            .duplicate(pastel(), Some(&format!("P{n}")))
            .await
            .expect("below the cap")
            .id;
    }
    let error = palettes
        .duplicate(pastel(), None)
        .await
        .expect_err("over the cap");
    assert_eq!(error.code(), "validation.invalid");
    palettes.delete(last).await.expect("delete one");
    palettes
        .duplicate(pastel(), None)
        .await
        .expect("room again");
}

#[tokio::test]
async fn a_row_edited_by_hand_never_reaches_the_page_as_it_is() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes.duplicate(vivid(), None).await.expect("mine");
    palettes.set_active(Some(mine.id)).await.expect("pick");
    // Ten texts of the right total length, so the schema lets them pass.
    let mut bad = colors("#ABCDEF");
    bad[0] = "red;}a{".to_owned();
    sqlx::query("UPDATE chart_palette SET colors = ?2, name = ?3 WHERE id = ?1")
        .bind(mine.id)
        .bind(serde_json::to_string(&bad).expect("JSON"))
        .bind("a\u{202E}b")
        .execute(core.pool())
        .await
        .expect("edit by hand");

    let active = palettes.active().await.expect("active").palette;
    assert_eq!(active.id, mine.id);
    assert_eq!(active.name, UNREADABLE_NAME);
    assert_eq!(active.colors, BUILTINS.default().colors);
    assert_eq!(palettes.list().await.expect("list")[2], active);
    // A copy holds what the user sees, not what the row holds.
    let copy = palettes.duplicate(mine.id, None).await.expect("copy");
    assert_eq!(copy.name, "Palette (copy)");
    assert_eq!(copy.colors, BUILTINS.default().colors);
}

#[tokio::test]
async fn seeding_restores_the_built_in_palettes_and_keeps_the_own_ones() {
    let core = core().await;
    let palettes = core.palettes();
    let mine = palettes
        .duplicate(vivid(), Some("Mine"))
        .await
        .expect("mine");
    palettes.set_active(Some(mine.id)).await.expect("pick");
    // As an older version could have left it: other built-in colors, a built-in palette that is
    // gone, and an own palette with the name of a new built-in one.
    let old = ChartPaletteId::generate();
    let text = colors_text(&colors("#ABCDEF")).expect("JSON");
    for sql in [
        "UPDATE chart_palette SET colors = ?2 WHERE id = ?1",
        "UPDATE chart_palette SET name = 'was Vivid', colors = ?2 WHERE id = ?1",
    ] {
        let id = if sql.contains("was") {
            vivid()
        } else {
            pastel()
        };
        sqlx::query(sql)
            .bind(id)
            .bind(&text)
            .execute(core.pool())
            .await
            .expect("an older built-in palette");
    }
    sqlx::query(
        "INSERT INTO chart_palette
             (id, local_user_id, name, is_builtin, colors, created_at, updated_at)
         VALUES (?1, ?2, 'vivid', 1, ?3, 1, 1)",
    )
    .bind(old)
    .bind(core.local_user_id())
    .bind(&text)
    .execute(core.pool())
    .await
    .expect("an old built-in palette");

    seed_builtins(core.pool(), core.local_user_id())
        .await
        .expect("seed");
    let list = palettes.list().await.expect("list");
    let shown: Vec<_> = list
        .iter()
        .map(|p| (p.name.as_str(), p.is_builtin))
        .collect();
    assert_eq!(
        shown,
        [
            ("Pastel", true),
            ("Vivid", true),
            ("Mine", false),
            ("Vivid (custom)", false),
        ]
    );
    assert_eq!(list[0].colors, BUILTINS.default().colors);
    assert_eq!(list[1].colors, BUILTINS.all[1].colors);
    assert_eq!(list[3].id, old);
    assert_eq!(list[3].colors[9], "#ABCDEF");
    assert!(list[3].updated_at > 1);
    let active = palettes.active().await.expect("active");
    assert_eq!(active.selected_id, Some(mine.id), "the choice stays");

    // A second start writes nothing.
    seed_builtins(core.pool(), core.local_user_id())
        .await
        .expect("seed again");
    assert_eq!(palettes.list().await.expect("list"), list);
}
