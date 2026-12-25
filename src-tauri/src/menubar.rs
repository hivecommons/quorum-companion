//! The menu-bar-only mode (#270, the owner's reopening of 2026-12-23): an opt-in setting, off by
//! default, that moves the companion into the macOS menu bar instead of the Dock. The consent
//! rules are the constraint the reopening named, and the mode keeps both promises there:
//!
//! - **The red "Betty is listening" indicator stays visible for the whole capture.** The
//!   menu-bar dot *is* the indicator: it turns the window indicator's own red (`ui/style.css`
//!   `--danger`) the moment a capture starts and stays red until it ends, window closed
//!   included — closing the window hides it rather than quitting, so the dot is the one signal
//!   left and it never goes away while Betty listens.
//! - **The consent prompt still appears and is answerable when a call starts.** A detected call
//!   opens the window with the prompt exactly as before; the mode changes where the app lives
//!   when no call is on, never the prompt.
//!
//! macOS only for now, the platform the direction named first. Windows and Linux stay on the
//! window model (the setting is hidden there): Windows' notification area can tuck an icon into
//! its hidden overflow and many Linux desktops — GNOME by default — have no tray at all, so
//! neither can promise the indicator stays visible, which is the promise the mode is built
//! around. Each follows in its own change if a report asks for it.
//!
//! Unlike start at login (autostart.rs), this is a plain preference: it is saved in
//! `settings.json` with the other Settings toggles, because it has no OS registration to be the
//! truth of the setting. The window model follows it at once on Save, and again at launch (in
//! `setup`, before the window or the Dock icon would show, so a menu-bar launch never flashes a
//! windowed app). Quitting moves from the window's close button to the dot's menu while the
//! mode is on.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::AppHandle;

/// Whether this build offers the mode. The window hides the setting where this is false, as it
/// does for start at login on Windows.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Whether Betty is listening to a call right now: the menu-bar dot is red while true. Kept
/// here so a tray created mid-capture — the mode turned on while Betty listens — starts red
/// instead of dropping the indicator for the rest of the capture.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// The dot's size in pixels. The menu bar draws it at the system's own height (the tray scales
/// taller images down); 44 is twice that, so a retina menu bar maps it pixel for pixel.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SIZE: u32 = 44;

/// The listening colour: the window's own "Betty is listening" indicator (ui/style.css
/// `--danger`, #c62828), so the two surfaces carry one signal, not two shades of red.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const LISTENING_RGB: [u8; 3] = [0xC6, 0x28, 0x28];
/// The idle colour: the companion's accent gold (ui/style.css `--accent`, #c98a00) — present,
/// and by never being red it cannot read as listening.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const IDLE_RGB: [u8; 3] = [0xC9, 0x8A, 0x00];

/// What the dot says on hover: the app's name, and — while Betty listens — the state the colour
/// already carries, for anyone the colour alone does not reach.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn tooltip(listening: bool) -> &'static str {
    if listening {
        "Quorum Companion: Betty is listening"
    } else {
        "Quorum Companion"
    }
}

/// The indicator dot as RGBA bytes: a filled circle of `rgb` on transparency, with a one-pixel
/// antialiased edge, `SIZE` square, row-major.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn dot_rgba(rgb: [u8; 3]) -> Vec<u8> {
    let center = (SIZE - 1) as f32 / 2.0;
    // The edge sits a fraction of a pixel inside the square's border, so the antialiased rim
    // lands mid-pixel rather than exactly between two rows, and the circle stays clear of the
    // corners.
    let radius = SIZE as f32 / 2.0 - 0.75;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let distance = (dx * dx + dy * dy).sqrt();
            let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (coverage * 255.0).round() as u8]);
        }
    }
    rgba
}

/// The dot as the tray takes it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn dot(rgb: [u8; 3]) -> tauri::image::Image<'static> {
    tauri::image::Image::new_owned(dot_rgba(rgb), SIZE, SIZE)
}

/// Turns the mode on or off: on, the app becomes a menu-bar app; off, it returns to the
/// ordinary windowed app. Errors reach the person who pressed Save (main.rs), because a mode
/// that did not take is theirs to see.
pub fn apply(app: &AppHandle, enabled: bool) -> Result<(), String> {
    platform::apply(app, enabled)
}

/// Whether the menu-bar dot exists right now, whatever the saved setting says. Only then may
/// closing the window hide it: the dot is what still shows a listening capture afterwards, and
/// the saved preference alone is not proof of it — the mode can fail to apply (the preference
/// is kept and retried at the next launch) and a settings file edited by hand can ask for the
/// mode on a platform that has none, where no tray ever exists.
pub fn active(app: &AppHandle) -> bool {
    platform::active(app)
}

/// Moves the menu-bar indicator to the capture's state: red and naming Betty while she
/// listens, gold and plain again once she stops. Called on every session start and stop, with
/// or without a tray; without one it only records the state, so the tray a later Save creates
/// starts in the state the capture left.
pub fn set_listening(app: &AppHandle, listening: bool) {
    LISTENING.store(listening, Ordering::SeqCst);
    platform::set_listening(app, listening);
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{dot, tooltip, IDLE_RGB, LISTENING, LISTENING_RGB};
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
    use tauri::{ActivationPolicy, AppHandle};

    /// The tray's id: the one tray the mode has, found again by Save presses and session stops.
    const TRAY_ID: &str = "quorum-companion";

    fn listening() -> bool {
        LISTENING.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn apply(app: &AppHandle, enabled: bool) -> Result<(), String> {
        if enabled {
            // The tray is added before the Dock icon is taken away: if the icon cannot be
            // created the app stays an ordinary windowed app — reachable, with the error in
            // the window — rather than an accessory app with no way in.
            create(app)?;
            app.set_activation_policy(ActivationPolicy::Accessory)
                .map_err(|e| format!("cannot hide the Dock icon: {e}"))
        } else {
            // The Dock icon comes back before the tray goes, for the same reason the on path
            // adds the tray first: a failure leaves the app reachable both ways, never neither.
            app.set_activation_policy(ActivationPolicy::Regular)
                .map_err(|e| format!("cannot show the Dock icon: {e}"))?;
            drop(app.remove_tray_by_id(TRAY_ID));
            Ok(())
        }
    }

    /// The dot this build can have: on macOS, the one tray the mode creates; anywhere else,
    /// none, so nothing may hide the window on the saved setting's say-so.
    pub fn active(app: &AppHandle) -> bool {
        app.tray_by_id(TRAY_ID).is_some()
    }

    pub fn set_listening(app: &AppHandle, listening: bool) {
        let Some(tray) = app.tray_by_id(TRAY_ID) else {
            return;
        };
        let rgb = if listening { LISTENING_RGB } else { IDLE_RGB };
        let _ = tray.set_icon(Some(dot(rgb)));
        let _ = tray.set_tooltip(Some(tooltip(listening)));
    }

    /// The menu-bar dot and its menu. An existing tray is refreshed rather than duplicated —
    /// Save can be pressed with the mode already on — keeping the indicator's state.
    fn create(app: &AppHandle) -> Result<(), String> {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let rgb = if listening() { LISTENING_RGB } else { IDLE_RGB };
            let _ = tray.set_icon(Some(dot(rgb)));
            let _ = tray.set_tooltip(Some(tooltip(listening())));
            return Ok(());
        }
        let open = MenuItem::with_id(app, "open", "Open Quorum Companion", true, None::<&str>)
            .map_err(|e| format!("cannot build the menu-bar menu: {e}"))?;
        let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)
            .map_err(|e| format!("cannot build the menu-bar menu: {e}"))?;
        let menu = Menu::with_items(app, &[&open, &quit])
            .map_err(|e| format!("cannot build the menu-bar menu: {e}"))?;
        // A left click opens the window — the "until opened" of the mode, the same act the
        // Dock icon, a second launch and a detected call perform; the menu stays on the right
        // click, where a menu-bar app's menu lives.
        let click = app.clone();
        let tray = TrayIconBuilder::with_id(TRAY_ID)
            .icon(dot(IDLE_RGB))
            .tooltip(tooltip(false))
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, event| match event.id.as_ref() {
                "open" => crate::show_main(app),
                "quit" => app.exit(0),
                _ => {}
            })
            .on_tray_icon_event(move |_tray, event| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    ..
                } = event
                {
                    crate::show_main(&click);
                }
            })
            .build(app)
            .map_err(|e| format!("cannot add the menu-bar icon: {e}"))?;
        // The mode can be turned on mid-capture: the tray must not start gold while Betty is
        // listening, or the indicator would be missing until the capture ends.
        if listening() {
            let _ = tray.set_icon(Some(dot(LISTENING_RGB)));
            let _ = tray.set_tooltip(Some(tooltip(true)));
        }
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::AppHandle;

    // Windows and Linux stay on the window model (see the module docs): nothing to apply, and
    // a hand-edited settings file that says otherwise changes nothing.
    pub fn apply(_app: &AppHandle, _enabled: bool) -> Result<(), String> {
        Ok(())
    }

    /// No dot can exist here, so the mode is never active — a hand-edited setting included
    /// (this is what makes the module comment's "changes nothing" true for the close button
    /// too, not just for the window model at launch).
    pub fn active(_app: &AppHandle) -> bool {
        false
    }

    pub fn set_listening(_app: &AppHandle, _listening: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixel at (x, y) as (r, g, b, a).
    fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * SIZE + x) * 4) as usize;
        rgba[at..at + 4].try_into().unwrap()
    }

    /// The close handler needs a running app, so this reads the source (#458): the window may
    /// hide on close only when the dot exists — `menubar::active` — never on the saved setting
    /// alone. The setting stays on when the mode failed to apply (the preference is kept for
    /// the next launch) and a hand-edited settings file can ask for the mode on a platform that
    /// has none; in both cases a hidden window would leave a listening capture with no
    /// indicator at all, so the close button must keep quitting the app instead.
    #[test]
    fn closing_the_window_hides_it_only_when_the_dot_exists() {
        let source = include_str!("main.rs");
        let handler = source.split(".on_window_event(").nth(1).unwrap();
        let handler = handler.split(".invoke_handler(").next().unwrap();
        assert!(
            handler.contains("menubar::active(window.app_handle())"),
            "the close handler must ask the dot, not the saved setting"
        );
        assert!(
            !handler.contains("menu_bar_only") && !handler.contains("settings::load"),
            "the close handler must not read the saved setting"
        );
    }

    #[test]
    fn the_listening_dot_is_the_window_indicators_red() {
        // The consent promise follows the app into the menu bar: while Betty listens, the dot
        // is the same red as the window's indicator (ui/style.css --danger, #c62828) — one
        // signal on both surfaces, not two shades of red — opaque where the eye lands and
        // transparent at the corners, the size the tray scales to the menu bar.
        let rgba = dot_rgba(LISTENING_RGB);
        let mid = SIZE / 2;
        assert_eq!(pixel(&rgba, mid, mid), [0xC6, 0x28, 0x28, 0xFF]);
        assert_eq!(pixel(&rgba, 0, 0)[3], 0);
        assert_eq!(pixel(&rgba, SIZE - 1, SIZE - 1)[3], 0);
        assert_eq!(rgba.len(), (SIZE * SIZE * 4) as usize);
    }

    #[test]
    fn the_idle_dot_is_the_accent_gold_and_never_red() {
        // Idle is present without ever reading as listening: the accent gold (--accent,
        // #c98a00), a different colour from the listening red on every channel.
        let rgba = dot_rgba(IDLE_RGB);
        let mid = SIZE / 2;
        assert_eq!(pixel(&rgba, mid, mid), [0xC9, 0x8A, 0x00, 0xFF]);
        assert_ne!(IDLE_RGB, LISTENING_RGB);
        assert_ne!(
            pixel(&rgba, mid, mid),
            pixel(&dot_rgba(LISTENING_RGB), mid, mid)
        );
    }

    #[test]
    fn the_dot_is_round_with_a_smooth_edge() {
        // The top edge pixel is part-way covered and the one below it is solid, so the circle
        // the menu bar scales down stays round rather than stepped.
        let rgba = dot_rgba(IDLE_RGB);
        let mid = SIZE / 2;
        let top = pixel(&rgba, mid, 0)[3];
        assert!(top < 0xFF, "the top edge pixel is not fully covered");
        assert!(top > 0x00, "the top edge pixel is not fully empty");
        assert_eq!(pixel(&rgba, mid, 1)[3], 0xFF, "one pixel in is solid");
    }

    #[test]
    fn the_tooltip_names_the_state_only_while_listening() {
        // Hovering the dot says what the colour carries, and says nothing extra when idle.
        assert_eq!(tooltip(false), "Quorum Companion");
        assert_eq!(tooltip(true), "Quorum Companion: Betty is listening");
    }
}
