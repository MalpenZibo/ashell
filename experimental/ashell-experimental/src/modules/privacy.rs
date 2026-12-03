//! What is listening or watching: the `privacy` item, as ashell's, an icon
//! for each of the screen shared, the camera and the microphone in use.

use std::rc::Rc;

use ashell_services::privacy as service;
use guido::prelude::*;
use styletto::foundations::tokens::{icon as icon_box, size};
use styletto::{Icon, centered_row, icon, look};

use super::{ItemView, Spec, shown};
use crate::config::{Item, ItemId};
use crate::services::{Linked, link};

const SCREENSHARE: &str = "screenshare";
const CAMERA: &str = "camera";
const MICROPHONE: &str = "microphone";

pub const SPEC: Spec = Spec {
    states,
    notable: states,
    ..Spec::bare("privacy")
};

fn states(id: ItemId) -> &'static [&'static str] {
    match id {
        ItemId::Privacy => &[SCREENSHARE, CAMERA, MICROPHONE],
        _ => &[],
    }
}

#[derive(Clone, Copy)]
pub struct Privacy {
    data: Linked<service::Privacy>,
}

impl Privacy {
    pub fn new() -> Self {
        Self { data: link() }
    }

    /// `data` for good: for pictures.
    #[cfg(test)]
    pub fn fixed(data: service::PrivacyData) -> Self {
        Self {
            data: crate::services::fixed(data),
        }
    }

    /// The screen shared, the camera and the microphone all in use: for
    /// pictures.
    #[cfg(test)]
    pub fn in_use() -> Self {
        use service::{ApplicationNode, Media, PrivacyData};

        Self::fixed(PrivacyData::with(
            vec![
                ApplicationNode {
                    id: 1,
                    media: Media::Video,
                },
                ApplicationNode {
                    id: 2,
                    media: Media::Audio,
                },
            ],
            1,
        ))
    }

    /// Shown while anything is in use, each in the warning's colour.
    pub fn item(self, item: &Item) -> ItemView {
        let data = self.data.data;

        let screenshare = create_memo(move || data.with(service::PrivacyData::screenshare_access));
        let camera = create_memo(move || data.with(service::PrivacyData::webcam_access));
        let microphone = create_memo(move || data.with(service::PrivacyData::microphone_access));
        let is = move |state: &str| match state {
            SCREENSHARE => screenshare.get(),
            CAMERA => camera.get(),
            MICROPHONE => microphone.get(),
            _ => false,
        };
        let glyph = move |used: Memo<bool>, glyph: Icon| {
            move || {
                used.get().then(|| {
                    icon(
                        glyph,
                        icon_box::SMALL.px(),
                        look().color(|c| c.warning.text),
                    )
                })
            }
        };

        let view = container()
            .layout(centered_row(size::S1.px()))
            .child(glyph(screenshare, Icon::ScreenShare))
            .child(glyph(camera, Icon::Webcam))
            .child(glyph(microphone, Icon::Mic));

        ItemView {
            view,
            shown: shown(
                item,
                move || screenshare.get() || camera.get() || microphone.get(),
                is,
            ),
            act: Rc::new(|_| {}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CAMERA, MICROPHONE, Privacy};
    use crate::config::{Item, ItemId, Show};

    #[test]
    fn it_shows_only_while_something_is_in_use() {
        let item = Item::new(ItemId::Privacy);

        assert!(!Privacy::fixed(Default::default()).item(&item).shown.get());
        assert!(Privacy::in_use().item(&item).shown.get());
    }

    #[test]
    fn it_can_be_shown_for_the_camera_alone() {
        let item = Item {
            show: Show::States(vec![CAMERA]),
            ..Item::new(ItemId::Privacy)
        };
        let microphone = Item {
            show: Show::States(vec![MICROPHONE]),
            ..Item::new(ItemId::Privacy)
        };
        let camera = Privacy::fixed(ashell_services::privacy::PrivacyData::with(Vec::new(), 1));

        assert!(camera.item(&item).shown.get());
        assert!(!camera.item(&microphone).shown.get());
    }
}
