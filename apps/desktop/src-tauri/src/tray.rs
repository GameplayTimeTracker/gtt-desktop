//! The tray icon (ADR 0001: the app keeps running in the tray, so tracking continues).
//!
//! Menu: "Show Gameplay Time Tracker", one disabled "Playing: <name>" line per running game, the
//! checkable "Private session" item while the cloud account is `active` and its server has the
//! social core (ADR 0089 § 3, ADR 0090 § The tray), and "Quit". The menu is rebuilt from the
//! database on each session, games, `cloud-sync-changed` or `privacy-changed` event, by the event
//! forwarder (see `events`), so it never drifts from what is stored.
//!
//! A click on "Private session" calls the core's toggle with the opposite of the check mark that
//! the menu was built with, on a task of its own, and rebuilds the menu afterwards: a failed call
//! shows the stored state again, and its error code is logged.
//!
//! **One refresh at a time.** Refreshes are serialized by an async mutex, and the check mark that a
//! click reads (`PRIVATE_SHOWN`) is stored in the same locked step as the `set_menu` that applies
//! it, only when it was applied. So two concurrent refreshes cannot leave the menu showing one
//! state and the flag holding another. The click reads this flag, not the clicked
//! `CheckMenuItem`'s `is_checked()`: muda flips the mark itself on a click, and whether the event
//! arrives before or after the flip depends on the platform; the item would also have to be kept
//! from the menu that was built. The flag is exactly what was shown.
//!
//! A left click shows the window where the platform reports tray clicks (Windows). Linux
//! AppIndicator reports no clicks and always opens the menu, which then has to do everything.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Mutex;

use desktop_core::Core;
use desktop_core::cloud::PrivacyState;
use desktop_core::error::CoreResult;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::{lifecycle, window};

const TRAY_ID: &str = "main";
const MENU_SHOW: &str = "show";
const MENU_QUIT: &str = "quit";
const MENU_PRIVATE: &str = "private_session";

/// The check mark of "Private session" in the menu now. Muda flips a check item's mark itself on
/// a click, so the click reads this instead. Written only by a refresh, under [`REFRESH`],
/// together with the `set_menu` that shows it.
static PRIVATE_SHOWN: AtomicBool = AtomicBool::new(false);

/// One refresh of the menu at a time.
static REFRESH: Mutex<()> = Mutex::const_new(());

/// Game names longer than this are cut in the menu.
const MAX_NAME_CHARS: usize = 48;

/// Creates the tray icon with the app icon and a menu without running games.
pub(crate) fn create(app: &AppHandle<Wry>) -> tauri::Result<()> {
    let (menu, _) = build_menu(app, &menu_model(&[], None))?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Gameplay Time Tracker")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_SHOW => window::show(app),
            MENU_QUIT => lifecycle::quit(app),
            MENU_PRIVATE => toggle_private_session(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// Rebuilds the menu from the running sessions and the privacy state, one refresh at a time.
/// Does nothing once the app is quitting: the database is closing then.
pub(crate) async fn refresh(app: &AppHandle<Wry>) {
    let _one_at_a_time = REFRESH.lock().await;
    if !lifecycle::is_running(app) {
        return;
    }
    let Some(core) = app.try_state::<Core>() else {
        return;
    };
    let playing = match playing(&core).await {
        Ok(playing) => playing,
        Err(error) => {
            tracing::warn!(code = %error.code(), %error, "cannot read the running games for the tray");
            return;
        }
    };
    let privacy = match core.cloud().privacy().await {
        Ok(privacy) => Some(privacy),
        Err(error) => {
            tracing::warn!(code = %error.code(), "cannot read the privacy state for the tray");
            None
        }
    };
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let entries = menu_model(&playing, privacy);
    let result = build_menu(app, &entries)
        .and_then(|(menu, private_shown)| tray.set_menu(Some(menu)).map(|()| private_shown));
    match result {
        // The flag follows the menu that is shown, in the same locked step.
        Ok(private_shown) => PRIVATE_SHOWN.store(private_shown, Ordering::Relaxed),
        Err(error) => tracing::warn!(%error, "cannot update the tray menu"),
    }
}

/// The names of the games with a running session, in session start order.
async fn playing(core: &Core) -> CoreResult<Vec<String>> {
    let sessions = core.sessions().active().await?;
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let names: HashMap<_, _> = core
        .games()
        .list()
        .await?
        .into_iter()
        .map(|game| (game.id, game.name))
        .collect();
    // A deleted game's session is ending right now; leave it out.
    Ok(sessions
        .iter()
        .filter_map(|session| names.get(&session.game_id).cloned())
        .collect())
}

/// The private session toggle: the opposite of the check mark shown, on a task of its own, then
/// the menu again from the stored state.
fn toggle_private_session(app: &AppHandle<Wry>) {
    let on = !PRIVATE_SHOWN.load(Ordering::Relaxed);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(core) = app.try_state::<Core>() {
            match core.cloud().set_private_session(on).await {
                Ok(state) => {
                    tracing::info!(
                        on,
                        pending = state.pending,
                        "the private session changed from the tray"
                    );
                }
                Err(error) => {
                    tracing::warn!(code = %error.code(), on, "the private session did not change");
                }
            }
        }
        refresh(&app).await;
    });
}

/// One entry of the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Show,
    Separator,
    /// A disabled line with this text.
    Playing(String),
    PrivateSession {
        checked: bool,
    },
    Quit,
}

/// The menu's entries: Show, the running games, "Private session" while the toggle is available
/// (`privacy` is `None` when it cannot be read), and Quit.
fn menu_model(playing: &[String], privacy: Option<PrivacyState>) -> Vec<Entry> {
    let mut entries = vec![Entry::Show];
    if !playing.is_empty() {
        entries.push(Entry::Separator);
        entries.extend(
            playing
                .iter()
                .map(|name| Entry::Playing(format!("Playing: {}", menu_text(name)))),
        );
    }
    entries.push(Entry::Separator);
    if let Some(privacy) = privacy.filter(|privacy| privacy.available) {
        entries.push(Entry::PrivateSession {
            checked: privacy.private_session_on,
        });
    }
    entries.push(Entry::Quit);
    entries
}

/// The menu of `entries`, and the check mark of "Private session" in it (`false` without it).
fn build_menu(app: &AppHandle<Wry>, entries: &[Entry]) -> tauri::Result<(Menu<Wry>, bool)> {
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::with_capacity(entries.len());
    let mut private_shown = false;
    for entry in entries {
        let item: Box<dyn IsMenuItem<Wry>> = match entry {
            Entry::Show => Box::new(MenuItem::with_id(
                app,
                MENU_SHOW,
                "Show Gameplay Time Tracker",
                true,
                None::<&str>,
            )?),
            Entry::Separator => Box::new(PredefinedMenuItem::separator(app)?),
            Entry::Playing(text) => Box::new(MenuItem::new(app, text, false, None::<&str>)?),
            Entry::PrivateSession { checked } => {
                private_shown = *checked;
                Box::new(CheckMenuItem::with_id(
                    app,
                    MENU_PRIVATE,
                    "Private session",
                    true,
                    *checked,
                    None::<&str>,
                )?)
            }
            Entry::Quit => Box::new(MenuItem::with_id(
                app,
                MENU_QUIT,
                "Quit",
                true,
                None::<&str>,
            )?),
        };
        items.push(item);
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(AsRef::as_ref).collect();
    let menu = Menu::with_items(app, &refs)?;
    Ok((menu, private_shown))
}

/// A game name as menu text: cut to [`MAX_NAME_CHARS`], with `&` escaped. Menus treat `&` as the
/// mark of a keyboard mnemonic (muda converts it to GTK's `_` on Linux), so "Tom & Jerry" would
/// otherwise lose its `&`.
fn menu_text(name: &str) -> String {
    let mut text: String = name.chars().take(MAX_NAME_CHARS).collect();
    if name.chars().nth(MAX_NAME_CHARS).is_some() {
        text.push('…');
    }
    text.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_shows_private_session_above_quit_only_while_available() {
        let playing = vec!["Tom & Jerry".to_owned()];
        assert_eq!(
            menu_model(&playing, None),
            vec![
                Entry::Show,
                Entry::Separator,
                Entry::Playing("Playing: Tom && Jerry".to_owned()),
                Entry::Separator,
                Entry::Quit,
            ]
        );
        let unavailable = PrivacyState {
            private_session_on: true,
            ..PrivacyState::default()
        };
        assert_eq!(
            menu_model(&[], Some(unavailable)),
            vec![Entry::Show, Entry::Separator, Entry::Quit]
        );
        for checked in [false, true] {
            let state = PrivacyState {
                available: true,
                private_session_on: checked,
                ..PrivacyState::default()
            };
            assert_eq!(
                menu_model(&[], Some(state)),
                vec![
                    Entry::Show,
                    Entry::Separator,
                    Entry::PrivateSession { checked },
                    Entry::Quit,
                ]
            );
        }
    }

    #[test]
    fn menu_text_escapes_mnemonics_and_cuts_long_names() {
        assert_eq!(menu_text("Tom & Jerry"), "Tom && Jerry");
        assert_eq!(menu_text("snake_case"), "snake_case");
        let long = "x".repeat(MAX_NAME_CHARS + 10);
        let text = menu_text(&long);
        assert_eq!(text.chars().count(), MAX_NAME_CHARS + 1);
        assert!(text.ends_with('…'));
        assert_eq!(
            menu_text(&"y".repeat(MAX_NAME_CHARS)),
            "y".repeat(MAX_NAME_CHARS)
        );
    }
}
