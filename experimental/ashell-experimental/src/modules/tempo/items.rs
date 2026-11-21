use std::rc::Rc;

use guido::prelude::*;
use styletto::components::roll;
use styletto::foundations::tokens::{icon as icon_box, size};
use styletto::foundations::typography as ty;
use styletto::primitives::text::typed;
use styletto::{centered_row, icon, look};
use toml::{Table, Value};

use super::{CYCLE_FORMAT, Tempo, duration, sky, time, timer};
use crate::config::{Item, ItemId};
use crate::modules::{ItemView, Style, shown, unknown_options};

const CLOCK_FORMAT: &str = "%R";
const DATE_FORMAT: &str = "%a %-d";
const FORECAST_HOURS: usize = 6;
const MAX_FORECAST_HOURS: i64 = 12;

/// An item's own options, read from its table.
pub enum Options {
    /// The formats a right click goes through, the first shown first.
    Clock {
        formats: Vec<String>,
    },
    Date {
        format: String,
    },
    Weather {
        style: Style,
    },
    Forecast {
        hours: usize,
    },
    Timer,
    Stopwatch,
    Alarm,
}

impl Options {
    pub fn read(id: ItemId, table: &Table) -> (Self, Vec<String>) {
        let mut problems = Vec::new();
        let known: &[&str] = match id {
            ItemId::Clock => &["format", "formats"],
            ItemId::Date => &["format"],
            ItemId::Weather => &["style"],
            ItemId::Timer | ItemId::Stopwatch | ItemId::Alarm => &[],
            _ => &["hours"],
        };
        unknown_options(id, table, known, &mut problems);

        let options = match id {
            ItemId::Clock => {
                let mut formats: Vec<String> = match table.get("formats") {
                    Some(Value::Array(values)) => values
                        .iter()
                        .enumerate()
                        .filter_map(|(i, v)| {
                            date_format(&mut problems, &format!("formats[{i}]"), v)
                        })
                        .collect(),
                    Some(_) => {
                        problems.push("formats: expected a list".to_string());
                        Vec::new()
                    }
                    None => Vec::new(),
                };

                if formats.is_empty() {
                    formats.push(
                        table
                            .get("format")
                            .and_then(|v| date_format(&mut problems, "format", v))
                            .unwrap_or_else(|| CLOCK_FORMAT.to_string()),
                    );
                }

                Options::Clock { formats }
            }
            ItemId::Date => Options::Date {
                format: table
                    .get("format")
                    .and_then(|v| date_format(&mut problems, "format", v))
                    .unwrap_or_else(|| DATE_FORMAT.to_string()),
            },
            ItemId::Weather => Options::Weather {
                style: Style::read(table, Style::IconValue, &mut problems),
            },
            ItemId::Timer => Options::Timer,
            ItemId::Stopwatch => Options::Stopwatch,
            ItemId::Alarm => Options::Alarm,
            _ => Options::Forecast {
                hours: match table.get("hours").map(Value::as_integer) {
                    None => FORECAST_HOURS,
                    Some(Some(hours @ 1..=MAX_FORECAST_HOURS)) => hours as usize,
                    Some(_) => {
                        problems.push(format!(
                            "hours: expected a number from 1 to {MAX_FORECAST_HOURS}"
                        ));
                        FORECAST_HOURS
                    }
                },
            },
        };

        (options, problems)
    }
}

fn date_format(problems: &mut Vec<String>, key: &str, value: &Value) -> Option<String> {
    match value.as_str() {
        Some(format) if time::is_valid(format) => Some(format.to_string()),
        Some(format) => {
            problems.push(format!("{key}: \"{format}\" is not a date format"));
            None
        }
        None => {
            problems.push(format!("{key}: expected a string"));
            None
        }
    }
}

pub fn view(tempo: Tempo, item: &Item) -> ItemView {
    let (options, _) = Options::read(item.id, &item.options);

    match options {
        Options::Clock { formats } => clock(tempo, item, formats),
        Options::Date { format } => date(tempo, item, format),
        Options::Weather { style } => weather(tempo, item, style),
        Options::Forecast { hours } => forecast(tempo, item, hours),
        Options::Timer => timer_item(tempo, item),
        Options::Stopwatch => stopwatch_item(tempo, item),
        Options::Alarm => alarm_item(tempo, item),
    }
}

/// The weather calls for an umbrella.
pub const WET: &str = "wet";

const RUNNING: &str = "running";
const PAUSED: &str = "paused";
const FINISHED: &str = "finished";
const RINGING: &str = "ringing";
const SET: &str = "set";

/// The states of the module's items, for their `show`.
pub fn states(id: ItemId) -> &'static [&'static str] {
    match id {
        ItemId::Weather | ItemId::Forecast => &[WET],
        ItemId::Timer => &[RUNNING, PAUSED, FINISHED],
        ItemId::Stopwatch => &[RUNNING, PAUSED],
        ItemId::Alarm => &[RINGING, SET],
        _ => &[],
    }
}

/// Those it is worth showing in: the weather's `wet`, and a clock part in
/// any of its states, so with nothing to show but its own `show` a timer,
/// stopwatch or alarm item shows whenever it has something to show.
pub fn notable(id: ItemId) -> &'static [&'static str] {
    match id {
        ItemId::Weather | ItemId::Forecast => &[WET],
        ItemId::Timer => &[RUNNING, PAUSED, FINISHED],
        ItemId::Stopwatch => &[RUNNING, PAUSED],
        ItemId::Alarm => &[RINGING, SET],
        _ => &[],
    }
}

fn clock(tempo: Tempo, item: &Item, formats: Vec<String>) -> ItemView {
    let t = look();
    let count = formats.len();

    let index = create_signal(0usize);
    let text = create_memo(move || {
        let format = &formats[index.get() % count];

        time::format(tempo.now.get(), tempo.zone().as_ref(), format)
    });

    ItemView {
        view: container().child(
            roll::rolling(move || text.get())
                .look(ty::LABEL_SMALL.em())
                .color(t.color(|c| c.text)),
        ),
        shown: shown(item, || true, |_| false),
        act: Rc::new(move |action| match action {
            CYCLE_FORMAT => index.update(|i| *i = (*i + 1) % count),
            action => tempo.zone_action(action),
        }),
    }
}

fn date(tempo: Tempo, item: &Item, format: String) -> ItemView {
    let t = look();

    let text = create_memo(move || time::format(tempo.now.get(), tempo.zone().as_ref(), &format));

    ItemView {
        view: container().child(
            typed(move || text.get(), ty::LABEL_SMALL.tabular())
                .color(t.eased(|c| c.sub))
                .nowrap(),
        ),
        shown: shown(item, || true, |_| false),
        act: Rc::new(move |action| tempo.zone_action(action)),
    }
}

fn weather(tempo: Tempo, item: &Item, style: Style) -> ItemView {
    let t = look();

    let now = create_memo(move || {
        tempo.weather.with(|data| {
            data.as_ref()
                .map(|d| (d.current.code, d.current.is_day, d.current.temperature))
        })
    });

    let view = container()
        .layout(centered_row(size::S1.px()))
        .child(move || {
            now.get().filter(|_| style.icon()).map(|(code, is_day, _)| {
                icon(
                    sky::icon(code, is_day),
                    icon_box::SMALL.px(),
                    t.color(move |c| sky::ink(code, c.accent.text, c.sub)),
                )
            })
        })
        .child(style.value().then(|| {
            typed(
                move || {
                    now.get()
                        .map(|(_, _, degrees)| sky::degrees(degrees))
                        .unwrap_or_default()
                },
                ty::LABEL_SMALL.tabular(),
            )
            .color(t.eased(|c| c.sub))
            .nowrap()
        }));

    ItemView {
        view,
        shown: shown(
            item,
            move || now.with(Option::is_some),
            move |state| state == WET && now.get().is_some_and(|(code, _, _)| sky::wet(code)),
        ),
        act: Rc::new(|_| {}),
    }
}

fn forecast(tempo: Tempo, item: &Item, hours: usize) -> ItemView {
    let t = look();
    let formats = time::Formats::of_locale();

    let coming = create_memo(move || {
        let zone = tempo.zone();

        tempo.weather.with(|data| {
            data.as_ref()
                .map(|data| {
                    sky::next_hours(data)
                        .take(hours)
                        .map(|hour| {
                            let when = time::format(hour.time, zone.as_ref(), &formats.hour);

                            sky::Hour::new(hour, when)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });

    let view = container()
        .layout(centered_row(size::S2.px()))
        .children(move || {
            coming
                .get()
                .into_iter()
                .map(|hour| {
                    container()
                        .layout(centered_row(size::S0_5.px()))
                        .child(
                            typed(hour.when, ty::LABEL_XSMALL.tabular())
                                .color(t.eased(|c| c.dim))
                                .nowrap(),
                        )
                        .child(icon(
                            sky::icon(hour.code, hour.is_day),
                            icon_box::XSMALL.px(),
                            t.color(move |c| sky::ink(hour.code, c.accent.text, c.sub)),
                        ))
                        .child(
                            typed(sky::degrees(hour.temperature), ty::LABEL_XSMALL.tabular())
                                .color(t.eased(|c| c.sub))
                                .nowrap(),
                        )
                })
                .collect::<Vec<_>>()
        });

    ItemView {
        view,
        shown: shown(
            item,
            move || coming.with(|hours| !hours.is_empty()),
            move |state| {
                state == WET && coming.with(|hours| hours.iter().any(|hour| sky::wet(hour.code)))
            },
        ),
        act: Rc::new(|_| {}),
    }
}

fn timer_item(tempo: Tempo, item: &Item) -> ItemView {
    let t = look();
    let clock = tempo.clock;
    let state = create_memo(move || clock.timer.state());
    let left = create_memo(move || duration::clock(clock.timer.remaining(clock.tick.get())));

    let view = container()
        .layout(centered_row(size::S1.px()))
        .child(icon(
            styletto::Icon::Gauge,
            icon_box::SMALL.px(),
            t.color(|c| c.sub),
        ))
        .child(
            typed(left, ty::LABEL_SMALL.tabular())
                .color(t.eased(|c| c.text))
                .nowrap(),
        );

    ItemView {
        view,
        shown: shown(
            item,
            move || state.get() != timer::State::Idle,
            move |s| {
                s == RUNNING && state.get() == timer::State::Running
                    || s == PAUSED && state.get() == timer::State::Paused
                    || s == FINISHED && state.get() == timer::State::Finished
            },
        ),
        act: Rc::new(move |action| clock.timer.act(action)),
    }
}

fn stopwatch_item(tempo: Tempo, item: &Item) -> ItemView {
    let t = look();
    let clock = tempo.clock;
    let running = create_memo(move || clock.stopwatch.running());
    let elapsed =
        create_memo(move || duration::stopwatch(clock.stopwatch.elapsed(clock.tick.get())));

    let view = container()
        .layout(centered_row(size::S1.px()))
        .child(icon(
            styletto::Icon::Refresh,
            icon_box::SMALL.px(),
            t.color(|c| c.sub),
        ))
        .child(
            typed(elapsed, ty::LABEL_SMALL.tabular())
                .color(t.eased(|c| c.text))
                .nowrap(),
        );

    ItemView {
        view,
        shown: shown(
            item,
            move || {
                running.get()
                    || clock.stopwatch.elapsed(clock.tick.get()) > std::time::Duration::ZERO
            },
            move |s| {
                (s == RUNNING && running.get())
                    || (s == PAUSED
                        && !running.get()
                        && clock.stopwatch.elapsed(clock.tick.get()) > std::time::Duration::ZERO)
            },
        ),
        act: Rc::new(move |action| clock.stopwatch.act(action)),
    }
}

fn alarm_item(tempo: Tempo, item: &Item) -> ItemView {
    let t = look();
    let clock = tempo.clock;
    let now = tempo.now;
    let ringing = create_memo(move || clock.alarms.ringing());
    // The next alarm depends on the current time, so it follows the module's
    // one-second tick: otherwise it would keep the time of an alarm that has
    // already rung until the alarm list changed.
    let next = create_memo(move || {
        now.get();
        clock.alarms.next(chrono::Local::now().naive_local())
    });

    let text = create_memo(move || {
        if let Some(alarm) = ringing.get() {
            alarm.time()
        } else {
            next.get()
                .map(|(alarm, _)| alarm.time())
                .unwrap_or_default()
        }
    });
    let ink = t.color(move |c| {
        if ringing.get().is_some() {
            c.accent.text
        } else {
            c.text
        }
    });

    let view = container()
        .layout(centered_row(size::S1.px()))
        .child(icon(styletto::Icon::Bell, icon_box::SMALL.px(), ink))
        .child(typed(text, ty::LABEL_SMALL.tabular()).color(ink).nowrap());

    ItemView {
        view,
        shown: shown(
            item,
            move || ringing.get().is_some() || next.get().is_some(),
            move |s| {
                s == RINGING && ringing.get().is_some()
                    || s == SET && ringing.get().is_none() && next.get().is_some()
            },
        ),
        act: Rc::new(move |action| clock.alarms.act(action)),
    }
}
