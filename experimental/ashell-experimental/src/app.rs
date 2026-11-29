use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use guido::prelude::*;
use styletto::theme::config::UiConfig;
use styletto::ui::Ui;
use styletto::{provide_ui, themed};

use crate::bar::{self, BarKey};
use crate::config::{self, Config};
use crate::modules::Modules;
use crate::modules::configurator::Shown;

pub fn run() {
    crate::i18n::init();

    // The bars open on the desktop's dark or light, unless it is slow to say.
    let app = App::new().appearance_timeout(Duration::from_millis(200));

    app.run(|_| {
        // No file yet: the config window makes one.
        let first_start = config::path().is_some_and(|path| !path.exists());
        let config = config::watched();
        // The wallpaper read before anything is drawn, so the bars open in
        // its colours rather than easing into them from the theme's.
        config.with_untracked(|config| config.appearance.read_wallpaper_blocking());

        let modules = Modules::new(config);
        if first_start {
            modules.configure(Shown::Steps);
        }
        provide_context(modules);
        // The look is worked out again only when the appearance changes, its
        // wallpaper is read again, or the desktop turns dark or light.
        let appearance = create_memo(move || config.with(|config| config.appearance.clone()));
        let ui = create_memo(move || appearance.with(|appearance| appearance.ui()));
        // What the bars hold, their look and the modules' settings left out:
        // a new look repaints them, or makes them again, in their surfaces,
        // and the modules follow their settings themselves.
        let held = create_memo(move || {
            config.with(|config| Config {
                appearance: UiConfig::default(),
                modules: Default::default(),
                ..config.clone()
            })
        });

        // On every change of what the bars hold, the bars made are closed
        // and made again.
        create_effect(move || bars(held.get(), ui));
    });
}

fn bars(config: Config, ui: Memo<Ui>) {
    // `bar::surface` sizes the reserved space in the configured density.
    provide_ui(ui);

    let surfaces: Rc<RefCell<HashMap<(OutputId, usize), SurfaceHandle>>> = Rc::default();

    // Before the effect in `run` makes the bars again, the surfaces made
    // here are closed.
    on_cleanup({
        let surfaces = surfaces.clone();
        move || {
            for (_, surface) in surfaces.borrow_mut().drain() {
                surface.close();
            }
        }
    });

    // The bars are synced with the monitors every time guido's outputs change.
    create_effect(move || {
        let current = outputs().get();
        let wanted: Vec<(&OutputInfo, usize)> = current
            .iter()
            .flat_map(|info| {
                let on = config.bars_on(info.name.as_deref(), info.description.as_deref());
                on.iter().map(move |&index| (info, index))
            })
            .collect();
        let mut surfaces = surfaces.borrow_mut();

        // Every surface no longer wanted is closed.
        surfaces.retain(|&key, surface| {
            let kept = wanted.iter().any(|&(info, index)| (info.id, index) == key);
            if !kept {
                surface.close();
            }
            kept
        });

        // Every wanted bar is made, from its root node, unless it is already
        // open or its monitor has no size yet: it is made once it has one.
        for &(info, index) in &wanted {
            if surfaces.contains_key(&(info.id, index)) {
                continue;
            }
            if info.logical_size.is_none() {
                continue;
            }

            let bar = config.bars[index].clone();
            let surface_config = bar::surface(&bar).output(info.id);
            let key = BarKey {
                output: info
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("{:?}", info.id)),
                index,
            };

            // New sizes make the bar again in its surface, and the space it
            // reserves follows them.
            let surface = spawn_surface(surface_config, move || {
                themed(ui, move || {
                    expect_context::<SurfaceHandle>().set_exclusive_zone(bar::reserved(&bar));

                    bar::view(&bar, key.clone())
                })
                .width(fill())
                .height(fill())
            });

            surfaces.insert((info.id, index), surface);
        }
    });
}
