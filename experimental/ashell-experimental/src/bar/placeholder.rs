use guido::prelude::*;
use styletto::components::button::pill;
use styletto::foundations::control::Size;
use styletto::foundations::tokens::{radius, size};
use styletto::look;
use styletto::primitives::text::{caption, heading};

use crate::config::Panel;

pub fn panel_width() -> f32 {
    size::scaled(size::S100.px())
}

pub fn zone(name: &str, click: Option<Callback>) -> impl Widget + use<> {
    pill().on_click(click).label(name.to_string())
}

pub fn panel(panel: Panel) -> Container {
    let t = look();
    let row = || {
        container()
            .width(fill())
            .height(Size::Md.height())
            .corners(radius::MEDIUM.corners())
            .background(t.eased(|c| c.surface))
    };

    container()
        .width(panel_width())
        .padding(size::S4.px())
        .layout(Flex::column().spacing(size::S3.px()))
        .child(heading(panel.name().to_string()))
        .child(caption("Placeholder"))
        .child(row())
        .child(row())
        .child(row())
}
