//! The volume, the microphone and the brightness in the `settings` panel,
//! and the page of the outputs or the inputs.

use ashell_i18n::t;
use ashell_services::audio::Route;
use guido::prelude::*;
use styletto::Icon;
use styletto::components::list::{row, scroll_list};
use styletto::components::slider::slider_row;
use styletto::foundations::tokens::size;

use super::{Page, below_head, column, head, list_height, push, switch};
use crate::modules::settings::{Settings, Sound, items};

/// The volume and the microphone, an icon muting each, and the brightness:
/// each while there is a device for it. With more than one output or input,
/// a chevron opens their page.
pub(super) fn view(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    column(size::S2.px())
        .child(sound_slider(settings, Sound::Output, stack))
        .child(sound_slider(settings, Sound::Input, stack))
        .child(brightness(settings))
}

/// How loud `sound` is, zero while muted and none without a device, and
/// whether it is muted.
fn sound_state(settings: Settings, sound: Sound) -> (Memo<Option<f32>>, Memo<bool>) {
    let audio = settings.audio.data;

    (
        create_memo(move || audio.with(|data| sound.percent(data))),
        create_memo(move || audio.with(|data| sound.muted(data))),
    )
}

fn sound_slider(settings: Settings, sound: Sound, stack: RwSignal<Vec<Page>>) -> Container {
    let audio = settings.audio.data;

    let (percent, muted) = sound_state(settings, sound);
    let present = create_memo(move || percent.get().is_some());
    let several = create_memo(move || audio.with(|data| sound.several(data)));
    let max = create_memo(move || settings.config.with(|config| sound.max_percent(config)) as f32);
    let step = create_memo(move || settings.config.with(|config| config.volume_step) as f32);

    container().width(fill()).child(move || {
        present.get().then(|| {
            slider_row(
                move || items::sound_icon(sound, muted.get(), percent.get().unwrap_or(0.0)),
                move || percent.get().unwrap_or(0.0),
            )
            .max(max)
            .step(step)
            .on_change(move |percent| settings.set_volume(sound, percent))
            .on_icon(move || settings.audio.commands.send(sound.toggle_mute()))
            .on_more(move || {
                several
                    .get()
                    .then(|| Callback::new(move || push(stack, Page::Devices(sound))))
            })
        })
    })
}

/// The outputs, or the inputs: each port of a device on its own, the one in
/// use checked. A click on another makes it the one in use.
pub(super) fn devices(settings: Settings, sound: Sound, stack: RwSignal<Vec<Page>>) -> Container {
    let data = settings.audio.data;

    let choices = create_memo(move || {
        data.with(|data| {
            let default = sound.default(data);

            sound
                .routes(data)
                .map(|route| Choice::new(sound, route, default))
                .collect::<Vec<_>>()
        })
    });
    let title = match sound {
        Sound::Output => t!("settings-audio-output"),
        Sound::Input => t!("settings-audio-input"),
    };
    let (percent, muted) = sound_state(settings, sound);
    let unmuted = create_memo(move || !muted.get());
    let status = create_memo(move || {
        let chosen = choices.with(|choices| {
            choices
                .iter()
                .find(|choice| choice.chosen)
                .map(|choice| choice.title.clone())
        });

        match (chosen, percent.get()) {
            (Some(chosen), Some(percent)) => format!("{chosen} · {percent:.0}%"),
            (Some(chosen), None) => chosen,
            _ => String::new(),
        }
    });
    let end = switch(
        move || items::sound_icon(sound, muted.get(), percent.get().unwrap_or(0.0)),
        unmuted,
        move || settings.audio.commands.send(sound.toggle_mute()),
    );

    column(below_head())
        .child(head(stack, title, status, end))
        .child(scroll_list(list_height()).children(keyed(
            move || choices.get(),
            |choice| (choice.device.clone(), choice.port.clone()),
            move |choice| choice_row(settings, sound, choice),
        )))
}

/// An output or an input: a click makes it the one in use.
fn choice_row(settings: Settings, sound: Sound, choice: Choice) -> impl Widget {
    let Choice {
        title,
        subtitle,
        icon: kind,
        chosen,
        device,
        port,
    } = choice;

    row(title)
        .icon(kind)
        .subtitle(subtitle)
        .checked(chosen)
        .on_click(move || {
            settings
                .audio
                .commands
                .send(sound.choose(device.clone(), port.clone()))
        })
}

/// An output or an input to choose, as the panel lists it.
#[derive(Clone, PartialEq)]
struct Choice {
    title: String,
    subtitle: String,
    icon: Icon,
    chosen: bool,
    device: String,
    port: Option<String>,
}

impl Choice {
    /// The port, the device it is on under it; the device alone when it has
    /// no ports. It is the one in use when it is the `default` device's
    /// active port.
    fn new(sound: Sound, route: Route<'_>, default: &str) -> Self {
        let device = route.device.description.clone();
        let (title, subtitle) = match route.port {
            Some(port) => (port.description.clone(), device),
            None => (device, String::new()),
        };

        Self {
            title,
            subtitle,
            icon: items::port_icon(sound, route.port.map(|port| port.kind)),
            chosen: route.device.name == default && route.is_active(),
            device: route.device.name.clone(),
            port: route.port.map(|port| port.name.clone()),
        }
    }
}

fn brightness(settings: Settings) -> Container {
    let data = settings.brightness.data;

    let percent = create_memo(move || {
        data.get()
            .map(|data| data.current as f32 * 100.0 / data.max.max(1) as f32)
    });
    let present = create_memo(move || percent.get().is_some());

    container().width(fill()).child(move || {
        present.get().then(|| {
            slider_row(Icon::Sun, move || percent.get().unwrap_or(0.0))
                .on_change(move |percent| settings.set_brightness(percent))
        })
    })
}
