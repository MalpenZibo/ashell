//! The VPNs in the `settings` panel: their tile and their page.

use ashell_i18n::t;
use ashell_services::network::{KnownConnection, NetworkCommand, NetworkData, Vpn};
use guido::prelude::*;
use styletto::Icon;
use styletto::components::list::{row, scroll_list};
use styletto::components::tile;
use styletto::components::toggle::toggle;

use super::{Page, below_head, column, head, list_height, mark, push};
use crate::modules::settings::Settings;

pub(super) fn vpns(data: &NetworkData) -> impl Iterator<Item = &Vpn> {
    data.known_connections
        .iter()
        .filter_map(|known| match known {
            KnownConnection::Vpn(vpn) => Some(vpn),
            _ => None,
        })
}

/// The VPN profiles connected, told apart by their profile: two can share a
/// name.
fn connected_vpns(data: &NetworkData) -> Vec<Vpn> {
    vpns(data)
        .filter(|vpn| data.active_vpn(vpn).is_some())
        .cloned()
        .collect()
}

/// The VPN connected, how many are, or that none is.
fn vpn_summary(connected: Memo<Vec<Vpn>>) -> Memo<String> {
    create_memo(move || {
        connected.with(|connected| match connected.as_slice() {
            [] => t!("settings-off"),
            [vpn] => vpn.name.clone(),
            several => t!("settings-vpn-connected", count = several.len()),
        })
    })
}

fn connected_vpns_memo(settings: Settings) -> Memo<Vec<Vpn>> {
    let network = settings.network.data;

    create_memo(move || {
        network.with(|state| state.data.as_ref().map(connected_vpns).unwrap_or_default())
    })
}

/// On while a VPN is connected, as ashell's: the icon disconnects the first
/// one connected, or with none opens the page, as the rest of the tile does.
pub(super) fn tile(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let connected = connected_vpns_memo(settings);
    let summary = vpn_summary(connected);

    container().width(fill()).child(
        tile::tile(Icon::Vpn, t!("settings-vpn"))
            .subtitle(move || summary.get())
            .active(move || connected.with(|connected| !connected.is_empty()))
            .on_toggle(move |_| {
                match connected
                    .into_signal()
                    .with_untracked(|connected| connected.first().cloned())
                {
                    Some(vpn) => settings.send_network(NetworkCommand::ToggleVpn(vpn)),
                    None => push(stack, Page::Vpn),
                }
            })
            .on_open(move || push(stack, Page::Vpn)),
    )
}

/// The VPN profiles by name, each with a switch that connects or
/// disconnects it.
pub(super) fn page(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let network = settings.network.data;

    let connected = connected_vpns_memo(settings);
    let profiles = create_memo(move || {
        network.with(|state| {
            let mut profiles: Vec<_> = state
                .data
                .as_ref()
                .map(|data| {
                    vpns(data)
                        .map(|vpn| (vpn.clone(), data.active_vpn(vpn).is_some()))
                        .collect()
                })
                .unwrap_or_default();
            profiles.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
            profiles
        })
    });

    let header = head(
        stack,
        t!("settings-vpn"),
        vpn_summary(connected),
        mark(Icon::Vpn),
    );

    column(below_head())
        .child(header)
        .child(scroll_list(list_height()).children(keyed(
            move || profiles.get(),
            |(vpn, _)| vpn.path.clone(),
            move |(vpn, on)| vpn_row(settings, vpn, on),
        )))
}

fn vpn_row(settings: Settings, vpn: Vpn, on: bool) -> impl Widget {
    let note = if on {
        t!("settings-connected")
    } else {
        t!("settings-disconnected")
    };

    row(vpn.name.clone())
        .icon(Icon::Vpn)
        .subtitle(note)
        .trailing(
            toggle(on)
                .on_toggle(move |_| settings.send_network(NetworkCommand::ToggleVpn(vpn.clone()))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vpns_connected_are_the_profiles_of_the_active_ones() {
        let data = crate::modules::settings::sample::network().data.unwrap();

        let names: Vec<_> = connected_vpns(&data)
            .into_iter()
            .map(|vpn| vpn.name)
            .collect();

        assert_eq!(names, ["Work"]);
    }

    #[test]
    fn vpns_of_the_same_name_are_told_apart_by_their_profile() {
        let mut data = crate::modules::settings::sample::network().data.unwrap();
        let mut twin = crate::modules::settings::sample::vpn("Work2");
        twin.name = "Work".into();
        data.known_connections
            .push(KnownConnection::Vpn(twin.clone()));

        let connected = connected_vpns(&data);

        assert_eq!(connected, [crate::modules::settings::sample::vpn("Work")]);
        assert!(!connected.contains(&twin));
    }
}
