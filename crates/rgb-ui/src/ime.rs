//! Wayland IME workaround for every TextEdit in the window.
//!
//! egui 0.31 enables IME whenever a text field is focused. On KDE Wayland with
//! ibus (`ibus-ui-gtk3 --enable-wayland-im`), that activates text-input-v3 and
//! keystrokes never arrive as `Event::Text`. Paste still works because it does
//! not go through the IME. Clearing `PlatformOutput::ime` keeps IME off so
//! winit delivers ordinary keyboard events. Any leftover IME commit is turned
//! into text so a compositor that still sends commits is not dropped.

use eframe::egui::{Context, Event, ImeEvent};

pub fn wayland_session() -> bool {
    std::env::var("WAYLAND_DISPLAY")
        .map(|value| !value.is_empty())
        .unwrap_or(false)
        || std::env::var("XDG_SESSION_TYPE")
            .map(|value| value.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

/// Rewrite IME commits into plain text events.
///
/// If a matching `Event::Text` is already present, the commit is dropped so the
/// character is not inserted twice.
pub fn promote_ime_commits(events: &mut Vec<Event>) {
    let has_text = events.iter().any(|event| matches!(event, Event::Text(_)));
    let mut promoted = Vec::new();
    events.retain(|event| match event {
        Event::Ime(ImeEvent::Commit(text)) => {
            if !has_text && !text.is_empty() && text != "\n" && text != "\r" {
                promoted.push(Event::Text(text.clone()));
            }
            false
        }
        Event::Ime(_) => false,
        _ => true,
    });
    events.extend(promoted);
}

pub fn prepare_wayland_text_input(ctx: &Context) {
    if !wayland_session() {
        return;
    }
    ctx.input_mut(|input| promote_ime_commits(&mut input.events));
}

pub fn keep_ime_disabled_on_wayland(ctx: &Context) {
    if !wayland_session() {
        return;
    }
    // egui-winit enables IME when this is Some. Leave it unset on Wayland.
    ctx.output_mut(|output| output.ime = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_commit_becomes_text_when_no_text_event_arrived() {
        let mut events = vec![Event::Ime(ImeEvent::Commit("a".into()))];
        promote_ime_commits(&mut events);
        assert_eq!(events, vec![Event::Text("a".into())]);
    }

    #[test]
    fn ime_commit_is_dropped_when_text_already_arrived() {
        let mut events = vec![
            Event::Text("a".into()),
            Event::Ime(ImeEvent::Commit("a".into())),
        ];
        promote_ime_commits(&mut events);
        assert_eq!(events, vec![Event::Text("a".into())]);
    }
}
