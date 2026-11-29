mod group;
mod items;
mod placeholder;
mod places;
#[cfg(test)]
mod snapshots;

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use guido::prelude::*;
use styletto::foundations::control::Size;
use styletto::foundations::tokens::{Space, radius, size};
use styletto::primitives::island;

use crate::config::{Background, Bar, Holds, Host, Node, Open, Padding, Panel, Place, Position};
use crate::modules::{ClosePanel, Modules, PanelRequested};

const DETAILS_DWELL: Duration = Duration::from_millis(260);
const ZONE_SWITCH: Duration = Duration::from_millis(90);
const DETAILS_CLOSE: Duration = Duration::from_millis(350);

const GROUP: Size = Size::Md;

fn group_height() -> f32 {
    GROUP.height()
}

/// A group's corners at rest: they follow its shape.
fn group_corners() -> Corners {
    radius::strip(group_height())
}

fn edge() -> f32 {
    size::S2.px()
}

/// How far shapes reach for each other to merge.
fn merge_distance() -> f32 {
    size::S8.px()
}

/// How far what comes out of a bar's shapes stands off them, and how far the
/// shapes reach for each other, from the bar's `gap`. Between two edges `gap`
/// apart guido's smooth minimum keeps a neck only while `gap < reach / 2`, as
/// thick as `reach / 4 - gap / 2`, and swells them towards each other until
/// `gap` is `reach`.
#[derive(Clone, Copy, Debug)]
struct Neck {
    /// A panel's gap, a dropdown's too.
    panel: f32,
    /// The details' where they merge: while joined, half a panel's, for a
    /// thicker neck; once apart, a panel's. Alone they take a panel's.
    details: f32,
    /// The merge distance while the gap keeps a neck with it; past that, just
    /// more than the gap, so a shape comes out joined, its neck breaks as it
    /// arrives, and it swells little once apart.
    reach: f32,
}

impl Neck {
    fn of(gap: Space) -> Self {
        let panel = gap.px();
        let joined = panel < merge_distance() / 2.0;

        Self {
            panel,
            details: if joined { panel / 2.0 } else { panel },
            reach: if joined {
                merge_distance()
            } else {
                panel * 4.0 / 3.0
            },
        }
    }

    #[cfg(test)]
    fn joined(self, gap: f32) -> bool {
        gap < self.reach / 2.0
    }
}

pub fn reserved(bar: &Bar) -> u32 {
    (bar.padding.top.px() + group_height() + bar.padding.bottom.px()).round() as u32
}

pub fn surface(bar: &Bar) -> SurfaceConfig {
    SurfaceConfig::new()
        // As big as the compositor gives, for good: a panel needs room up to
        // the far edge, and a size asked for may be more than it gives, which
        // cuts the bar off for a frame. The input and the buffer go only where
        // the bar shows.
        .anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT)
        .buffer(BufferExtent::Content)
        .layer(Layer::Top)
        .exclusive_zone(reserved(bar))
        .exclusive_edge(bar.position.edge())
        .keyboard_interactivity(KeyboardInteractivity::None)
        .click_through()
        .namespace("ashell-experimental")
        .background_color(Color::TRANSPARENT)
}

impl Position {
    fn side(self) -> f32 {
        match self {
            Position::Top => 1.0,
            Position::Bottom => -1.0,
        }
    }

    fn cross(self) -> CrossAlignment {
        match self {
            Position::Top => CrossAlignment::Start,
            Position::Bottom => CrossAlignment::End,
        }
    }

    fn edge(self) -> Edge {
        match self {
            Position::Top => Edge::Top,
            Position::Bottom => Edge::Bottom,
        }
    }

    fn alignment(self) -> Alignment {
        self.at(Place::Center)
    }

    /// Against the bar's edge, at `place` along it.
    fn at(self, place: Place) -> Alignment {
        match (self, place) {
            (Position::Top, Place::Start) => Alignment::TOP_START,
            (Position::Top, Place::Center) => Alignment::TOP_CENTER,
            (Position::Top, Place::End) => Alignment::TOP_END,
            (Position::Bottom, Place::Start) => Alignment::BOTTOM_START,
            (Position::Bottom, Place::Center) => Alignment::BOTTOM_CENTER,
            (Position::Bottom, Place::End) => Alignment::BOTTOM_END,
        }
    }

    /// Hanging from the far side of the box, the side away from the bar's
    /// edge, at `place` along it: what comes out of the box follows its
    /// edge on every layout, so its own translate carries only its motion.
    fn hung(self, place: Place) -> Alignment {
        let far = match self {
            Position::Top => Position::Bottom,
            Position::Bottom => Position::Top,
        };

        far.at(place).to(self.at(place))
    }

    /// `near` and `far` from the bar's edge, in order down the screen.
    fn near_first<T>(self, near: T, far: T) -> (T, T) {
        match self {
            Position::Top => (near, far),
            Position::Bottom => (far, near),
        }
    }
}

pub type NodeId = usize;

/// A group as the bar places it.
#[derive(Clone)]
pub struct Placed {
    pub group: Rc<Node>,
    /// The list of nodes it is in: the node holding it, and where in it, the
    /// nearest place round the group.
    list: (NodeId, Place),
}

impl Placed {
    /// What its panels come out of: what hosts it if they merge with it,
    /// else the group itself.
    fn opens_from(&self) -> Host {
        if self.group.panels.merges() {
            self.group.host
        } else {
            Host::Shape(self.group.id)
        }
    }
}

/// Every group, with the list it is in.
pub fn placed(bar: &Bar) -> HashMap<NodeId, Placed> {
    fn walk(node: &Node, list: (NodeId, Place), all: &mut HashMap<NodeId, Placed>) {
        match &node.holds {
            Holds::Zones(_) => {
                let group = Rc::new(node.clone());

                all.insert(node.id, Placed { group, list });
            }
            Holds::Nodes(nodes) => {
                for inner in nodes {
                    walk(inner, (node.id, list.1), all);
                }
            }
            Holds::Placed(places) => {
                for (place, nodes) in Place::ALL.into_iter().zip(places) {
                    for inner in nodes {
                        walk(inner, (node.id, place), all);
                    }
                }
            }
        }
    }

    let mut all = HashMap::new();
    walk(&bar.root, (bar.root.id, Place::Center), &mut all);

    all
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub group: NodeId,
    pub zone: usize,
    pub panel: Panel,
}

/// What the details are waiting to do.
///
/// guido says a move's leaves, then its enters, then the move itself, so
/// when a move arrives the pointer's group is known, and when a leave does
/// what is waiting is still for where the pointer was. The moves that keep
/// coming on a zone with no details leave alone a close already asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// Show a zone's details, once the pointer has stayed on it.
    Show((NodeId, usize)),
    /// Close a group's details, the pointer on one of its zones with none.
    Hide(NodeId),
    /// Close the details shown, unless the pointer is back in their group.
    Close,
}

#[derive(Clone, Copy)]
pub struct State {
    pub opened: RwSignal<Option<Opened>>,
    pub details: RwSignal<Option<(NodeId, usize)>>,
    inside: RwSignal<Option<NodeId>>,
    pending: RwSignal<Option<(TimerHandle, Plan)>>,
    /// The panel open was opened by a module's request, not by the user.
    requested: RwSignal<bool>,
}

impl State {
    fn new() -> Self {
        Self {
            opened: create_signal(None),
            details: create_signal(None),
            inside: create_signal(None),
            pending: create_signal(None),
            requested: create_signal(false),
        }
    }

    pub fn toggle(&self, opened: Opened) {
        let next = (self.opened.get_untracked() != Some(opened)).then_some(opened);

        self.show(next, false);
    }

    /// Whether a panel or the details come out of `group`, or of its zone
    /// at `zone`.
    pub fn hosts(&self, group: NodeId, zone: Option<usize>) -> bool {
        let at = |g: NodeId, z: usize| g == group && zone.is_none_or(|zone| z == zone);

        self.opened
            .with(|opened| opened.is_some_and(|opened| at(opened.group, opened.zone)))
            || self
                .details
                .with(|details| details.is_some_and(|(g, z)| at(g, z)))
    }

    pub fn close(&self) {
        self.opened.set(None);
    }

    /// Shows `opened`, in place of the panel open, if any.
    fn show(&self, opened: Option<Opened>, requested: bool) {
        self.details.set(None);
        self.requested.set(requested);
        self.opened.set(opened);
    }

    /// On a zone with details. Its details come once the pointer stays on it.
    pub fn moved_on(&self, zone: (NodeId, usize)) {
        let shown = self.details.get_untracked();
        if shown == Some(zone) {
            self.cancel();
            return;
        }

        let wait = match shown {
            Some((group, _)) if group == zone.0 => ZONE_SWITCH,
            _ => DETAILS_DWELL,
        };
        self.plan(Plan::Show(zone), wait);
    }

    /// On a zone of `group` with no details: those shown there go, and so do
    /// another group's.
    pub fn moved_off(&self, group: NodeId) {
        match self.details.get_untracked() {
            Some((shown, _)) if shown == group => self.plan_once(Plan::Hide(group), ZONE_SWITCH),
            Some(_) => self.plan_once(Plan::Close, DETAILS_CLOSE),
            None => {
                if matches!(self.planned(), Some(Plan::Show(_))) {
                    self.cancel();
                }
            }
        }
    }

    /// Off a zone: its details, if they are waiting, no longer come.
    pub fn moved_out(&self) {
        if matches!(self.planned(), Some(Plan::Show(_))) {
            self.cancel();
            self.settle();
        }
    }

    fn hovered(&self, group: NodeId, inside: bool) {
        if inside {
            self.entered(group);
        } else {
            self.left(group);
        }
    }

    fn entered(&self, group: NodeId) {
        self.inside.set(Some(group));
    }

    fn left(&self, group: NodeId) {
        if self.inside.get_untracked() == Some(group) {
            self.inside.set(None);
        }
        if matches!(self.planned(), Some(Plan::Show(_))) {
            self.cancel();
        }

        self.settle();
    }

    /// With nothing planned, the details shown close unless the pointer is
    /// in their group.
    fn settle(&self) {
        if self.away() && self.planned().is_none() {
            self.plan(Plan::Close, DETAILS_CLOSE);
        }
    }

    /// Whether details are shown and the pointer is not in their group.
    fn away(&self) -> bool {
        self.details
            .get_untracked()
            .is_some_and(|(group, _)| self.inside.get_untracked() != Some(group))
    }

    fn planned(&self) -> Option<Plan> {
        self.pending.get_untracked().map(|(_, plan)| plan)
    }

    fn plan_once(&self, plan: Plan, wait: Duration) {
        if self.planned() != Some(plan) {
            self.plan(plan, wait);
        }
    }

    fn plan(&self, plan: Plan, wait: Duration) {
        self.cancel();

        let state = *self;
        let timer = set_timeout(wait, move || {
            state.pending.set(None);
            state.carry_out(plan);
        });
        self.pending.set(Some((timer, plan)));
    }

    fn cancel(&self) {
        if let Some((timer, _)) = self.pending.get_untracked() {
            timer.cancel();
            self.pending.set(None);
        }
    }

    fn carry_out(&self, plan: Plan) {
        match plan {
            Plan::Show(zone) => {
                if self.opened.get_untracked().is_none() {
                    self.details.set(Some(zone));
                }
            }
            Plan::Hide(group) => {
                if self
                    .details
                    .get_untracked()
                    .is_some_and(|(g, _)| g == group)
                {
                    self.details.set(None);
                }
            }
            Plan::Close => {
                if self.away() {
                    self.details.set(None);
                }
            }
        }
    }
}

/// A bar by what survives it being made again: its output and its place in
/// the configuration.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BarKey {
    pub output: String,
    pub index: usize,
}

/// The panels the bars can open, for a module to open its own from outside
/// them and close it again. Each bar takes a seat while it lives, says what
/// it shows, and acts on the requests made of it.
#[derive(Clone, Copy)]
pub struct BarPanels {
    seats: RwSignal<Vec<Seat>>,
    /// Where each panel was last opened.
    last: RwSignal<HashMap<Panel, (BarKey, Opened)>>,
    /// The last request, written always, so that one asked twice is seen
    /// twice.
    asked: RwSignal<Option<Request>>,
    next: RwSignal<u64>,
}

/// A bar: each panel it can open, under each zone that opens it, and the
/// one it shows.
#[derive(Clone, Debug, PartialEq)]
struct Seat {
    bar: u64,
    key: BarKey,
    opens: Vec<Opened>,
    shows: Option<Opened>,
}

impl Seat {
    fn first(&self, panel: Panel) -> Option<PanelAt> {
        self.opens
            .iter()
            .find(|opened| opened.panel == panel)
            .map(|opened| PanelAt {
                bar: self.bar,
                opened: *opened,
            })
    }
}

/// A panel under a zone of a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelAt {
    bar: u64,
    opened: Opened,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Open(PanelAt),
    Close(PanelAt),
}

impl BarPanels {
    pub fn new() -> Self {
        Self {
            seats: create_signal(Vec::new()),
            last: create_signal(HashMap::new()),
            asked: create_signal(None),
            next: create_signal(0),
        }
    }

    /// Seats a bar until its scope ends: what it shows is told, and the
    /// requests made of it carried out on its `state`. A panel the user had
    /// open where a request opens one comes back once that one closes.
    fn seat(self, state: State, bar: &Bar, key: BarKey) {
        let id = self.number();
        let opens = opens(bar);
        let replaced = create_signal(None::<Opened>);

        self.seats.update(|seats| {
            seats.push(Seat {
                bar: id,
                key: key.clone(),
                opens,
                shows: None,
            })
        });

        create_effect(move || {
            let shows = state.opened.get();

            self.seats.update(|seats| {
                if let Some(seat) = seats.iter_mut().find(|seat| seat.bar == id) {
                    seat.shows = shows;
                }
            });
            if let Some(opened) = shows {
                self.last.update(|last| {
                    last.insert(opened.panel, (key.clone(), opened));
                });
            }
        });
        create_effect(move || match self.asked.get() {
            Some(Request::Open(at)) if at.bar == id => {
                replaced.set(state.opened.get_untracked());
                state.show(Some(at.opened), true);
            }
            Some(Request::Close(at)) if at.bar == id => {
                let user = replaced.get_untracked();

                replaced.set(None);
                if state.opened.get_untracked() == Some(at.opened) {
                    state.show(user, false);
                }
            }
            _ => {}
        });
        on_cleanup(move || {
            self.seats
                .update(|seats| seats.retain(|seat| seat.bar != id))
        });
    }

    fn number(self) -> u64 {
        let number = self.next.get_untracked();
        self.next.set(number + 1);

        number
    }

    pub fn reachable(self, panel: Panel) -> bool {
        self.seats.with(|seats| {
            seats
                .iter()
                .any(|seat| seat.opens.iter().any(|opened| opened.panel == panel))
        })
    }

    /// Where `panel` shows, in the first bar that shows it.
    pub fn showing(self, panel: Panel) -> Option<PanelAt> {
        self.seats.with(|seats| {
            seats.iter().find_map(|seat| {
                seat.shows
                    .filter(|shows| shows.panel == panel)
                    .map(|opened| PanelAt {
                        bar: seat.bar,
                        opened,
                    })
            })
        })
    }

    pub fn seated(self, at: PanelAt) -> bool {
        self.seats
            .with_untracked(|seats| seats.iter().any(|seat| seat.bar == at.bar))
    }

    /// Opens `panel` and says where: where it was last opened, on the same
    /// output and zone even if the bar was made again since, unless that bar
    /// shows another panel; else under the first zone that opens it in the
    /// first bar that shows none; else in place of the user's panel, which
    /// comes back once it closes.
    pub fn open(self, panel: Panel) -> Option<PanelAt> {
        let last = self.last.with_untracked(|last| last.get(&panel).cloned());
        let at = self.seats.with_untracked(|seats| {
            let remembered = last.and_then(|(key, opened)| {
                seats
                    .iter()
                    .find(|seat| seat.key == key && seat.opens.contains(&opened))
                    .map(|seat| PanelAt {
                        bar: seat.bar,
                        opened,
                    })
            });
            let idle = |at: &PanelAt| {
                seats
                    .iter()
                    .any(|seat| seat.bar == at.bar && seat.shows.is_none())
            };

            remembered
                .filter(idle)
                .or_else(|| {
                    seats
                        .iter()
                        .filter(|seat| seat.shows.is_none())
                        .find_map(|seat| seat.first(panel))
                })
                .or(remembered)
                .or_else(|| seats.iter().find_map(|seat| seat.first(panel)))
        })?;

        self.ask(Request::Open(at));
        Some(at)
    }

    /// Closes the panel at `at`, if it still shows there.
    pub fn close(self, at: PanelAt) {
        self.ask(Request::Close(at));
    }

    fn ask(self, request: Request) {
        self.asked.set_always(Some(request));
    }
}

/// Each panel `bar` opens under each zone that opens it, by itself or
/// through one of its items, in the bar's order.
fn opens(bar: &Bar) -> Vec<Opened> {
    let mut opens: Vec<Opened> = Vec::new();

    for node in bar.nodes().into_iter().filter(|node| node.is_group()) {
        for (zone, at) in node.zones().iter().enumerate() {
            let items = at
                .items
                .iter()
                .chain(&at.details)
                .filter_map(|item| item.open);

            for open in std::iter::once(at.open).chain(items) {
                if let Open::Panel(panel) = open {
                    let opened = Opened {
                        group: node.id,
                        zone,
                        panel,
                    };
                    if !opens.contains(&opened) {
                        opens.push(opened);
                    }
                }
            }
        }
    }

    opens
}

#[derive(Clone)]
struct Ctx {
    state: State,
    modules: Modules,
    refs: Rc<Refs>,
    groups: Rc<HashMap<NodeId, Placed>>,
    position: Position,
    padding: Padding,
    neck: Neck,
    reserved: f32,
}

/// As wide as its module draws it, or its placeholder.
fn panel_width(panel: Panel) -> f32 {
    crate::modules::panel_width(panel).unwrap_or_else(placeholder::panel_width)
}

/// What a panel shows: its module's view, or its placeholder.
fn panel_view(panel: Panel, modules: Modules) -> Container {
    modules
        .panel(panel)
        .unwrap_or_else(|| placeholder::panel(panel))
}

/// Where the middle of `opened`'s panel goes on the screen: under the zone
/// clicked.
fn panel_x(opened: Opened, ctx: &Ctx) -> f32 {
    let zone = ctx.refs.zones[&(opened.group, opened.zone)]
        .layout_rect()
        .get_untracked();
    let screen = ctx.refs.bar.layout_rect().get_untracked().width;
    let width = panel_width(opened.panel);

    // Inside the ends of the shape round the group, when it is wide enough
    // to hold the panel, else inside the bar's.
    let bar = (
        ctx.padding.left.px().max(edge()),
        screen - ctx.padding.right.px().max(edge()),
    );
    let host = host_rect(ctx.groups[&opened.group].group.host, ctx);
    let within = if host.width >= width {
        (host.x.max(bar.0), (host.x + host.width).min(bar.1))
    } else {
        bar
    };

    panel_center(zone, width, within)
}

/// The shift that puts the middle of a box `width` wide at `x`, hung at
/// `place` of what holds it, which spans `holder`.
///
/// A dropdown hangs at the place of its group's list: the end of the group
/// that stays put when an item comes or goes in it, so the panel stays put
/// too.
fn hung_at(place: Place, holder: Rect, x: f32, width: f32) -> f32 {
    match place {
        Place::Start => x - width / 2.0 - holder.x,
        Place::Center => x - (holder.x + holder.width / 2.0),
        Place::End => x + width / 2.0 - (holder.x + holder.width),
    }
}

struct Refs {
    bar: WidgetRef,
    /// Every group, and every other node with a shape.
    nodes: HashMap<NodeId, WidgetRef>,
    zones: HashMap<(NodeId, usize), WidgetRef>,
}

/// The area of the surface that panels and details come out of, as it is at
/// rest.
fn host_rect(host: Host, ctx: &Ctx) -> Rect {
    let rect = |widget: &WidgetRef| widget.layout_rect().get_untracked();

    match host {
        Host::Shape(id) => at_rest(rect(&ctx.refs.nodes[&id]), ctx.position),
        Host::Background | Host::None => {
            let bar = rect(&ctx.refs.bar);
            let (y, _) = ctx.position.near_first(0.0, bar.height - ctx.reserved);

            Rect {
                x: 0.0,
                y,
                width: bar.width,
                height: ctx.reserved,
            }
        }
    }
}

/// A shape as tall as at rest, against the bar's edge: the click that opens a
/// panel closes the details it grows with.
fn at_rest(shape: Rect, position: Position) -> Rect {
    let (grown, _) = position.near_first(0.0, shape.height - group_height());

    Rect {
        y: shape.y + grown,
        height: group_height(),
        ..shape
    }
}

/// Centres the panel under the zone, then shifts it just enough to keep it
/// inside the bounds.
fn panel_center(zone: Rect, width: f32, (low, high): (f32, f32)) -> f32 {
    (zone.x + zone.width / 2.0)
        .min(high - width / 2.0)
        .max(low + width / 2.0)
}

pub fn view(bar: &Bar, key: BarKey) -> Container {
    view_with(bar, key, State::new())
}

fn view_with(bar: &Bar, key: BarKey, state: State) -> Container {
    let surface = expect_context::<SurfaceHandle>();
    provide_context(ClosePanel::new(move || state.close()));
    provide_context(PanelRequested(state.requested.read_only()));
    let open = create_memo(move || state.opened.get().is_some());

    let groups = placed(bar);

    let mut refs = Refs {
        bar: create_widget_ref(),
        nodes: HashMap::new(),
        zones: HashMap::new(),
    };
    for node in bar.nodes() {
        if node.shape || node.is_group() {
            refs.nodes.insert(node.id, create_widget_ref());
        }
    }

    for (&id, placed) in &groups {
        for zone in 0..placed.group.zones().len() {
            refs.zones.insert((id, zone), create_widget_ref());
        }
    }

    let ctx = Ctx {
        state,
        modules: expect_context::<Modules>(),
        refs: Rc::new(refs),
        groups: Rc::new(groups),
        position: bar.position,
        padding: bar.padding,
        neck: Neck::of(bar.gap),
        reserved: reserved(bar) as f32,
    };

    ctx.modules.panels().seat(state, bar, key);
    keyboard_follows(surface, state);

    let backdrop = container()
        .width(fill())
        .height(fill())
        .takes_input(move || open.get())
        .on_click(move || state.close());

    let p = bar.padding;
    let nodes = self::places(bar.places(), true, &ctx);
    let nodes = shaped(nodes, &bar.root, true, &ctx)
        .align_self(bar.position.alignment())
        .padding([p.top.px(), p.right.px(), p.bottom.px(), p.left.px()]);

    container()
        .width(fill())
        .height(fill())
        .widget_ref(ctx.refs.bar)
        .layout(ZStack::new())
        .on_key_down(move |key, _, _| {
            if key == Key::Escape && state.opened.get_untracked().is_some() {
                state.close();
                EventResponse::Handled
            } else {
                EventResponse::Ignored
            }
        })
        .child(backdrop)
        .child((bar.background == Background::Solid).then(|| background(&ctx)))
        .child(nodes)
}

/// Adds to `holder` the open panel, if `opens_here` says it comes out of
/// `holder`. It is added first, so the shape added after it covers it.
///
/// Unless `outline` is `Own`, the shapes in `holder` merge into one, reaching
/// as far as the bar's gap says (see `Neck`).
fn hosting(
    holder: Container,
    outline: Outline,
    ctx: &Ctx,
    opens_here: impl Fn(&Opened) -> bool + 'static,
    panel: impl Fn(Opened) -> Container + 'static,
) -> Container {
    let state = ctx.state;
    let open = create_memo(move || state.opened.get().filter(|opened| opens_here(opened)));

    let reach = ctx.neck.reach;
    let holder = match outline {
        Outline::Own => holder,
        Outline::Shared => island::edge(holder.merge_children(reach)),
        Outline::Members => holder.merge_children(reach),
    };

    holder.children(keyed(
        move || open.get().into_iter().collect::<Vec<_>>(),
        |opened| (opened.group, opened.zone, opened.panel),
        move |opened| panel(opened).out_of_flow(true),
    ))
}

/// Adds to `holder` the details shown, if `shows_here` says they come out of
/// `holder`: a small shape coming out of `host`, one for each list of nodes.
fn hosting_details(
    holder: Container,
    outline: Outline,
    ctx: &Ctx,
    shows_here: impl Fn(NodeId, &Placed) -> bool + 'static,
    host: impl Fn() -> Rect + 'static,
) -> Container {
    let (state, groups) = (ctx.state, ctx.groups.clone());

    let shown = create_memo(move || {
        state
            .details
            .get()
            .filter(|&(group, _)| shows_here(group, &groups[&group]))
    });

    let groups = ctx.groups.clone();
    let list = create_memo(move || shown.get().map(|(group, _)| groups[&group].list));

    let place = ctx.clone();
    holder.children(keyed(
        move || list.get().into_iter().collect::<Vec<_>>(),
        |&list| list,
        move |_| group::split_details(shown, host(), outline, &place).out_of_flow(true),
    ))
}

/// `holder` as what the panels and details of the groups `host` takes come
/// out of.
fn hosts(holder: Container, host: Host, outline: Outline, ctx: &Ctx) -> Container {
    let (place, groups) = (ctx.clone(), ctx.groups.clone());
    let holder = hosting(
        holder,
        outline,
        ctx,
        move |opened| groups[&opened.group].opens_from() == host,
        move |opened| group::split_off(opened, host, outline, &place),
    );

    let place = ctx.clone();
    hosting_details(
        holder,
        outline,
        ctx,
        move |_, placed| placed.group.host == host,
        move || host_rect(host, &place),
    )
}

/// How the shapes in a holder are outlined.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outline {
    /// Each its own: they don't merge.
    Own,
    /// One, round the shapes merged: its border and its shadow, which the
    /// shapes then cast none of.
    Shared,
    /// The borders of the shapes merged that have one, fading out along the
    /// necks.
    Members,
}

impl Outline {
    fn when(merges: bool, outline: Outline) -> Outline {
        if merges { outline } else { Outline::Own }
    }
}

/// Draws the bar's solid background, from edge to edge. The panels and
/// details of the groups with no shape come out of it.
fn background(ctx: &Ctx) -> Container {
    let merges = ctx
        .groups
        .values()
        .any(|placed| placed.group.host == Host::Background);

    // No border of its own: the panels and details that come out of it have
    // theirs, which fade out along the necks.
    let paint = island::paint(container())
        .width(fill())
        .height(ctx.reserved);

    // As tall as the strip, so what comes out of it hangs from its edge, and
    // with the surface's room for it.
    let start = ctx.position.at(Place::Start);
    let layer = container()
        .width(fill())
        .align_self(start)
        .layout(ZStack::new().align(start));

    hosts(
        layer,
        Host::Background,
        Outline::when(merges, Outline::Members),
        ctx,
    )
    .child(paint)
}

impl Place {
    fn main(self) -> MainAlignment {
        match self {
            Place::Start => MainAlignment::Start,
            Place::Center => MainAlignment::Center,
            Place::End => MainAlignment::End,
        }
    }

    /// The ends have room to fill; the centre's is its content's.
    fn fills(self) -> bool {
        self != Place::Center
    }
}

/// The three places side by side. `wide`: as wide as the room there is, the
/// centre in its middle (see `PlacesLayout`); else one after the other.
fn places(places: &[Vec<Node>; 3], wide: bool, ctx: &Ctx) -> Container {
    let lists: Vec<Container> = Place::ALL
        .into_iter()
        .zip(places)
        .map(|(place, nodes)| {
            let list = list(nodes, place, ctx);
            if wide && place.fills() {
                list.width(fill())
            } else {
                list
            }
        })
        .collect();

    let row = if wide {
        container().width(fill()).layout(places::PlacesLayout {
            spacing: size::S2.px(),
            cross: ctx.position.cross(),
        })
    } else {
        container().layout(
            Flex::row()
                .spacing(size::S2.px())
                .cross_alignment(ctx.position.cross()),
        )
    };

    row.children(lists)
}

fn list(nodes: &[Node], place: Place, ctx: &Ctx) -> Container {
    container()
        .layout(
            Flex::row()
                .spacing(size::S2.px())
                .main_alignment(place.main())
                .cross_alignment(ctx.position.cross()),
        )
        .children(
            nodes
                .iter()
                .map(|node| self::node(node, place, ctx))
                .collect::<Vec<_>>(),
        )
}

fn node(node: &Node, place: Place, ctx: &Ctx) -> Container {
    let wide = place.fills();
    let (content, wide) = match &node.holds {
        Holds::Zones(_) => return group::view(node.id, ctx),
        Holds::Nodes(nodes) => (list(nodes, place, ctx), false),
        Holds::Placed(places) => (self::places(places, wide, ctx), wide),
    };

    shaped(content, node, wide, ctx)
}

fn shaped(content: Container, node: &Node, wide: bool, ctx: &Ctx) -> Container {
    if node.shape {
        node_shape(content, node.id, wide, ctx)
    } else {
        content
    }
}

fn node_shape(content: Container, id: NodeId, wide: bool, ctx: &Ctx) -> Container {
    let shape_ref = ctx.refs.nodes[&id];

    // Not eased: it takes the width of what it holds, which is eased already.
    let shape = island::paint(container())
        .widget_ref(shape_ref)
        .width(if wide { fill() } else { natural() })
        .height(natural())
        .padding([0.0, size::S1.px()])
        .corners(group_corners())
        .child(content);

    let holder = container().layout(ZStack::new().align(ctx.position.alignment()));
    let holder = if wide { holder.width(fill()) } else { holder };

    hosts(holder, Host::Shape(id), Outline::Shared, ctx).child(shape)
}

/// An open panel takes the keyboard, at once if the user opened it; one a
/// module opened by itself only once clicked, as the user may be typing
/// elsewhere.
fn keyboard_follows(surface: SurfaceHandle, state: State) {
    let interactivity = create_memo(move || match state.opened.get() {
        Some(_) if state.requested.get() => KeyboardInteractivity::OnDemand,
        Some(_) => KeyboardInteractivity::Exclusive,
        None => KeyboardInteractivity::None,
    });

    create_effect(move || surface.set_keyboard_interactivity(interactivity.get()));
}

#[cfg(test)]
mod tests {
    use guido::prelude::Rect;
    use guido::reactive::__internal::{dispose_owner, with_owner};
    use styletto::foundations::tokens::size;
    use styletto::provide_ui;
    use styletto::ui::{Density, Ui};

    use super::{Neck, at_rest, group_height};
    use crate::config::Position;

    #[test]
    fn a_shape_at_rest_keeps_the_end_against_the_bar() {
        let ((), scope) = with_owner(|| {
            provide_ui(Ui::default());
            let grown = Rect {
                x: 5.0,
                y: 10.0,
                width: 200.0,
                height: group_height() + 40.0,
            };

            let top = at_rest(grown, Position::Top);
            assert_eq!(
                (top.x, top.y, top.width, top.height),
                (5.0, 10.0, 200.0, group_height())
            );

            let bottom = at_rest(grown, Position::Bottom);
            assert_eq!(bottom.y, 50.0);
            assert_eq!(bottom.height, group_height());
        });
        dispose_owner(scope);
    }

    #[test]
    fn a_gap_below_s4_keeps_a_neck_and_one_from_s4_breaks_it() {
        for density in [Density::Compact, Density::Default, Density::Comfortable] {
            let ((), scope) = with_owner(|| {
                provide_ui(Ui::default().with_density(density));

                for gap in [size::S0, size::S0_5, size::S1, size::S2, size::S3] {
                    let neck = Neck::of(gap);
                    assert!(neck.joined(neck.panel), "{gap:?} at {density:?}");
                    assert!(neck.joined(neck.details), "{gap:?} at {density:?}");
                }
                for gap in [size::S4, size::S6, size::S8, size::S10] {
                    let neck = Neck::of(gap);
                    assert!(!neck.joined(neck.panel), "{gap:?} at {density:?}");
                    assert!(!neck.joined(neck.details), "{gap:?} at {density:?}");
                }
            });
            dispose_owner(scope);
        }
    }
}
