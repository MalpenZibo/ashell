//! The items of a zone's rows, as their modules draw them, with their
//! gestures.

use std::cell::Cell;
use std::rc::Rc;

use guido::prelude::*;
use guido::widgets::SCROLL_PIXELS_PER_LINE;
use styletto::centered_row;
use styletto::components::button::pill;
use styletto::foundations::tokens::size;

use crate::command;
use crate::config::{Action, Item, Open, Zone};
use crate::modules::{ItemView, Modules};

/// Opens what an item or a zone opens: a panel under the zone the item is
/// in, or the config window.
pub(super) type Opens = Rc<dyn Fn(Open)>;

/// The zone's resting row, its items drawn by their modules, or `None` while
/// no module draws any of them: the zone is then its placeholder. One that
/// opens nothing takes no room while none of its items shows; one that opens
/// a panel stays, so the panel can always be reached, and so does one
/// while `hosts`, a panel or the details coming out of it.
pub(super) fn zone(
    items: &[Item],
    open: Open,
    modules: Modules,
    opens: Opens,
    click: Option<Callback>,
    hosts: impl Fn() -> bool + 'static,
) -> Option<Container> {
    let (items, shown) = row(items, open, modules, opens);

    if shown.is_empty() {
        return None;
    }

    let zone = container();
    let zone = if click.is_some() {
        zone
    } else {
        zone.visible(create_memo(move || {
            hosts() || shown.iter().any(|shown| shown.get())
        }))
    };

    Some(zone.child(pill().on_click(click).children(items)))
}

/// Whether a group of `zones` shows anything, as [`zone`] hides them: `None`
/// while one of them always does, opening a panel or being a placeholder.
pub(super) fn shows(zones: &[Zone], modules: Modules) -> Option<Memo<bool>> {
    let mut shown = Vec::new();

    for zone in zones {
        let drawn: Vec<_> = zone
            .items
            .iter()
            .filter_map(|item| modules.item(item))
            .map(|view| view.shown)
            .collect();
        if zone.open != Open::Nothing || drawn.is_empty() {
            return None;
        }
        shown.extend(drawn);
    }

    Some(create_memo(move || shown.iter().any(|shown| shown.get())))
}

/// A zone's details: its items, as [`row`] has them.
pub(super) fn details(items: &[Item], open: Open, modules: Modules, opens: Opens) -> Container {
    container()
        .layout(centered_row(size::S1.px()))
        .children(row(items, open, modules, opens).0)
}

/// The items the modules draw, and whether each shows. While there is none,
/// a placeholder for each item; once there is one, those no module draws yet
/// are left out, so a zone being built shows only what is done.
fn row(
    items: &[Item],
    open: Open,
    modules: Modules,
    opens: Opens,
) -> (Vec<Container>, Vec<Memo<bool>>) {
    let views: Vec<_> = items
        .iter()
        .map(|item| (item, modules.item(item)))
        .collect();
    let shown: Vec<Memo<bool>> = views
        .iter()
        .filter_map(|(_, view)| view.as_ref().map(|view| view.shown))
        .collect();
    let any_drawn = !shown.is_empty();

    let row = views
        .into_iter()
        .filter_map(|(item, view)| match view {
            Some(view) => Some(drawn(item, view, open, opens.clone())),
            None => (!any_drawn).then(|| placeholder(item, open, opens.clone())),
        })
        .collect();

    (row, shown)
}

/// An item no module draws yet: its name in a pill, pressed only when it
/// opens a panel of its own, as the item will.
fn placeholder(item: &Item, zone_open: Open, opens: Opens) -> Container {
    let click = match item.open {
        Some(open) if open != zone_open && open != Open::Nothing => {
            Some(Callback::new(move || opens(open)))
        }
        _ => None,
    };

    container().child(pill().on_click(click).label(item.id.name().to_string()))
}

fn drawn(item: &Item, view: ItemView, zone_open: Open, opens: Opens) -> Container {
    let ItemView { view, shown, act } = view;

    let run = move |action: Action| {
        let act = act.clone();
        let opens = opens.clone();

        move || match &action {
            Action::Named(name) => act(name),
            Action::Open(open) => opens(*open),
            Action::Run(command) => command::run(command.clone()),
            Action::None => {}
        }
    };

    let mut view = view.visible(shown);

    match item.open {
        Some(open) if open == zone_open => {}
        Some(Open::Nothing) => view = view.on_click(|| {}),
        Some(open) => view = view.on_click(run(Action::Open(open))),
        None => {}
    }

    let gestures = &item.gestures;

    if let Some(action) = gestures.right_click.clone() {
        view = view.on_right_click(run(action));
    }

    if let Some(action) = gestures.middle_click.clone() {
        view = view.on_middle_click(run(action));
    }

    if gestures.scroll_up.is_some() || gestures.scroll_down.is_some() {
        let up = gestures.scroll_up.clone().map(&run);
        let down = gestures.scroll_down.clone().map(&run);
        let gathered = Cell::new(0.0f32);

        view = view.on_scroll(move |_, delta, _| {
            // Down is positive, as for a scrolled list.
            let mut total = gathered.get() + delta;

            while total <= -SCROLL_PIXELS_PER_LINE {
                total += SCROLL_PIXELS_PER_LINE;
                if let Some(up) = &up {
                    up();
                }
            }

            while total >= SCROLL_PIXELS_PER_LINE {
                total -= SCROLL_PIXELS_PER_LINE;
                if let Some(down) = &down {
                    down();
                }
            }

            gathered.set(total);
        });
    }

    view
}
