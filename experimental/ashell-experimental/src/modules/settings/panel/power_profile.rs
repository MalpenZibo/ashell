//! The power profile in the `settings` panel: its tile and its page.

use ashell_i18n::t;
use ashell_services::upower::{PowerProfile, UPowerCommand};
use guido::prelude::*;
use styletto::components::list::{row, scroll_list};
use styletto::components::tile;

use super::{Page, below_head, column, head, list_height, mark, push};
use crate::modules::settings::{Settings, items};

/// Named after the profile in use, on while it is not balanced: the icon
/// goes to the next profile, the rest opens the page of them all.
pub(super) fn tile(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let upower = settings.upower.data;

    let profile = create_memo(move || upower.with(|data| data.power_profile));

    container().width(fill()).child(
        tile::tile(
            move || items::power_profile_icon(profile.get()),
            move || profile_name(profile.get()),
        )
        .subtitle(t!("settings-power-mode"))
        .active(move || profile.get() != PowerProfile::Balanced)
        .on_toggle(move |_| {
            settings
                .upower
                .commands
                .send(UPowerCommand::TogglePowerProfile)
        })
        .on_open(move || push(stack, Page::PowerProfiles)),
    )
}

fn profile_name(profile: PowerProfile) -> String {
    match profile {
        PowerProfile::Performance => t!("settings-power-profile-performance"),
        PowerProfile::PowerSaver => t!("settings-power-profile-power-saver"),
        PowerProfile::Balanced | PowerProfile::Unknown => t!("settings-power-profile-balanced"),
    }
}

/// The three profiles, each said as GNOME says it, the one in use checked:
/// a click sets another.
pub(super) fn page(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let upower = settings.upower.data;

    let current = create_memo(move || upower.with(|data| data.power_profile));

    column(below_head())
        .child(head(
            stack,
            t!("settings-power-mode"),
            move || profile_name(current.get()),
            mark(move || items::power_profile_icon(current.get())),
        ))
        .child(
            scroll_list(list_height()).children(
                [
                    (
                        PowerProfile::PowerSaver,
                        t!("settings-power-profile-power-saver-description"),
                    ),
                    (
                        PowerProfile::Balanced,
                        t!("settings-power-profile-balanced-description"),
                    ),
                    (
                        PowerProfile::Performance,
                        t!("settings-power-profile-performance-description"),
                    ),
                ]
                .into_iter()
                .map(|(profile, description)| {
                    row(profile_name(profile))
                        .icon(items::power_profile_icon(profile))
                        .subtitle(description)
                        .checked(move || current.get() == profile)
                        .on_click(move || {
                            settings
                                .upower
                                .commands
                                .send(UPowerCommand::SetPowerProfile(profile))
                        })
                })
                .collect::<Vec<_>>(),
            ),
        )
}
