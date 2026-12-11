use crate::{
    outputs::Outputs,
    services::{
        ReadOnlyService, ServiceEvent,
        compositor::{CompositorService, CompositorState, CompositorWindow},
    },
    theme::{lerp_color, use_theme},
};
use iced::{
    Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Subscription, SurfaceId,
    Theme, border,
    mouse::Cursor,
    widget::{
        canvas,
        canvas::{Geometry, Path, Program, Stroke, path},
        container,
    },
};
use std::collections::{BTreeMap, HashMap};

// Target minimap size in pixels; the layout is scaled to fit within it.
// MIN_TILE is enforced during layout, so a workspace with enough tiny tiles
// grows the canvas past the target rather than overlapping tiles. The growth
// is linear (MIN_TILE per stacked tile), so from 14 windows in one column the
// canvas exceeds the bar's content height and gets clipped.
const MAX_H: f32 = 16.0;
const MAX_W: f32 = 80.0;
const MIN_TILE: f32 = 2.0;
// Gap carved out of a tile's edge where it abuts a neighbour, so adjacent
// same-colour tiles don't merge into one block.
const TILE_GAP: f32 = 1.0;
// Column bottoms closer than this are drawn as one edge: tile sizes leave out
// the compositor's gaps between stacked windows, so a stacked column comes out
// a little shorter than a single-window one.
const EDGE_SLACK: f32 = 1.0;
// Width of the tab strip drawn along the left edge of a tabbed tile, mirroring
// niri's tab indicator. The tile body sits TILE_GAP to its right.
const TAB_STRIP_W: f32 = 2.0;
// The viewport's outline is drawn outside its columns, which keep the full
// height: a view shorter than its columns would read as if niri scrolled them
// vertically.
const VIEWPORT_STROKE_W: f32 = 1.0;
// Background-coloured ring around a floating window, parting it from what's
// beneath.
const FLOATING_GAP: f32 = 1.0;
const FLOATING_RADIUS: f32 = 1.0;
const FLOATING_MIN: Size = Size::new(4.0, 3.0);

/// An axis-aligned rectangle `(x, y, w, h)` in some 2D space.
type Rect = (f32, f32, f32, f32);

#[derive(Debug, Clone)]
pub enum Message {
    ServiceEvent(ServiceEvent<CompositorService>),
    /// The theme may have changed: drop the cached geometry so tiles are
    /// redrawn in the new colours.
    ConfigReloaded,
}

/// A workspace's minimap together with its tessellated geometry.
struct WorkspaceMinimap {
    canvas: MinimapCanvas,
    cache: canvas::Cache,
}

pub struct Minimap {
    service: Option<CompositorService>,
    // One entry per workspace shown on some output, rebuilt in update() on
    // compositor events; view() only hands out references, so no layout work
    // happens per render pass. Bars showing the same workspace share an entry.
    minimaps: HashMap<i32, WorkspaceMinimap>,
}

impl Minimap {
    pub fn new() -> Self {
        Self {
            service: None,
            minimaps: HashMap::new(),
        }
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::ServiceEvent(event) => match event {
                ServiceEvent::Init(service) => {
                    self.service = Some(service);
                    self.rebuild();
                }
                ServiceEvent::Update(event) => {
                    if let Some(service) = &mut self.service {
                        service.update(event);
                        self.rebuild();
                    }
                }
                _ => {}
            },
            Message::ConfigReloaded => {
                for minimap in self.minimaps.values() {
                    minimap.cache.clear();
                }
            }
        }
    }

    fn rebuild(&mut self) {
        self.minimaps = self
            .service
            .as_ref()
            .map(|service| build_minimaps(service))
            .unwrap_or_default();
    }

    pub fn view(&self, id: SurfaceId, outputs: &Outputs) -> Option<Element<'_, Message>> {
        let service = self.service.as_ref()?;
        let ws_id = shown_workspace(service, outputs.get_monitor_name(id))?;
        let minimap = self.minimaps.get(&ws_id)?;
        let (w, h) = (minimap.canvas.width, minimap.canvas.height);
        Some(
            container(
                canvas(MinimapProgram {
                    canvas: &minimap.canvas,
                    cache: &minimap.cache,
                })
                .width(Length::Fixed(w))
                .height(Length::Fixed(h)),
            )
            .align_y(Alignment::Center)
            .into(),
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        CompositorService::subscribe().map(Message::ServiceEvent)
    }
}

/// The workspace a bar on `monitor_name` shows: that monitor's active
/// workspace, or the focused one when the compositor doesn't know the output.
fn shown_workspace(state: &CompositorState, monitor_name: Option<&str>) -> Option<i32> {
    monitor_name
        .and_then(|name| state.monitors.iter().find(|m| m.name == name))
        .map(|m| m.active_workspace_id)
        .or(state.focused_workspace_id)
}

/// Build a minimap for every workspace some bar can show (see
/// [`shown_workspace`]), skipping workspaces with nothing to draw.
fn build_minimaps(state: &CompositorState) -> HashMap<i32, WorkspaceMinimap> {
    let mut minimaps = HashMap::new();
    let shown = state
        .monitors
        .iter()
        .map(|m| m.active_workspace_id)
        .chain(state.focused_workspace_id);
    for ws_id in shown {
        if minimaps.contains_key(&ws_id) {
            continue;
        }
        let windows: Vec<&CompositorWindow> = state
            .windows
            .iter()
            .filter(|w| w.workspace_id == Some(ws_id))
            .collect();
        if let Some(canvas) = build_canvas(&windows, viewport_rect(state, ws_id)) {
            minimaps.insert(
                ws_id,
                WorkspaceMinimap {
                    canvas,
                    cache: canvas::Cache::new(),
                },
            );
        }
    }
    minimaps
}

/// The output's on-screen viewport, in workspace-layout coordinates:
/// `(view_point.x, view_point.y, width, height)`. `None` unless the
/// compositor exposes both the view point and the monitor's logical size.
fn viewport_rect(state: &CompositorState, ws_id: i32) -> Option<Rect> {
    let ws = state.workspaces.iter().find(|w| w.id == ws_id)?;
    let mon = state.monitors.iter().find(|m| m.name == ws.monitor)?;
    let (px, py) = mon.view_point?;
    let (w, h) = mon.logical_size?;
    Some((px, py, w as f32, h as f32))
}

#[derive(Debug, Clone, Copy)]
enum TileRole {
    Normal,
    Focused,
    Urgent,
}

fn role_of(w: &CompositorWindow) -> TileRole {
    if w.is_focused {
        TileRole::Focused
    } else if w.is_urgent {
        TileRole::Urgent
    } else {
        TileRole::Normal
    }
}

fn tile_color(role: TileRole, theme: &Theme) -> Color {
    match role {
        TileRole::Focused => theme.palette().primary,
        TileRole::Urgent => theme.palette().danger,
        TileRole::Normal => theme.extended_palette().background.strong.color,
    }
}

/// Lighter than a tile, so an unfocused floating window stands out over one.
fn floating_color(role: TileRole, theme: &Theme) -> Color {
    match role {
        TileRole::Normal => lerp_color(tile_color(role, theme), theme.palette().text, 0.35),
        role => tile_color(role, theme),
    }
}

#[derive(Debug, Clone, Copy)]
enum Shape {
    /// Tiled window: a filled rectangle, inset on sides with a neighbour.
    Tile,
    /// Floating window placed in the layout: filled rectangle with a halo,
    /// drawn on top of the tiling.
    Floating,
}

#[derive(Debug, Clone)]
struct CanvasTile {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    inset_r: f32,
    inset_b: f32,
    outer: Corners,
    role: TileRole,
    /// Roles of the tabs, top to bottom, when this tile is a tabbed slot;
    /// empty otherwise.
    tabs: Vec<TileRole>,
    shape: Shape,
}

impl CanvasTile {
    /// How far the tile's drawing reaches past its rect: a floating window's
    /// halo.
    fn halo(&self) -> f32 {
        match self.shape {
            Shape::Floating => FLOATING_GAP,
            Shape::Tile => 0.0,
        }
    }
}

/// The corners of a tile that lie on the minimap's outline, in the order
/// top-left, top-right, bottom-right, bottom-left.
type Corners = [bool; 4];

/// A fully positioned minimap, in canvas (post-scale) pixel coordinates.
struct MinimapCanvas {
    tiles: Vec<CanvasTile>,
    viewport: Option<Rect>,
    width: f32,
    height: f32,
}

struct MinimapProgram<'a> {
    canvas: &'a MinimapCanvas,
    cache: &'a canvas::Cache,
}

impl<Message> Program<Message> for MinimapProgram<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        // The geometry is cached until the compositor state changes or the
        // config is reloaded (update() rebuilds or clears the cache).
        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            // Tiled windows. Insets shrink a tile only on sides with a
            // neighbour, so adjacent tiles stay separated while outer edges
            // stay flush. Tile sizes are already >= MIN_TILE from layout, so
            // the inset leaves at least a sliver visible.
            // Capped at the strip's width, so on a tabbed tile the rounding
            // stays within the strip and doesn't swallow the first and last tab.
            let radius = use_theme(|t| t.radius.sm).min(TAB_STRIP_W);
            for t in &self.canvas.tiles {
                if !matches!(t.shape, Shape::Tile) {
                    continue;
                }
                let origin = Point::new(t.x, t.y);
                let size = Size::new(t.w - t.inset_r, t.h - t.inset_b);
                if fits_tab_strip(size, t.tabs.len()) {
                    // The strip and the body split the tile's rounded
                    // outline, TILE_GAP apart.
                    let tile = Rectangle::new(origin, size);
                    let r = clamp_radius(radius, size);
                    let body_dx = TAB_STRIP_W + TILE_GAP;
                    let body = Rectangle::new(
                        Point::new(origin.x + body_dx, origin.y),
                        Size::new(size.width - body_dx, size.height),
                    );
                    frame.fill(
                        &Path::new(|b| outline_within(b, tile, t.outer, r, body)),
                        tile_color(t.role, theme),
                    );
                    for (segment, role) in tab_segments(tile, t.tabs.len()).zip(&t.tabs) {
                        frame.fill(
                            &Path::new(|b| outline_within(b, tile, t.outer, r, segment)),
                            tile_color(*role, theme),
                        );
                    }
                } else {
                    // Too small for a strip: the body carries what it would show.
                    let r = clamp_radius(radius, size);
                    frame.fill(
                        &Path::new(|b| rounded_rect(b, origin, size, t.outer, r)),
                        tile_color(role_without_strip(t.role, &t.tabs), theme),
                    );
                }
            }

            // Floating windows over the tiles, bottom to top, each parted from
            // what's beneath it by a gap. The gap is painted only over shapes
            // already drawn, so over empty space it shows nothing.
            let gap = theme.palette().background;
            let mut beneath: Vec<Rectangle> = self
                .canvas
                .tiles
                .iter()
                .filter(|t| matches!(t.shape, Shape::Tile))
                .map(|t| {
                    Rectangle::new(
                        Point::new(t.x, t.y),
                        Size::new(t.w - t.inset_r, t.h - t.inset_b),
                    )
                })
                .collect();
            for t in &self.canvas.tiles {
                if !matches!(t.shape, Shape::Floating) {
                    continue;
                }
                let size = Size::new(t.w, t.h);
                let r = clamp_radius(FLOATING_RADIUS, size);
                let ring_origin = Point::new(t.x - FLOATING_GAP, t.y - FLOATING_GAP);
                let ring_size = Size::new(t.w + 2.0 * FLOATING_GAP, t.h + 2.0 * FLOATING_GAP);
                let ring = Rectangle::new(ring_origin, ring_size);
                for under in &beneath {
                    if let Some(clip) = under.intersection(&ring) {
                        frame.fill(
                            &Path::new(|b| {
                                outline_within(b, ring, t.outer, r + FLOATING_GAP, clip);
                            }),
                            gap,
                        );
                    }
                }
                frame.fill(
                    &Path::new(|b| rounded_rect(b, Point::new(t.x, t.y), size, t.outer, r)),
                    floating_color(t.role, theme),
                );
                beneath.push(Rectangle::new(Point::new(t.x, t.y), size));
            }

            // The viewport's outline on top, just outside the area it shows.
            // A stroke is centred on its path, so the path runs half a stroke
            // out.
            if let Some((vx, vy, vw, vh)) = self.canvas.viewport {
                let half = VIEWPORT_STROKE_W / 2.0;
                let size = Size::new(vw + VIEWPORT_STROKE_W, vh + VIEWPORT_STROKE_W);
                let r = clamp_radius(radius - half, size);
                let path = Path::new(|b| {
                    rounded_rect(b, Point::new(vx - half, vy - half), size, [true; 4], r);
                });
                frame.stroke(
                    &path,
                    Stroke::default()
                        .with_width(VIEWPORT_STROKE_W)
                        .with_color(theme.palette().text),
                );
            }
        });

        vec![geometry]
    }
}

/// Role of a tile's body when it's drawn without the strip of its `tabs`
/// (empty for an untabbed tile). The strip is what shows an urgent tab of an
/// unfocused tabbed tile, so without it the body turns urgent instead;
/// focus still takes precedence, as for a single window.
fn role_without_strip(role: TileRole, tabs: &[TileRole]) -> TileRole {
    match role {
        TileRole::Normal if tabs.iter().any(|r| matches!(r, TileRole::Urgent)) => TileRole::Urgent,
        role => role,
    }
}

/// Whether a tile of `size` with `tabs` tabs gets a tab strip: it must be
/// tabbed, keep a body beside the strip and have a pixel per tab.
fn fits_tab_strip(size: Size, tabs: usize) -> bool {
    tabs > 0 && size.width >= TAB_STRIP_W + TILE_GAP + MIN_TILE && size.height >= tabs as f32
}

/// The tab strip's segments on the left edge of `tile`, top to bottom,
/// separated by TILE_GAP when there is room for it.
fn tab_segments(tile: Rectangle, tabs: usize) -> impl Iterator<Item = Rectangle> {
    let n = tabs as f32;
    let gap = if tile.height - (n - 1.0) * TILE_GAP >= n {
        TILE_GAP
    } else {
        0.0
    };
    let seg_h = (tile.height - (n - 1.0) * gap) / n;
    (0..tabs).map(move |i| {
        Rectangle::new(
            Point::new(tile.x, tile.y + i as f32 * (seg_h + gap)),
            Size::new(TAB_STRIP_W, seg_h),
        )
    })
}

/// Add to `b` the part of `tile`, rounded at `corners` by `radius`, that lies
/// within `clip`, so the pieces of a tile follow its outline. The rounded
/// corners are approximated by line segments.
fn outline_within(
    b: &mut path::Builder,
    tile: Rectangle,
    corners: Corners,
    radius: f32,
    clip: Rectangle,
) {
    const ARC_STEPS: usize = 8;
    let [tl, tr, br, bl] = corners;
    let (left, right) = (tile.x, tile.x + tile.width);
    // How far a rounded corner pulls the edge in, `dx` from the tile's side.
    let sag = |rounded: bool, dx: f32| {
        if rounded && dx < radius {
            radius - (radius * radius - (radius - dx).powi(2)).max(0.0).sqrt()
        } else {
            0.0
        }
    };
    let top = |x: f32| (tile.y + sag(tl, x - left).max(sag(tr, right - x))).max(clip.y);
    let bottom = |x: f32| {
        let edge = tile.y + tile.height - sag(bl, x - left).max(sag(br, right - x));
        edge.min(clip.y + clip.height).max(top(x))
    };

    let (x0, x1) = (clip.x, clip.x + clip.width);
    let mut xs = vec![x0, x1];
    for k in 0..=ARC_STEPS {
        let d = radius * k as f32 / ARC_STEPS as f32;
        xs.extend([left + d, right - d]);
    }
    xs.retain(|x| (x0..=x1).contains(x));
    xs.sort_by(f32::total_cmp);
    xs.dedup();

    b.move_to(Point::new(xs[0], top(xs[0])));
    for &x in &xs[1..] {
        b.line_to(Point::new(x, top(x)));
    }
    for &x in xs.iter().rev() {
        b.line_to(Point::new(x, bottom(x)));
    }
    b.close();
}

/// Clamp a corner radius so the rounding fits a rectangle of `size`.
fn clamp_radius(radius: f32, size: Size) -> f32 {
    radius.min(size.width / 2.0).min(size.height / 2.0)
}

/// Add a rectangle to `b`, rounding the given corners with `radius`.
fn rounded_rect(b: &mut path::Builder, origin: Point, size: Size, corners: Corners, radius: f32) {
    let [tl, tr, br, bl] = corners.map(|c| if c { radius } else { 0.0 });
    b.rounded_rectangle(
        origin,
        size,
        border::Radius {
            top_left: tl,
            top_right: tr,
            bottom_right: br,
            bottom_left: bl,
        },
    );
}

/// A tile placed by [`layout_tiled`], with adjacency known by construction:
/// a tile has a neighbour below unless it is the last in its column, and a
/// neighbour to the right iff the next column reaches below the tile's top
/// edge (all columns share it).
struct PlacedTile<'a> {
    rect: Rect,
    /// The tile's window, or every tab (top to bottom) of a tabbed slot.
    wins: Vec<&'a CompositorWindow>,
    neighbor_right: bool,
    neighbor_below: bool,
    outer: Corners,
}

impl PlacedTile<'_> {
    fn is_tabbed(&self) -> bool {
        self.wins.len() > 1
    }

    /// Role of the tile body. Which tab of an unfocused tabbed slot is
    /// visible isn't known, so only focus colours a tabbed body; urgency
    /// shows on the tab strip instead.
    fn role(&self) -> TileRole {
        match self.wins.as_slice() {
            [w] => role_of(w),
            tabs if tabs.iter().any(|w| w.is_focused) => TileRole::Focused,
            _ => TileRole::Normal,
        }
    }
}

/// Lay tiled windows out left to right by column, top to bottom within a
/// column, with positions derived from the grid index. Sizes are multiplied
/// by `scale` and clamped to `min_size` before positions accumulate, so a
/// clamped tile pushes its neighbours along instead of overlapping them.
/// Tabs sharing a slot become a single tile carrying all of them.
fn layout_tiled<'a>(
    tiled: &[&'a CompositorWindow],
    scale: f32,
    min_size: f32,
) -> Vec<PlacedTile<'a>> {
    let mut by_col: BTreeMap<u32, Vec<&CompositorWindow>> = BTreeMap::new();
    for w in tiled {
        let (col, _) = w.tile_position.unwrap_or((0, 0));
        by_col.entry(col).or_default().push(w);
    }
    for tiles in by_col.values_mut() {
        tiles.sort_by_key(|w| (w.tile_position.map(|(_, r)| r).unwrap_or(0), w.tab_index));
    }
    // Group each column into slots. Only tabs share a slot, so windows that
    // merely collide on a position (e.g. both missing one) stay separate.
    let cols: Vec<Vec<Vec<&CompositorWindow>>> = by_col
        .into_values()
        .map(|tiles| {
            let mut slots: Vec<Vec<&CompositorWindow>> = Vec::new();
            for w in tiles {
                match slots.last_mut() {
                    Some(slot)
                        if w.tab_index.is_some()
                            && slot[0].tab_index.is_some()
                            && slot[0].tile_position == w.tile_position =>
                    {
                        slot.push(w)
                    }
                    _ => slots.push(vec![w]),
                }
            }
            slots
        })
        .collect();

    // A tabbed tile is as tall as its tallest tab; they should all match.
    let tile_h = |wins: &[&CompositorWindow]| {
        let h = wins.iter().map(|w| w.tile_height).fold(0.0_f32, f32::max);
        (h.max(1.0) * scale).max(min_size)
    };
    let col_heights: Vec<f32> = cols
        .iter()
        .map(|tiles| tiles.iter().map(|wins| tile_h(wins)).sum())
        .collect();

    let mut placed = Vec::new();
    let mut x = 0.0_f32;
    for (i, tiles) in cols.iter().enumerate() {
        let col_w = (tiles
            .iter()
            .flatten()
            .map(|w| w.tile_width)
            .fold(0.0_f32, f32::max)
            .max(1.0)
            * scale)
            .max(min_size);
        let col_h = col_heights[i];
        let prev_col_h = i.checked_sub(1).map_or(0.0, |p| col_heights[p]);
        let next_col_h = col_heights.get(i + 1).copied().unwrap_or(0.0);
        let mut y = 0.0_f32;
        for (j, wins) in tiles.iter().enumerate() {
            let h = tile_h(wins);
            let (top, bottom) = (j == 0, j + 1 == tiles.len());
            placed.push(PlacedTile {
                rect: (x, y, col_w, h),
                wins: wins.clone(),
                neighbor_right: next_col_h > y,
                neighbor_below: !bottom,
                outer: [
                    top && i == 0,
                    top && i + 1 == cols.len(),
                    bottom && next_col_h < col_h - EDGE_SLACK,
                    bottom && prev_col_h < col_h - EDGE_SLACK,
                ],
            });
            y += h;
        }
        x += col_w;
    }
    placed
}

/// Build the minimap in one workspace-layout coordinate space: tiled windows
/// from their grid index, floating windows from their absolute `floating_pos`,
/// and the output's viewport drawn as an outline around the area it shows.
/// Returns `None` only when there are neither windows nor a viewport to draw.
fn build_canvas(windows: &[&CompositorWindow], viewport: Option<Rect>) -> Option<MinimapCanvas> {
    let tiled: Vec<&CompositorWindow> =
        windows.iter().copied().filter(|w| !w.is_floating).collect();

    // Measuring pass in layout space (no clamp), used only to pick the scale
    // and the bounding box; the real tiled pass below re-flows in canvas
    // space where MIN_TILE is enforced.
    let measured = layout_tiled(&tiled, 1.0, 0.0);

    // Floating windows stay in layout space: they are placed absolutely, not
    // packed, so they scale directly and take no part in the re-flow.
    let floating: Vec<(Rect, TileRole)> = windows
        .iter()
        .copied()
        .filter(|w| w.is_floating)
        .filter_map(|w| {
            w.floating_pos
                .map(|(x, y)| ((x, y, w.tile_width, w.tile_height), role_of(w)))
        })
        .collect();

    // Nothing to draw only when there are no windows and no viewport; an empty
    // workspace still shows its viewport rectangle.
    if measured.is_empty() && floating.is_empty() && viewport.is_none() {
        return None;
    }

    // Vertically the map spans the columns, which fill the view's height
    // between its gaps and bars, or the view itself on an empty layout.
    let span = |rects: &mut dyn Iterator<Item = Rect>| {
        rects.fold((f32::MAX, f32::MIN), |(lo, hi), (_, y, _, h)| {
            (lo.min(y), hi.max(y + h))
        })
    };
    let (top, bottom) = if !measured.is_empty() {
        span(&mut measured.iter().map(|t| t.rect))
    } else if let Some(v) = viewport {
        span(&mut std::iter::once(v))
    } else {
        span(&mut floating.iter().map(|(r, _)| *r))
    };

    let mut xs: Vec<Rect> = measured.iter().map(|t| t.rect).collect();
    xs.extend(floating.iter().map(|(r, _)| *r));
    xs.extend(viewport);
    let min_x = xs.iter().map(|r| r.0).fold(f32::MAX, f32::min);
    let max_x = xs.iter().map(|r| r.0 + r.2).fold(f32::MIN, f32::max);
    let layout_w = (max_x - min_x).max(1.0);
    let layout_h = (bottom - top).max(1.0);
    let scale = (MAX_H / layout_h).min(MAX_W / layout_w);

    // Tiled pass in canvas space. The tiled grid's layout origin is x = 0,
    // which lands at -min_x * scale on the canvas. While MIN_TILE clamping is
    // inactive the re-flowed positions match the scaled layout exactly, so
    // tiles stay aligned with the viewport and floating windows; once it
    // engages, tiles shift rather than overlap.
    let dx = -min_x * scale;
    let placed = layout_tiled(&tiled, scale, MIN_TILE);

    let mut tiles: Vec<CanvasTile> = placed
        .iter()
        .map(|t| {
            let (x, y, w, h) = t.rect;
            CanvasTile {
                x: x + dx,
                y,
                w,
                h,
                inset_r: if t.neighbor_right { TILE_GAP } else { 0.0 },
                inset_b: if t.neighbor_below { TILE_GAP } else { 0.0 },
                outer: t.outer,
                role: t.role(),
                tabs: if t.is_tabbed() {
                    t.wins.iter().map(|w| role_of(w)).collect()
                } else {
                    Vec::new()
                },
                shape: Shape::Tile,
            }
        })
        .collect();

    // The span in canvas space, as tall as the re-flowed columns.
    let span_h = tiles
        .iter()
        .map(|t| t.y + t.h)
        .fold(layout_h * scale, f32::max);

    // Floating windows are kept within the span, where the view's outline
    // doesn't cover them.
    tiles.extend(floating.iter().map(|&((x, y, w, h), role)| {
        let h = (h * scale).max(FLOATING_MIN.height).min(span_h);
        CanvasTile {
            x: x * scale + dx,
            y: ((y - top) * scale).clamp(0.0, span_h - h),
            w: (w * scale).max(FLOATING_MIN.width),
            h,
            inset_r: 0.0,
            inset_b: 0.0,
            // A floating window is a shape of its own: every corner is outer.
            outer: [true; 4],
            role,
            tabs: Vec::new(),
            shape: Shape::Floating,
        }
    }));

    let viewport = viewport.map(|(x, _, w, _)| (x * scale + dx, 0.0, w * scale, span_h));

    // Floating rings and the view's outline reach past their rects, so shift
    // everything right and down as far as they stick out over the top or left
    // edge.
    let reach = VIEWPORT_STROKE_W;
    let (shift_x, shift_y) = tiles
        .iter()
        .map(|t| (t.x, t.y, t.halo()))
        .chain(viewport.map(|(x, y, _, _)| (x, y, reach)))
        .fold((0.0_f32, 0.0_f32), |(sx, sy), (x, y, out)| {
            (sx.max(out - x), sy.max(out - y))
        });
    for t in &mut tiles {
        t.x += shift_x;
        t.y += shift_y;
    }
    let viewport = viewport.map(|(x, y, w, h)| (x + shift_x, y + shift_y, w, h));

    // Canvas extent from what's actually drawn, rings and outline included,
    // since the MIN_TILE re-flow can exceed the scaled layout size.
    let (width, height) = tiles
        .iter()
        .map(|t| (t.x + t.w, t.y + t.h, t.halo()))
        .chain(viewport.map(|(x, y, w, h)| (x + w, y + h, reach)))
        .fold((1.0_f32, 1.0_f32), |(w, h), (r, b, out)| {
            (w.max(r + out), h.max(b + out))
        });

    Some(MinimapCanvas {
        tiles,
        viewport,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::compositor::types::CompositorMonitor;

    fn win(id: u64, col: u32, row: u32, w: f32, h: f32) -> CompositorWindow {
        CompositorWindow {
            id,
            workspace_id: Some(1),
            is_focused: false,
            is_floating: false,
            is_urgent: false,
            tile_position: Some((col, row)),
            tile_width: w,
            tile_height: h,
            tab_index: None,
            floating_pos: None,
        }
    }

    fn layout(windows: &[CompositorWindow], scale: f32, min_size: f32) -> Vec<PlacedTile<'_>> {
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        layout_tiled(&refs, scale, min_size)
    }

    #[test]
    fn grid_positions_follow_cumulative_sizes() {
        let windows = [
            win(1, 0, 0, 100.0, 200.0),
            win(2, 0, 1, 100.0, 100.0),
            win(3, 1, 0, 50.0, 300.0),
        ];
        let placed = layout(&windows, 1.0, 0.0);

        assert_eq!(placed.len(), 3);
        assert_eq!(placed[0].rect, (0.0, 0.0, 100.0, 200.0));
        assert_eq!(placed[1].rect, (0.0, 200.0, 100.0, 100.0));
        assert_eq!(placed[2].rect, (100.0, 0.0, 50.0, 300.0));
    }

    #[test]
    fn neighbor_flags_follow_adjacency() {
        // Column 1 is shorter (150) than column 0's second tile's top (200),
        // so that tile has no right-hand neighbour while the first one does.
        let windows = [
            win(1, 0, 0, 100.0, 200.0),
            win(2, 0, 1, 100.0, 100.0),
            win(3, 1, 0, 50.0, 150.0),
        ];
        let placed = layout(&windows, 1.0, 0.0);

        assert!(placed[0].neighbor_right);
        assert!(placed[0].neighbor_below);
        assert!(!placed[1].neighbor_right);
        assert!(!placed[1].neighbor_below);
        assert!(!placed[2].neighbor_right);
        assert!(!placed[2].neighbor_below);
    }

    #[test]
    fn only_corners_on_the_outline_are_outer() {
        let windows = [
            win(1, 0, 0, 100.0, 200.0),
            win(2, 0, 1, 100.0, 100.0),
            win(3, 1, 0, 50.0, 150.0),
        ];
        let placed = layout(&windows, 1.0, 0.0);

        assert_eq!(placed[0].outer, [true, false, false, false]);
        assert_eq!(placed[1].outer, [false, false, true, true]);
        assert_eq!(placed[2].outer, [false, true, true, false]);
    }

    #[test]
    fn nearly_level_columns_share_their_bottom_edge() {
        let windows = [
            win(1, 0, 0, 100.0, 16.0),
            win(2, 1, 0, 100.0, 7.75),
            win(3, 1, 1, 100.0, 7.75),
        ];
        let placed = layout(&windows, 1.0, 0.0);

        assert_eq!(placed[0].outer, [true, false, false, true]);
        assert_eq!(placed[2].outer, [false, false, true, false]);
    }

    #[test]
    fn min_size_reflows_instead_of_overlapping() {
        // At this scale every tile height collapses below min_size; clamped
        // tiles must stack contiguously, not overlap.
        let windows = [
            win(1, 0, 0, 100.0, 10.0),
            win(2, 0, 1, 100.0, 10.0),
            win(3, 0, 2, 100.0, 10.0),
        ];
        let placed = layout(&windows, 0.05, 2.0);

        assert_eq!(placed[0].rect, (0.0, 0.0, 5.0, 2.0));
        assert_eq!(placed[1].rect, (0.0, 2.0, 5.0, 2.0));
        assert_eq!(placed[2].rect, (0.0, 4.0, 5.0, 2.0));
    }

    #[test]
    fn missing_tile_position_defaults_to_origin() {
        let mut w = win(1, 0, 0, 100.0, 100.0);
        w.tile_position = None;
        let windows = [w];
        let placed = layout(&windows, 1.0, 0.0);
        assert_eq!(placed[0].rect, (0.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn build_canvas_scales_to_target() {
        let windows = [win(1, 0, 0, 160.0, 32.0)];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();

        assert_eq!(canvas.width, MAX_W);
        assert_eq!(canvas.height, MAX_H);
        assert_eq!(canvas.tiles.len(), 1);
    }

    #[test]
    fn build_canvas_grows_past_target_when_clamped() {
        // Ten stacked tiles scale to 1.6px each; MIN_TILE re-flows them to
        // 2px, growing the canvas past MAX_H instead of overlapping.
        let windows: Vec<CompositorWindow> =
            (0..10).map(|i| win(i, 0, i as u32, 100.0, 100.0)).collect();
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();

        assert_eq!(canvas.height, 10.0 * MIN_TILE);
        assert!(canvas.height > MAX_H);
        assert_eq!(canvas.width, MIN_TILE);
    }

    fn monitor(name: &str, active_workspace_id: i32) -> CompositorMonitor {
        CompositorMonitor {
            id: 0,
            name: name.to_string(),
            focused: false,
            active_workspace_id,
            active_workspace_name: String::new(),
            special_workspace_name: String::new(),
            view_point: None,
            logical_size: None,
        }
    }

    fn on_workspace(mut w: CompositorWindow, ws_id: i32) -> CompositorWindow {
        w.workspace_id = Some(ws_id);
        w
    }

    /// Two outputs, DP-1 showing workspace 1 (focused) and HDMI-A-1 showing
    /// workspace 2, each with its own tiled windows.
    fn two_monitor_state() -> CompositorState {
        CompositorState {
            monitors: vec![monitor("DP-1", 1), monitor("HDMI-A-1", 2)],
            focused_workspace_id: Some(1),
            windows: vec![
                on_workspace(win(1, 0, 0, 100.0, 100.0), 1),
                on_workspace(win(2, 0, 0, 100.0, 100.0), 2),
                on_workspace(win(3, 1, 0, 100.0, 100.0), 2),
                // On a workspace no output shows.
                on_workspace(win(4, 0, 0, 100.0, 100.0), 3),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn each_output_shows_its_active_workspace() {
        let state = two_monitor_state();
        assert_eq!(shown_workspace(&state, Some("DP-1")), Some(1));
        assert_eq!(shown_workspace(&state, Some("HDMI-A-1")), Some(2));
    }

    #[test]
    fn unknown_output_falls_back_to_focused_workspace() {
        let state = two_monitor_state();
        assert_eq!(shown_workspace(&state, Some("eDP-1")), Some(1));
        assert_eq!(shown_workspace(&state, None), Some(1));

        let unfocused = CompositorState {
            focused_workspace_id: None,
            ..two_monitor_state()
        };
        assert_eq!(shown_workspace(&unfocused, Some("eDP-1")), None);
    }

    #[test]
    fn output_without_workspace_does_not_fall_back() {
        let mut state = two_monitor_state();
        state.monitors[1].active_workspace_id = -1;
        assert_eq!(shown_workspace(&state, Some("HDMI-A-1")), Some(-1));
        assert!(!build_minimaps(&state).contains_key(&-1));
    }

    #[test]
    fn minimaps_built_per_shown_workspace() {
        let minimaps = build_minimaps(&two_monitor_state());

        let mut ids: Vec<i32> = minimaps.keys().copied().collect();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2]);
        assert_eq!(minimaps[&1].canvas.tiles.len(), 1);
        assert_eq!(minimaps[&2].canvas.tiles.len(), 2);
    }

    #[test]
    fn empty_shown_workspace_has_no_minimap() {
        let mut state = two_monitor_state();
        state.windows.retain(|w| w.workspace_id != Some(2));
        let minimaps = build_minimaps(&state);
        assert!(minimaps.contains_key(&1));
        assert!(!minimaps.contains_key(&2));
    }

    #[test]
    fn build_canvas_handles_empty_and_unplaced_floating() {
        // A floating window without a position can't be drawn; with nothing
        // else to show the canvas is None.
        let mut floating = win(1, 0, 0, 100.0, 100.0);
        floating.is_floating = true;
        let windows = [floating];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        assert!(build_canvas(&refs, None).is_none());
        assert!(build_canvas(&[], None).is_none());
    }

    #[test]
    fn viewport_offsets_layout_origin() {
        // The viewport extends left of column 1 (gaps/centering), so layout
        // x = 0 lands inside the canvas, not at its left edge.
        let windows = [win(1, 0, 0, 48.0, 64.0)];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, Some((-16.0, 0.0, 80.0, 64.0))).unwrap();

        // layout 80x64 -> scale 0.25; origin shifted by 16 * 0.25, and
        // everything by the outline drawn around the view.
        let s = VIEWPORT_STROKE_W;
        assert_eq!(canvas.tiles[0].x, 4.0 + s);
        assert_eq!(canvas.tiles[0].w, 12.0);
        assert_eq!(canvas.viewport, Some((s, s, 20.0, 16.0)));
        assert_eq!(canvas.width, 20.0 + 2.0 * s);
        assert_eq!(canvas.height, 16.0 + 2.0 * s);
    }

    #[test]
    fn empty_workspace_still_shows_viewport() {
        let canvas = build_canvas(&[], Some((0.0, 0.0, 160.0, 32.0))).unwrap();
        assert!(canvas.tiles.is_empty());
        let s = VIEWPORT_STROKE_W;
        assert_eq!(canvas.viewport, Some((s, s, MAX_W, MAX_H)));
    }

    #[test]
    fn floating_windows_scale_directly() {
        let mut floating = win(2, 0, 0, 20.0, 20.0);
        floating.is_floating = true;
        floating.floating_pos = Some((10.0, 10.0));
        let windows = [win(1, 0, 0, 160.0, 32.0), floating];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();

        assert_eq!(canvas.tiles.len(), 2);
        let float = &canvas.tiles[1];
        assert!(matches!(float.shape, Shape::Floating));
        assert_eq!((float.x, float.y, float.w, float.h), (5.0, 5.0, 10.0, 10.0));
    }

    #[test]
    fn floating_halo_stays_inside_the_canvas() {
        // A floating window in the map's top-left corner: everything shifts by
        // the halo's width so the halo isn't clipped, and the extent counts it.
        let mut floating = win(2, 0, 0, 20.0, 20.0);
        floating.is_floating = true;
        floating.floating_pos = Some((0.0, 0.0));
        let windows = [win(1, 0, 0, 160.0, 32.0), floating];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();

        let (tile, float) = (&canvas.tiles[0], &canvas.tiles[1]);
        assert_eq!((float.x, float.y), (FLOATING_GAP, FLOATING_GAP));
        assert_eq!((tile.x, tile.y), (FLOATING_GAP, FLOATING_GAP));
        assert_eq!(canvas.width, MAX_W + FLOATING_GAP);
        assert_eq!(canvas.height, MAX_H + FLOATING_GAP);
    }

    #[test]
    fn view_spans_its_columns_not_its_bars() {
        // A 1152px-tall view whose columns start 64px down, below a bar and a
        // gap, and end 64px above its bottom: the columns keep the full
        // height and the view is drawn just around them.
        let windows = [win(1, 0, 0, 512.0, 1024.0)];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, Some((0.0, -64.0, 1024.0, 1152.0))).unwrap();

        let (tile, s) = (&canvas.tiles[0], VIEWPORT_STROKE_W);
        assert_eq!((tile.y, tile.h), (s, MAX_H));
        let (_, vy, _, vh) = canvas.viewport.unwrap();
        assert_eq!((vy, vh), (s, MAX_H));
        assert_eq!(canvas.height, MAX_H + 2.0 * s);
    }

    #[test]
    fn floating_windows_stay_within_the_columns_height() {
        // One floating window over the bar, one past the bottom of the
        // columns: both are pulled inside the span the view outlines.
        let mut above = win(2, 0, 0, 200.0, 200.0);
        above.is_floating = true;
        above.floating_pos = Some((100.0, -50.0));
        let mut below = win(3, 0, 0, 200.0, 200.0);
        below.is_floating = true;
        below.floating_pos = Some((100.0, 1000.0));
        let windows = [win(1, 0, 0, 512.0, 1024.0), above, below];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, Some((0.0, -64.0, 1024.0, 1152.0))).unwrap();

        let (tile, above, below) = (&canvas.tiles[0], &canvas.tiles[1], &canvas.tiles[2]);
        assert_eq!(above.y, tile.y);
        assert_eq!(below.y + below.h, tile.y + tile.h);
    }

    #[test]
    fn tiny_floating_windows_keep_a_minimum_size() {
        let mut popup = win(2, 0, 0, 10.0, 10.0);
        popup.is_floating = true;
        popup.floating_pos = Some((100.0, 100.0));
        let windows = [win(1, 0, 0, 512.0, 1024.0), popup];
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();
        let popup = &canvas.tiles[1];
        assert_eq!(Size::new(popup.w, popup.h), FLOATING_MIN);
    }

    fn tab(id: u64, col: u32, row: u32, idx: u32, w: f32, h: f32) -> CompositorWindow {
        CompositorWindow {
            tab_index: Some(idx),
            ..win(id, col, row, w, h)
        }
    }

    // Tile sizes niri reports for a two-window column next to a one-window
    // column, normal and tabbed.
    fn normal_column() -> [CompositorWindow; 3] {
        [
            win(1, 0, 0, 831.0, 517.0),
            win(2, 0, 1, 831.0, 516.0),
            win(3, 1, 0, 831.0, 1041.0),
        ]
    }

    fn tabbed_column() -> [CompositorWindow; 3] {
        [
            tab(1, 0, 0, 0, 831.0, 1041.0),
            tab(2, 0, 0, 1, 831.0, 1041.0),
            win(3, 1, 0, 831.0, 1041.0),
        ]
    }

    #[test]
    fn tabbed_column_collapses_to_one_tile() {
        let windows = tabbed_column();
        let placed = layout(&windows, 1.0, 0.0);

        assert_eq!(placed.len(), 2);
        assert!(placed[0].is_tabbed());
        assert_eq!(placed[0].rect, (0.0, 0.0, 831.0, 1041.0));
        assert!(!placed[0].neighbor_below);
        assert!(placed[0].neighbor_right);
        assert_eq!(placed[1].rect, (831.0, 0.0, 831.0, 1041.0));

        // The same column stacked normally keeps both tiles.
        assert_eq!(layout(&normal_column(), 1.0, 0.0).len(), 3);
    }

    #[test]
    fn lone_tab_stays_a_plain_tile() {
        // A slot with a single tab looks the same either way; no strip.
        let windows = [tab(1, 0, 0, 0, 831.0, 1041.0)];
        let placed = layout(&windows, 1.0, 0.0);
        assert!(!placed[0].is_tabbed());
    }

    #[test]
    fn tab_slot_within_a_stacked_column() {
        // An i3/sway-style column: a window, a tab group of two, a window.
        let windows = [
            win(1, 0, 0, 100.0, 30.0),
            tab(2, 0, 1, 0, 100.0, 40.0),
            tab(3, 0, 1, 1, 100.0, 40.0),
            win(4, 0, 2, 100.0, 30.0),
        ];
        let placed = layout(&windows, 1.0, 0.0);

        assert_eq!(placed.len(), 3);
        assert_eq!(placed[0].rect, (0.0, 0.0, 100.0, 30.0));
        assert_eq!(placed[1].rect, (0.0, 30.0, 100.0, 40.0));
        assert_eq!(placed[2].rect, (0.0, 70.0, 100.0, 30.0));
        assert!(placed[1].is_tabbed());
        assert!(placed[1].neighbor_below);
        assert!(!placed[0].is_tabbed() && !placed[2].is_tabbed());
    }

    #[test]
    fn tabs_ordered_by_tab_index() {
        let windows = [
            tab(1, 0, 0, 2, 100.0, 100.0),
            tab(2, 0, 0, 0, 100.0, 100.0),
            tab(3, 0, 0, 1, 100.0, 100.0),
        ];
        let placed = layout(&windows, 1.0, 0.0);
        let ids: Vec<u64> = placed[0].wins.iter().map(|w| w.id).collect();
        assert_eq!(ids, [2, 3, 1]);
    }

    #[test]
    fn untabbed_windows_on_one_position_stay_separate() {
        // Two windows without a grid position both default to (0, 0); they
        // aren't tabs, so they stack rather than merge into one slot.
        let mut a = win(1, 0, 0, 100.0, 50.0);
        let mut b = win(2, 0, 0, 100.0, 50.0);
        a.tile_position = None;
        b.tile_position = None;
        let windows = [a, b];
        let placed = layout(&windows, 1.0, 0.0);
        assert_eq!(placed.len(), 2);
    }

    #[test]
    fn tabbed_body_colours_only_known_state() {
        // The second tab is urgent but the column isn't focused: which tab is
        // visible is unknown, so the body stays normal and the strip shows it.
        let mut windows = tabbed_column();
        windows[1].is_urgent = true;
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();

        let tile = &canvas.tiles[0];
        assert!(matches!(tile.role, TileRole::Normal));
        assert!(matches!(
            tile.tabs.as_slice(),
            [TileRole::Normal, TileRole::Urgent]
        ));
        assert!(canvas.tiles[1].tabs.is_empty());

        // Focus on a tab colours the body: the focused tab is the visible one.
        windows[0].is_focused = true;
        let refs: Vec<&CompositorWindow> = windows.iter().collect();
        let canvas = build_canvas(&refs, None).unwrap();
        let tile = &canvas.tiles[0];
        assert!(matches!(tile.role, TileRole::Focused));
        assert!(matches!(
            tile.tabs.as_slice(),
            [TileRole::Focused, TileRole::Urgent]
        ));
    }

    #[test]
    fn urgent_tab_colours_body_without_strip() {
        use TileRole::*;
        assert!(matches!(
            role_without_strip(Normal, &[Normal, Urgent]),
            Urgent
        ));
        assert!(matches!(
            role_without_strip(Focused, &[Focused, Urgent]),
            Focused
        ));
        assert!(matches!(role_without_strip(Normal, &[]), Normal));
    }

    #[test]
    fn tab_strip_needs_room_for_body_and_tabs() {
        // Width: TAB_STRIP_W + TILE_GAP for the strip, plus MIN_TILE of body.
        assert!(fits_tab_strip(Size::new(5.0, 16.0), 2));
        assert!(!fits_tab_strip(Size::new(4.9, 16.0), 2));
        // Height: a pixel per tab.
        assert!(fits_tab_strip(Size::new(20.0, 3.0), 3));
        assert!(!fits_tab_strip(Size::new(20.0, 2.9), 3));
        assert!(!fits_tab_strip(Size::new(20.0, 16.0), 0));
    }
}
