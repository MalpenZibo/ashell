use std::cell::RefCell;

use crate::{
    HEIGHT,
    components::button::{ButtonHierarchy, ButtonKind},
    config::{
        self, Appearance, AppearanceColor, BackgroundLevel, BarMargin, BarPadding, BarRadius,
        BarSurface, ColorRef, FontSizeScale, MenuAppearance, ModuleName, Modules,
        ModulesAppearance, Position, RadiusSize, SpaceSize, Surface,
    },
};
use iced::{
    Background, Border, Color, Shadow, Theme, Vector, border,
    theme::{Palette, palette},
    widget::{
        button::{self, Status},
        container, progress_bar, rule, scrollable, slider,
        text_input::{self},
        toggler,
    },
};

thread_local! {
    pub static THEME: RefCell<AshellTheme> =  RefCell::new(AshellTheme::default());
}

pub fn init_theme(theme: AshellTheme) {
    THEME.replace(theme);
}

pub fn use_theme<R, F: FnOnce(&AshellTheme) -> R>(f: F) -> R {
    THEME.with_borrow(f)
}

#[allow(unused)]
#[derive(Debug, Copy, Clone)]
pub struct Space {
    pub xxs: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
}

impl Default for Space {
    fn default() -> Self {
        Self {
            xxs: 4.0,
            xs: 8.0,
            sm: 12.0,
            md: 16.0,
            lg: 24.0,
            xl: 32.0,
            xxl: 48.0,
        }
    }
}

impl Space {
    pub fn resolve(&self, size: SpaceSize) -> f32 {
        match size {
            SpaceSize::None => 0.0,
            SpaceSize::Xxs => self.xxs,
            SpaceSize::Xs => self.xs,
            SpaceSize::Sm => self.sm,
            SpaceSize::Md => self.md,
            SpaceSize::Lg => self.lg,
            SpaceSize::Xl => self.xl,
            SpaceSize::Xxl => self.xxl,
        }
    }
}

#[allow(unused)]
#[derive(Debug, Clone, Copy)]
pub struct Radius {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

impl Default for Radius {
    fn default() -> Self {
        Self {
            sm: 4.0,
            md: 8.0,
            lg: 16.0,
            xl: 32.0,
        }
    }
}

impl Radius {
    pub fn resolve(&self, size: RadiusSize) -> f32 {
        match size {
            RadiusSize::None => 0.0,
            RadiusSize::Sm => self.sm,
            RadiusSize::Md => self.md,
            RadiusSize::Lg => self.lg,
            RadiusSize::Xl => self.xl,
        }
    }
}

/// Bar geometry the layer-surface layer needs: which surface mode drives the
/// bar height, plus the resolved outer margin in logical (unscaled) pixels
/// ordered `(top, right, bottom, left)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarLayout {
    pub surface: BarSurface,
    pub margin: BarMargin,
    pub padding: BarPadding,
    /// Height inside the padding: `HEIGHT`, or more when a module's
    /// `font_size` needs it.
    pub content_height: f64,
}

impl BarLayout {
    pub fn from_appearance(appearance: &Appearance, layout: &Modules) -> Self {
        let bar = &appearance.bar;
        let (space, font_size) = (Space::default(), FontSize::default());
        // The room `HEIGHT` leaves around `lg` text, the largest that fits it,
        // kept around each module's tallest element.
        let room = HEIGHT - f64::from(font_size.lg);
        let content_height = appearance
            .modules
            .overrides
            .iter()
            .filter(|(name, _)| layout.contains(name))
            .filter_map(|(name, style)| style.font_size.map(|size| (name, size)))
            .map(|(name, size)| {
                let size = font_size.resolve(size);
                let tallest = match name {
                    ModuleName::Workspaces => workspace_button_height(&space, &font_size, size),
                    _ => size,
                };
                f64::from(tallest) + room
            })
            .fold(HEIGHT, f64::max);

        Self {
            surface: bar.surface,
            margin: bar.margin,
            padding: bar.padding,
            content_height,
        }
    }

    /// Padding resolved to logical pixels, as iced renders it.
    pub fn padding(&self) -> iced::Padding {
        iced::Padding {
            top: self.padding.top.into(),
            right: self.padding.right.into(),
            bottom: self.padding.bottom.into(),
            left: self.padding.left.into(),
        }
    }

    /// The content height plus the vertical padding.
    pub fn height(&self) -> f64 {
        self.content_height + f64::from(self.padding().y())
    }
}

/// Height of a workspace button around text of `font_size`: sized for `xs`
/// text, it grows with it.
pub fn workspace_button_height(space: &Space, font: &FontSize, font_size: f32) -> f32 {
    space.md + (font_size - font.xs).max(0.0)
}

#[derive(Debug, Copy, Clone)]
pub struct FontSize {
    pub xxs: f32,
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
}

impl Default for FontSize {
    fn default() -> Self {
        Self {
            xxs: 8.0,
            xs: 10.0,
            sm: 12.0,
            md: 14.0,
            lg: 16.0,
            xl: 20.0,
            xxl: 32.0,
        }
    }
}

impl FontSize {
    pub fn resolve(&self, size: FontSizeScale) -> f32 {
        match size {
            FontSizeScale::Xxs => self.xxs,
            FontSizeScale::Xs => self.xs,
            FontSizeScale::Sm => self.sm,
            FontSizeScale::Md => self.md,
            FontSizeScale::Lg => self.lg,
            FontSizeScale::Xl => self.xl,
            FontSizeScale::Xxl => self.xxl,
        }
    }
}

/// The style of a module island, resolved from `appearance.modules`
#[derive(Debug, Clone, Copy)]
pub struct IslandStyle {
    pub radius: border::Radius,
    pub padding: iced::Padding,
    pub border: Option<config::Border>,
    pub background: Option<ColorRef>,
}

/// Everything that varies from one surface to the next.
#[derive(Debug, Clone)]
pub struct SurfaceTheme {
    pub iced_theme: Theme,
    pub blur: bool,
}

#[derive(Debug, Clone)]
pub struct AshellTheme {
    /// One entry per [`Surface`], indexed by `surface as usize`.
    surfaces: [SurfaceTheme; 4],
    /// Ink colours, for call sites that read one where there is no `&Theme` to
    /// hand. `background` here is the un-opacified base, so it is not what any
    /// surface actually paints; use [`Paint`] for fills.
    pub palette: Palette,
    pub space: Space,
    pub radius: Radius,
    pub font_size: FontSize,
    pub bar_position: Position,
    pub bar_radius: BarRadius,
    pub bar_border: config::Border,
    pub bar_layout: BarLayout,
    pub modules: ModulesAppearance,
    pub menu: MenuAppearance,
    pub workspace_colors: Vec<AppearanceColor>,
    pub special_workspace_colors: Option<Vec<AppearanceColor>>,
    pub scale_factor: f64,
    pub animations_enabled: bool,
}

impl Default for AshellTheme {
    fn default() -> Self {
        let appearance = Appearance::default();
        base_theme_from_appearance(&appearance, &Modules::default(), Position::default(), false)
    }
}

/// Not scaled by the configured opacity: the colour underneath already carries
/// it, and scaling here would paint that background twice.
const HOVER_OVERLAY: f32 = 0.04;

/// The same overlay on a light surface. The renderer blends in linear light,
/// where a light foreground at [`HOVER_OVERLAY`] lifts a dark surface by about
/// 19 L*, while a dark foreground at the same share dims a light one by less
/// than 2 L*, too little to see. This share gives a step of about 8 L*.
const HOVER_OVERLAY_ON_LIGHT: f32 = 0.2;

/// The share of the foreground a hover overlay needs on `surface`.
fn hover_overlay_alpha(surface: Color) -> f32 {
    if palette::is_dark(surface) {
        HOVER_OVERLAY
    } else {
        HOVER_OVERLAY_ON_LIGHT
    }
}

/// The hover highlight for a widget that paints nothing at rest: the
/// foreground laid over whatever surface shows through.
fn hover_overlay(theme: &Theme) -> Color {
    let palette = theme.palette();
    palette
        .text
        .scale_alpha(hover_overlay_alpha(palette.background))
}

/// Straight-alpha "a over b", so only one layer ends up painted.
fn over(a: Color, b: Color) -> Color {
    let alpha = a.a + b.a * (1.0 - a.a);
    if alpha <= f32::EPSILON {
        return Color::TRANSPARENT;
    }
    let channel = |ca: f32, cb: f32| (ca * a.a + cb * b.a * (1.0 - a.a)) / alpha;
    Color {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: alpha,
    }
}

/// Alphas for marks drawn *on* a surface. Fixed ratios of the foreground, as
/// in Adwaita, so they read the same whatever opacity the surface runs at.
const TROUGH_ALPHA: f32 = 0.15;
const THUMB_ALPHA: f32 = 0.4;
const DIVIDER_ALPHA: f32 = 0.12;

/// The foreground colour at `alpha`: a mark drawn on the surface.
fn ink(theme: &Theme, alpha: f32) -> Color {
    theme.palette().text.scale_alpha(alpha)
}

/// A button that looks like its content in every state: for wrapping an
/// element only to get hover events (e.g. to show a tooltip) inside a module
/// whose own button already draws the hover highlight.
pub fn transparent_button_style(theme: &Theme, _status: Status) -> button::Style {
    button::Style {
        background: None,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.,
            radius: 0.into(),
        },
        shadow: Shadow {
            color: Color::TRANSPARENT,
            offset: Vector::default(),
            blur_radius: 0.,
        },
        text_color: theme.palette().text,
        snap: true,
    }
}

pub fn slider_style(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = slider::default(theme, status);
    style.rail.backgrounds.1 = ink(theme, TROUGH_ALPHA).into();
    style
}

pub fn scrollable_style(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut style = scrollable::default(theme, status);
    for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
        rail.background = Some(Background::Color(Color::TRANSPARENT));
        rail.scroller.background = ink(theme, THUMB_ALPHA).into();
    }
    style
}

pub fn toggler_style(theme: &Theme, status: toggler::Status) -> toggler::Style {
    let mut style = toggler::default(theme, status);
    let toggled = matches!(
        status,
        toggler::Status::Active { is_toggled: true }
            | toggler::Status::Hovered { is_toggled: true }
    );
    if !toggled {
        style.background = ink(theme, TROUGH_ALPHA).into();
    }
    style
}

pub fn rule_style(theme: &Theme) -> rule::Style {
    rule::Style {
        color: ink(theme, DIVIDER_ALPHA),
        ..rule::default(theme)
    }
}

fn troughed(theme: &Theme, base: progress_bar::Style) -> progress_bar::Style {
    progress_bar::Style {
        background: ink(theme, TROUGH_ALPHA).into(),
        ..base
    }
}

pub fn progress_bar_primary(theme: &Theme) -> progress_bar::Style {
    troughed(theme, progress_bar::primary(theme))
}

pub fn progress_bar_secondary(theme: &Theme) -> progress_bar::Style {
    troughed(theme, progress_bar::secondary(theme))
}

pub fn progress_bar_danger(theme: &Theme) -> progress_bar::Style {
    troughed(theme, progress_bar::danger(theme))
}

/// The opacity of the surface this theme paints. Lives on the base palette's
/// background because that is the only colour there that is paint.
fn surface_opacity(theme: &Theme) -> f32 {
    theme.palette().background.a
}

/// A colour that has already been resolved as paint: a fill, or the edge of a
/// fill. Every such colour is one of two things, and [`Paint`] makes the call
/// site say which:
///
/// - [`Paint::surface`], part of the surface, so it carries the surface
///   opacity and disappears with it.
/// - [`Paint::opaque`], drawn *on* the surface, so it keeps its contrast at
///   any opacity.
///
/// A raw palette colour is neither, which is why the fill helpers here take a
/// `Paint` rather than a `Color`: forgetting the opacity stops compiling
/// instead of rendering correctly only at the default `opacity = 1.0`.
#[derive(Debug, Clone, Copy)]
pub struct Paint(Color);

impl Paint {
    /// `color` painted as part of the surface, so it carries its opacity.
    pub fn surface(theme: &Theme, color: Color) -> Self {
        Self(color.scale_alpha(surface_opacity(theme)))
    }

    /// `color` painted on top of the surface, keeping its own alpha.
    pub fn opaque(color: Color) -> Self {
        Self(color)
    }

    /// The hover overlay composited in, so hovering paints one layer rather
    /// than stacking a second one and washing out the translucency.
    pub fn hovered(self, theme: &Theme) -> Self {
        Self(over(ink(theme, HOVER_OVERLAY), self.0))
    }

    /// Crossfade towards `to`. Alpha is interpolated with the colour, so a
    /// fade from a surface fill to an opaque accent fades the opacity too.
    pub fn lerp(self, to: Self, t: f32) -> Self {
        Self(lerp_color(self.0, to.0, t))
    }

    /// The same paint faded to `factor` of its alpha, for disabled states.
    pub fn scale_alpha(self, factor: f32) -> Self {
        Self(self.0.scale_alpha(factor))
    }

    /// The resolved colour, for the few iced fields that take a bare `Color`.
    pub fn color(self) -> Color {
        self.0
    }
}

impl From<Paint> for Background {
    fn from(paint: Paint) -> Self {
        Background::Color(paint.0)
    }
}

/// The 1px edge of a translucent panel. It carries the surface opacity so the
/// panel fades as one piece instead of keeping a hard outline behind nothing.
pub fn surface_border(theme: &Theme, radius: impl Into<border::Radius>) -> Border {
    Border {
        color: Paint::surface(theme, theme.extended_palette().background.weakest.color).color(),
        width: 1.0,
        radius: radius.into(),
    }
}

/// The raised panel every menu card is built from: a `background.weak` fill
/// that carries the surface opacity, rounded by `radius`.
pub fn card_style(radius: impl Into<border::Radius>) -> impl Fn(&Theme) -> container::Style {
    let radius = radius.into();
    move |theme| container::Style {
        background: Some(
            Paint::surface(theme, theme.extended_palette().background.weak.color).into(),
        ),
        border: Border::default().rounded(radius),
        ..container::Style::default()
    }
}

fn base_palette(appearance: &Appearance) -> Palette {
    Palette {
        background: appearance.background_color.get_base(),
        text: appearance.text_color.get_base(),
        primary: appearance.primary_color.get_base(),
        success: appearance.success_color.get_base(),
        warning: appearance.warning_color.get_base(),
        danger: appearance.danger_color.get_base(),
    }
}

/// The variants derived from `base`. Independent of the surface opacity: every
/// colour here is either ink or a background forced back to `a: 1.0`, so it is
/// generated once and shared by all four surface themes.
fn build_extended(appearance: &Appearance, palette: Palette) -> palette::Extended {
    let text = palette.text;
    let bg_text = appearance.background_color.get_text().unwrap_or(text);
    // `mix` interpolates alpha too, so deriving from the translucent
    // colour would spread assorted alphas across the variants.
    let background = Color {
        a: 1.0,
        ..palette.background
    };

    let default_bg = palette::Background::new(background, bg_text);
    let bg = |level, fallback| {
        appearance
            .background_color
            .get_pair(level, text)
            .unwrap_or(fallback)
    };

    let default_primary = palette::Primary::generate(
        palette.primary,
        background,
        appearance.primary_color.get_text().unwrap_or(text),
    );
    let default_success = palette::Success::generate(
        palette.success,
        background,
        appearance.success_color.get_text().unwrap_or(text),
    );
    let default_warning = palette::Warning::generate(
        palette.warning,
        background,
        appearance.warning_color.get_text().unwrap_or(text),
    );
    let default_danger = palette::Danger::generate(
        palette.danger,
        background,
        appearance.danger_color.get_text().unwrap_or(text),
    );

    palette::Extended {
        background: palette::Background {
            base: default_bg.base,
            weakest: bg(BackgroundLevel::Weakest, default_bg.weakest),
            weaker: bg(BackgroundLevel::Weaker, default_bg.weaker),
            weak: bg(BackgroundLevel::Weak, default_bg.weak),
            neutral: bg(BackgroundLevel::Neutral, default_bg.neutral),
            strong: bg(BackgroundLevel::Strong, default_bg.strong),
            stronger: bg(BackgroundLevel::Stronger, default_bg.stronger),
            strongest: bg(BackgroundLevel::Strongest, default_bg.strongest),
        },
        primary: palette::Primary {
            base: default_primary.base,
            weak: appearance
                .primary_color
                .get_weak_pair(text)
                .unwrap_or(default_primary.weak),
            strong: appearance
                .primary_color
                .get_strong_pair(text)
                .unwrap_or(default_primary.strong),
        },
        secondary: palette::Secondary::generate(background, text),
        success: palette::Success {
            base: default_success.base,
            weak: appearance
                .success_color
                .get_weak_pair(text)
                .unwrap_or(default_success.weak),
            strong: appearance
                .success_color
                .get_strong_pair(text)
                .unwrap_or(default_success.strong),
        },
        warning: palette::Warning {
            base: default_warning.base,
            weak: appearance
                .warning_color
                .get_weak_pair(text)
                .unwrap_or(default_warning.weak),
            strong: appearance
                .warning_color
                .get_strong_pair(text)
                .unwrap_or(default_warning.strong),
        },
        danger: palette::Danger {
            base: default_danger.base,
            weak: appearance
                .danger_color
                .get_weak_pair(text)
                .unwrap_or(default_danger.weak),
            strong: appearance
                .danger_color
                .get_strong_pair(text)
                .unwrap_or(default_danger.strong),
        },
        is_dark: true,
    }
}

fn build_iced_theme(base: Palette, extended: palette::Extended, opacity: f32) -> Theme {
    Theme::custom_with_fn(
        "local",
        Palette {
            // The one colour here that is paint; the accents are read as ink.
            background: base.background.scale_alpha(opacity),
            ..base
        },
        move |_| extended,
    )
}

fn base_theme_from_appearance(
    appearance: &Appearance,
    layout: &Modules,
    bar_position: Position,
    animations_enabled: bool,
) -> AshellTheme {
    let palette = base_palette(appearance);
    let extended = build_extended(appearance, palette);

    AshellTheme {
        space: Space::default(),
        radius: Radius::default(),
        font_size: FontSize::default(),
        bar_position,
        bar_radius: appearance.bar.radius,
        bar_border: appearance.bar.border,
        bar_layout: BarLayout::from_appearance(appearance, layout),
        modules: appearance.modules.clone(),
        menu: appearance.menu,
        workspace_colors: appearance.workspace_colors.clone(),
        special_workspace_colors: appearance.special_workspace_colors.clone(),
        scale_factor: appearance.scale_factor,
        animations_enabled,
        palette,
        surfaces: Surface::ALL.map(|surface| {
            let opacity = appearance.opacity.get(surface);

            SurfaceTheme {
                iced_theme: build_iced_theme(palette, extended, opacity),
                blur: appearance.blur.enabled(opacity),
            }
        }),
    }
}

impl AshellTheme {
    pub fn new(
        position: Position,
        appearance: &Appearance,
        layout: &Modules,
        animations: &crate::config::AnimationsConfig,
    ) -> Self {
        base_theme_from_appearance(appearance, layout, position, animations.enabled)
    }

    pub fn surface(&self, surface: Surface) -> &SurfaceTheme {
        &self.surfaces[surface as usize]
    }

    /// How much taller than `HEIGHT` the bar content is, to round the bar,
    /// the islands and the workspace buttons in proportion.
    pub fn bar_scale(&self) -> f32 {
        (self.bar_layout.content_height / HEIGHT) as f32
    }

    pub fn bar_border_radius(&self) -> border::Radius {
        self.scaled_radius(self.bar_radius)
    }

    fn scaled_radius(&self, radius: BarRadius) -> border::Radius {
        let resolve = |size| self.radius.resolve(size) * self.bar_scale();
        border::Radius {
            top_left: resolve(radius.top_left),
            top_right: resolve(radius.top_right),
            bottom_right: resolve(radius.bottom_right),
            bottom_left: resolve(radius.bottom_left),
        }
    }

    /// Island of a module on its own: its override, then `default`.
    pub fn module_island_style(&self, name: &ModuleName) -> IslandStyle {
        let default = &self.modules.default;
        let module = self.modules.overrides.get(name);

        self.island_style(
            module.and_then(|m| m.radius).or(default.radius),
            module.and_then(|m| m.padding).or(default.padding),
            module.and_then(|m| m.border).or(default.border),
            module.and_then(|m| m.background).or(default.background),
        )
    }

    pub fn module_text_color(&self, name: &ModuleName) -> Option<ColorRef> {
        self.modules.overrides.get(name).and_then(|m| m.text_color)
    }

    /// Space between a module's own elements: its override, else `default`,
    /// the module's built-in value.
    pub fn module_spacing(&self, name: &ModuleName, default: f32) -> f32 {
        self.modules
            .overrides
            .get(name)
            .and_then(|m| m.spacing)
            .map_or(default, Into::into)
    }

    /// Size of a module's main text: its override, else `default`, the
    /// module's built-in size.
    pub fn module_font_size(&self, name: &ModuleName, default: f32) -> f32 {
        self.modules
            .overrides
            .get(name)
            .and_then(|m| m.font_size)
            .map_or(default, |size| self.font_size.resolve(size))
    }

    pub fn group_spacing(&self) -> f32 {
        self.modules.group.spacing.map_or(0.0, Into::into)
    }

    pub fn group_island_style(&self) -> IslandStyle {
        let (group, default) = (&self.modules.group, &self.modules.default);

        self.island_style(
            group.radius.or(default.radius),
            group.padding.or(default.padding),
            group.border.or(default.border),
            group.background.or(default.background),
        )
    }

    fn island_style(
        &self,
        radius: Option<BarRadius>,
        padding: Option<BarPadding>,
        border: Option<config::Border>,
        background: Option<ColorRef>,
    ) -> IslandStyle {
        IslandStyle {
            radius: radius.map_or((self.radius.lg * self.bar_scale()).into(), |radius| {
                self.scaled_radius(radius)
            }),
            padding: padding.map_or(iced::Padding::ZERO, |padding| iced::Padding {
                top: padding.top.into(),
                right: padding.right.into(),
                bottom: padding.bottom.into(),
                left: padding.left.into(),
            }),
            border,
            background,
        }
    }

    pub fn button_style(
        &self,
        kind: ButtonKind,
        hierarchy: ButtonHierarchy,
    ) -> impl Fn(&Theme, Status) -> button::Style + use<> {
        let radius = match kind {
            ButtonKind::Transparent => self.radius.sm,
            ButtonKind::Solid | ButtonKind::Outline => self.radius.xl,
        };

        move |theme: &Theme, status: Status| {
            let palette = theme.palette();
            let ext = theme.extended_palette();

            let (base_bg, hover_bg, base_text, hover_text, border_color) = match hierarchy {
                ButtonHierarchy::Primary => (
                    Paint::opaque(palette.primary),
                    Paint::opaque(ext.primary.weak.color),
                    ext.primary.base.text,
                    ext.primary.base.text,
                    palette.primary,
                ),
                ButtonHierarchy::Secondary => (
                    Paint::surface(theme, ext.background.weak.color),
                    Paint::surface(theme, ext.background.strong.color),
                    palette.text,
                    palette.text,
                    ext.background.weak.color,
                ),
                ButtonHierarchy::Danger => (
                    Paint::opaque(palette.danger),
                    Paint::opaque(ext.danger.weak.color),
                    ext.danger.base.text,
                    ext.danger.base.text,
                    palette.danger,
                ),
            };

            match (kind, status) {
                (ButtonKind::Solid, Status::Active) => button::Style {
                    background: Some(base_bg.into()),
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        color: Color::TRANSPARENT,
                    },
                    text_color: base_text,
                    ..button::Style::default()
                },
                (ButtonKind::Solid, Status::Hovered) => button::Style {
                    background: Some(hover_bg.into()),
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        color: Color::TRANSPARENT,
                    },
                    text_color: hover_text,
                    ..button::Style::default()
                },

                (ButtonKind::Transparent, Status::Active) => button::Style {
                    background: None,
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        color: Color::TRANSPARENT,
                    },
                    text_color: palette.text,
                    ..button::Style::default()
                },
                (ButtonKind::Transparent, Status::Hovered) => button::Style {
                    background: Some(
                        theme
                            .extended_palette()
                            .background
                            .base
                            .text
                            .scale_alpha(hover_overlay_alpha(palette.background))
                            .into(),
                    ),
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        color: Color::TRANSPARENT,
                    },
                    text_color: match hierarchy {
                        ButtonHierarchy::Danger => palette.danger,
                        ButtonHierarchy::Primary => palette.primary,
                        ButtonHierarchy::Secondary => palette.text,
                    },
                    ..button::Style::default()
                },

                (ButtonKind::Outline, Status::Active) => button::Style {
                    background: None,
                    border: Border {
                        width: 2.0,
                        radius: radius.into(),
                        color: border_color,
                    },
                    text_color: palette.text,
                    ..button::Style::default()
                },
                // Transparent at rest, so hover adds an overlay, not a background.
                (ButtonKind::Outline, Status::Hovered) => button::Style {
                    background: Some(hover_overlay(theme).into()),
                    border: Border {
                        width: 2.0,
                        radius: radius.into(),
                        color: border_color,
                    },
                    text_color: palette.text,
                    ..button::Style::default()
                },

                (kind, Status::Disabled) => {
                    let disabled_opacity = 0.3;
                    match kind {
                        ButtonKind::Solid => button::Style {
                            background: Some(base_bg.scale_alpha(disabled_opacity).into()),
                            border: Border {
                                width: 0.0,
                                radius: radius.into(),
                                color: Color::TRANSPARENT,
                            },
                            text_color: base_text.scale_alpha(0.5),
                            ..button::Style::default()
                        },
                        ButtonKind::Transparent => button::Style {
                            background: None,
                            border: Border {
                                width: 0.0,
                                radius: radius.into(),
                                color: Color::TRANSPARENT,
                            },
                            text_color: palette.text.scale_alpha(disabled_opacity),
                            ..button::Style::default()
                        },
                        ButtonKind::Outline => button::Style {
                            background: None,
                            border: Border {
                                width: 2.0,
                                radius: radius.into(),
                                color: border_color.scale_alpha(disabled_opacity),
                            },
                            text_color: palette.text.scale_alpha(disabled_opacity),
                            ..button::Style::default()
                        },
                    }
                }

                _ => button::Style {
                    background: None,
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        color: Color::TRANSPARENT,
                    },
                    text_color: palette.text,
                    ..button::Style::default()
                },
            }
        }
    }

    pub fn quick_settings_submenu_button_style(
        &self,
        active: f32,
    ) -> impl Fn(&Theme, Status) -> button::Style + use<> {
        let radius_lg = self.radius.lg;
        move |theme: &Theme, status: Status| {
            let mut base = button::Style {
                background: None,
                border: Border {
                    width: 0.0,
                    radius: radius_lg.into(),
                    color: Color::TRANSPARENT,
                },
                text_color: lerp_color(
                    theme.palette().text,
                    theme.extended_palette().primary.base.text,
                    active,
                ),
                ..button::Style::default()
            };
            match status {
                Status::Active => base,
                // Transparent at rest, so hover adds an overlay, not a background.
                Status::Hovered => {
                    base.background = Some(hover_overlay(theme).into());
                    base.text_color = theme.palette().text;
                    base
                }
                _ => base,
            }
        }
    }

    pub fn quick_settings_button_style(
        &self,
        active: f32,
    ) -> impl Fn(&Theme, Status) -> button::Style + use<> {
        let radius = self.radius.xl;
        move |theme: &Theme, status: Status| {
            let inactive_bg = Paint::surface(theme, theme.extended_palette().background.weak.color);
            let active_bg = Paint::opaque(theme.extended_palette().primary.base.color);
            let bg = inactive_bg.lerp(active_bg, active);

            let mut base = button::Style {
                background: Some(bg.into()),
                border: Border {
                    width: 0.0,
                    radius: radius.into(),
                    color: Color::TRANSPARENT,
                },
                text_color: lerp_color(
                    theme.palette().text,
                    theme.extended_palette().primary.base.text,
                    active,
                ),
                ..button::Style::default()
            };
            match status {
                Status::Active => base,
                Status::Hovered => {
                    let inactive_hover =
                        Paint::surface(theme, theme.extended_palette().background.strong.color);
                    let active_hover = Paint::opaque(theme.extended_palette().primary.weak.color);
                    base.background = Some(inactive_hover.lerp(active_hover, active).into());
                    base
                }
                _ => base,
            }
        }
    }

    pub fn workspace_button_style(
        &self,
        is_empty: bool,
        is_urgent: bool,
        is_active: bool,
        colors: Option<Option<AppearanceColor>>,
        height: f32,
    ) -> impl Fn(&Theme, Status) -> button::Style + use<> {
        let radius = height / 2.0;
        move |theme: &Theme, status: Status| {
            // An active or urgent workspace is a mark drawn on the bar, so it
            // stays opaque; everything else is part of the bar and fades with it.
            let fill = |color: Color| Paint::surface(theme, color);
            let opaque = Paint::opaque;
            let primary = colors.map(|c| {
                c.map_or_else(
                    || theme.extended_palette().primary,
                    |c| {
                        palette::Primary::generate(
                            c.get_base(),
                            theme.palette().background,
                            c.get_text().unwrap_or_else(|| theme.palette().text),
                        )
                    },
                )
            });
            let resolve = |bg: fn(&palette::Background) -> palette::Pair,
                           pr: fn(&palette::Primary) -> palette::Pair| {
                match primary {
                    Some(p) => {
                        let pair = pr(&p);
                        (pair.color, pair.text)
                    }
                    None => {
                        let pair = bg(&theme.extended_palette().background);
                        (pair.color, theme.palette().text)
                    }
                }
            };
            let (bg_color, fg_color) = resolve(|b| b.weak, |p| p.base);
            let (bg_strong, fg_strong) = resolve(|b| b.strong, |p| p.strong);
            let (bg_weak, fg_weak) = resolve(|b| b.weak, |p| p.weak);
            let mut base = button::Style {
                background: Some(
                    if is_urgent && is_empty {
                        opaque(theme.extended_palette().danger.base.color)
                    } else if is_empty && is_active {
                        opaque(theme.extended_palette().background.strong.color)
                    } else if is_empty {
                        fill(theme.extended_palette().background.weak.color)
                    } else if is_active {
                        opaque(bg_color)
                    } else {
                        fill(bg_weak)
                    }
                    .into(),
                ),
                border: Border {
                    width: if is_urgent || is_empty { 1.0 } else { 0.0 },
                    color: if is_urgent {
                        theme.extended_palette().danger.base.color
                    } else if is_active {
                        bg_color
                    } else {
                        bg_weak
                    },
                    radius: radius.into(),
                },
                text_color: if is_urgent && is_empty {
                    theme.extended_palette().danger.base.text
                } else if is_empty && is_active {
                    theme.extended_palette().background.strong.text
                } else if is_empty {
                    theme.extended_palette().background.weak.text
                } else if is_active {
                    fg_color
                } else {
                    fg_weak
                },
                ..button::Style::default()
            };
            match status {
                Status::Active => base,
                Status::Hovered => {
                    base.background = Some(
                        if is_urgent && is_empty {
                            opaque(theme.extended_palette().danger.strong.color)
                        } else if is_empty && is_active {
                            opaque(theme.extended_palette().background.strong.color)
                        } else if is_empty {
                            fill(theme.extended_palette().background.strong.color)
                        } else if is_active {
                            opaque(bg_color)
                        } else {
                            fill(bg_strong)
                        }
                        .into(),
                    );
                    base.border.color = if is_urgent && is_active {
                        theme.extended_palette().danger.base.color
                    } else if is_urgent {
                        theme.extended_palette().danger.strong.color
                    } else if is_active {
                        bg_color
                    } else {
                        bg_strong
                    };
                    base.text_color = if is_urgent && is_empty {
                        theme.extended_palette().danger.strong.text
                    } else if is_empty {
                        theme.extended_palette().background.strong.text
                    } else if is_active {
                        fg_color
                    } else {
                        fg_strong
                    };
                    base
                }
                _ => base,
            }
        }
    }

    pub fn text_input_style(
        &self,
    ) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + use<> {
        let radius_xl = self.radius.xl;
        move |theme: &Theme, status: text_input::Status| {
            let mut base = text_input::Style {
                background: theme.palette().background.into(),
                border: Border {
                    width: 2.0,
                    radius: radius_xl.into(),
                    color: theme.extended_palette().background.weak.color,
                },
                icon: theme.palette().text,
                placeholder: theme.palette().text,
                value: theme.palette().text,
                selection: theme.palette().primary,
            };
            match status {
                text_input::Status::Active => base,
                text_input::Status::Focused { .. } | text_input::Status::Hovered => {
                    base.border.color = theme.extended_palette().background.strong.color;
                    base
                }
                text_input::Status::Disabled => {
                    base.background =
                        Paint::surface(theme, theme.extended_palette().background.weak.color)
                            .into();
                    base.border.color = Color::TRANSPARENT;
                    base
                }
            }
        }
    }

    /// Module button style: transparent base with hover highlight.
    /// The module-group background is handled by `module_group`, not the button.
    pub fn module_button_style(
        &self,
        island_style: IslandStyle,
    ) -> impl Fn(&Theme, Status) -> button::Style + use<> {
        move |theme, status| {
            let mut base = button::Style {
                background: None,
                border: Border {
                    width: 0.0,
                    radius: island_style.radius,
                    color: Color::TRANSPARENT,
                },
                text_color: theme.palette().text,
                ..button::Style::default()
            };
            match status {
                Status::Active => base,
                // The group pill already carries the opacity; overlay on it.
                Status::Hovered => {
                    base.background = Some(hover_overlay(theme).into());
                    base
                }
                _ => base,
            }
        }
    }
}

pub fn backdrop_color(backdrop: f32) -> Color {
    Color::from_rgba(0.0, 0.0, 0.0, backdrop)
}

pub fn darken_color(color: Color, darkening_alpha: f32) -> Color {
    let new_r = color.r * (1.0 - darkening_alpha);
    let new_g = color.g * (1.0 - darkening_alpha);
    let new_b = color.b * (1.0 - darkening_alpha);
    let new_a = color.a + (1.0 - color.a) * darkening_alpha;

    Color::from([new_r, new_g, new_b, new_a])
}

pub fn lerp_color(from: Color, to: Color, t: f32) -> Color {
    Color {
        r: from.r + (to.r - from.r) * t,
        g: from.g + (to.g - from.g) * t,
        b: from.b + (to.b - from.b) * t,
        a: from.a + (to.a - from.a) * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_surface_takes_a_stronger_hover_overlay() {
        assert_eq!(hover_overlay_alpha(Color::BLACK), HOVER_OVERLAY);
        assert_eq!(hover_overlay_alpha(Color::WHITE), HOVER_OVERLAY_ON_LIGHT);
        // Translucent surfaces are judged by their colour, not their alpha.
        assert_eq!(
            hover_overlay_alpha(Color::WHITE.scale_alpha(0.5)),
            HOVER_OVERLAY_ON_LIGHT
        );
    }
}
