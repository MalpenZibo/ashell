use crate::{
    components::icons::icon,
    config::{
        AppearanceColor, InvertScrollDirection, ModuleName, WorkspaceIndicatorFormat,
        WorkspaceVisibilityMode, WorkspacesModuleConfig,
    },
    outputs::Outputs,
    services::{
        ReadOnlyService, Service, ServiceEvent,
        compositor::{
            CompositorCommand, CompositorService, CompositorState, set_collect_window_classes,
            types::CompositorMonitor,
        },
        xdg_icons::{self, XdgIcon},
    },
    theme::{AshellTheme, use_theme, workspace_button_height},
};
use iced::{
    Element, Length, Subscription, SurfaceId, alignment,
    widget::{Image, MouseArea, Row, Svg, button, container, text},
};
use iced_anim::{AnimationBuilder, transition::Easing};
use itertools::Itertools;
use std::collections::{HashMap, HashSet};

#[derive(PartialEq, Eq, Debug, Clone)]
pub enum Displayed {
    Active,
    Visible,
    Hidden,
}

fn display_state(
    monitors: &[CompositorMonitor],
    active_ids: &HashSet<i32>,
    id: i32,
    name: &str,
) -> Displayed {
    // No numeric id (0.57 special/named): active only on the focused monitor.
    let is_active = active_ids.contains(&id)
        || (id <= 0
            && monitors
                .iter()
                .any(|m| m.focused && m.active_workspace_name == name));
    let is_visible = monitors
        .iter()
        .any(|m| m.active_workspace_id == id || m.active_workspace_name == name);

    match (is_active, is_visible) {
        (true, _) => Displayed::Active,
        (false, true) => Displayed::Visible,
        (false, false) => Displayed::Hidden,
    }
}

#[derive(Debug, Clone)]
pub struct UiWorkspace {
    pub id: i32,
    pub index: i32,
    pub name: String,
    pub monitor_id: Option<i128>,
    pub monitor: String,
    pub displayed: Displayed,
    pub windows: u16,
    pub has_urgent: bool,
    pub is_special: bool,
    pub icons: Option<Vec<XdgIcon>>,
}

impl UiWorkspace {
    /// Workspaces with no usable numeric id are focused by name.
    fn is_named(&self) -> bool {
        !self.is_special && self.id <= 0
    }

    fn press_message(&self) -> Message {
        if self.is_special {
            Message::ToggleSpecialWorkspace(self.name.clone())
        } else if self.is_named() {
            Message::FocusNamedWorkspace(self.name.clone())
        } else {
            Message::ChangeWorkspace(self.id)
        }
    }
}

#[derive(Debug, Clone)]
struct VirtualDesktop {
    pub active: bool,
    pub windows: u16,
    pub has_urgent: bool,
    pub window_classes: Vec<String>,
}

fn resolve_workspace_icons(window_classes: &[String]) -> Vec<XdgIcon> {
    window_classes
        .iter()
        .map(|class| class.to_lowercase())
        .unique()
        .map(|class_lower| {
            xdg_icons::get_icon_from_name(&class_lower).unwrap_or_else(xdg_icons::fallback_icon)
        })
        .collect()
}

#[derive(Debug, Clone)]
pub enum Message {
    ServiceEvent(Box<ServiceEvent<CompositorService>>),
    ChangeWorkspace(i32),
    FocusNamedWorkspace(String),
    ToggleSpecialWorkspace(String),
    Scroll(i32, Option<String>),
    ConfigReloaded(WorkspacesModuleConfig),
    ScrollAccumulator(f32, Option<String>),
    IconCacheWarmed,
}

/// Accumulated scroll (already invert-adjusted by the view) needed before a
/// workspace switch fires.
const SCROLL_SENSIBILITY: f32 = 3.0;

fn scroll_direction(accumulator: f32) -> Option<i32> {
    if accumulator >= SCROLL_SENSIBILITY {
        Some(1)
    } else if accumulator <= -SCROLL_SENSIBILITY {
        Some(-1)
    } else {
        None
    }
}

pub struct Workspaces {
    config: WorkspacesModuleConfig,
    service: Option<CompositorService>,
    ui_workspaces: Vec<UiWorkspace>,
    scroll_accumulator: f32,
}

fn calculate_ui_workspaces(
    config: &WorkspacesModuleConfig,
    state: &CompositorState,
) -> Vec<UiWorkspace> {
    let active_ids: HashSet<i32> = state.active_workspace_ids.iter().copied().collect();
    let monitors = &state.monitors;
    let monitor_order = monitors
        .iter()
        .enumerate()
        .map(|(idx, monitor)| (monitor.name.clone(), idx))
        .collect::<HashMap<_, _>>();

    let workspaces = state
        .workspaces
        .clone()
        .into_iter()
        .unique_by(|w| {
            if w.id > 0 {
                format!("id:{}", w.id)
            } else {
                format!("name:{}", w.name)
            }
        })
        .collect_vec();

    let collect_icons = config.indicator_format == WorkspaceIndicatorFormat::NameAndIcons;
    let mut result: Vec<UiWorkspace> = Vec::with_capacity(workspaces.len());
    let (special, normal): (Vec<_>, Vec<_>) = workspaces.into_iter().partition(|w| w.is_special);

    // map special workspaces
    if !config.disable_special_workspaces {
        for w in special {
            // Special workspaces are active if they are assigned to any monitor.
            // Currently a special and normal workspace can be active at the same time on the same monitor.
            let active = monitors.iter().any(|m| m.special_workspace_name == w.name);
            result.push(UiWorkspace {
                id: w.id,
                index: w.index,
                name: w
                    .name
                    .split(':')
                    .next_back()
                    .map_or_else(String::new, |s| s.to_owned()),
                monitor_id: w.monitor_id,
                monitor: w.monitor,
                displayed: if active {
                    Displayed::Active
                } else {
                    Displayed::Hidden
                },
                windows: w.windows,
                has_urgent: w.has_urgent,
                is_special: true,
                icons: collect_icons.then(|| resolve_workspace_icons(&w.window_classes)),
            });
        }
    }

    if config.enable_virtual_desktops {
        let monitor_count = monitors.len().max(1);
        let mut virtual_desktops: HashMap<i32, VirtualDesktop> = HashMap::new();
        // Only numbered workspaces fold into virtual desktops.
        let (numbered, named): (Vec<_>, Vec<_>) = normal.into_iter().partition(|w| w.id > 0);

        for w in numbered {
            let vdesk_id = ((w.id - 1) / monitor_count as i32) + 1;
            let is_active = active_ids.contains(&w.id);

            if let Some(vdesk) = virtual_desktops.get_mut(&vdesk_id) {
                vdesk.windows += w.windows;
                vdesk.active = vdesk.active || is_active;
                vdesk.has_urgent = vdesk.has_urgent || w.has_urgent;
                vdesk.window_classes.extend(w.window_classes);
            } else {
                virtual_desktops.insert(
                    vdesk_id,
                    VirtualDesktop {
                        active: is_active,
                        windows: w.windows,
                        has_urgent: w.has_urgent,
                        window_classes: w.window_classes,
                    },
                );
            }
        }

        virtual_desktops.into_iter().for_each(|(id, vdesk)| {
            let idx = (id - 1) as usize;
            let display_name = config
                .workspace_names
                .get(idx)
                .cloned()
                .unwrap_or_else(|| id.to_string());

            result.push(UiWorkspace {
                id,
                index: id,
                name: display_name,
                monitor_id: None,
                monitor: String::new(),
                displayed: if vdesk.active {
                    Displayed::Active
                } else {
                    Displayed::Hidden
                },
                windows: vdesk.windows,
                has_urgent: vdesk.has_urgent,
                is_special: false,
                icons: collect_icons.then(|| resolve_workspace_icons(&vdesk.window_classes)),
            });
        });

        for w in named {
            let displayed = display_state(monitors, &active_ids, w.id, &w.name);

            result.push(UiWorkspace {
                id: w.id,
                index: w.index,
                name: w.name,
                monitor_id: w.monitor_id,
                monitor: w.monitor,
                displayed,
                windows: w.windows,
                has_urgent: w.has_urgent,
                is_special: false,
                icons: collect_icons.then(|| resolve_workspace_icons(&w.window_classes)),
            });
        }
    } else {
        for w in normal {
            let displayed = display_state(monitors, &active_ids, w.id, &w.name);

            let display_name = if w.id > 0 {
                let idx = (w.id - 1) as usize;
                config
                    .workspace_names
                    .get(idx)
                    .cloned()
                    .or(Some(w.name))
                    .unwrap_or_else(|| w.id.to_string())
            } else {
                w.name
            };

            result.push(UiWorkspace {
                id: w.id,
                index: w.index,
                name: display_name,
                monitor_id: w.monitor_id,
                monitor: w.monitor,
                displayed,
                windows: w.windows,
                has_urgent: w.has_urgent,
                is_special: false,
                icons: collect_icons.then(|| resolve_workspace_icons(&w.window_classes)),
            });
        }
    }

    if config.enable_workspace_filling && !result.is_empty() {
        let existing_indices = result.iter().map(|w| w.index).collect_vec();
        let mut max_index = *existing_indices
            .iter()
            .filter(|&&idx| idx > 0)
            .max()
            .unwrap_or(&0);

        if let Some(max_cfg) = config.max_workspaces
            && max_cfg > max_index as u32
        {
            max_index = max_cfg as i32;
        }

        let missing_indices: Vec<i32> = (1..=max_index)
            .filter(|idx| !existing_indices.contains(idx))
            .collect();

        for index in missing_indices {
            let display_name = if index > 0 {
                let name_idx = (index - 1) as usize;
                config
                    .workspace_names
                    .get(name_idx)
                    .cloned()
                    .unwrap_or_else(|| index.to_string())
            } else {
                index.to_string()
            };

            result.push(UiWorkspace {
                id: index,
                index,
                name: display_name,
                monitor_id: None,
                monitor: String::new(),
                displayed: Displayed::Hidden,
                windows: 0,
                has_urgent: false,
                is_special: false,
                icons: None,
            });
        }
    }

    if config.group_by_monitor {
        result.sort_by(|a, b| {
            let a_order = monitor_order.get(&a.monitor).copied().unwrap_or(usize::MAX);
            let b_order = monitor_order.get(&b.monitor).copied().unwrap_or(usize::MAX);

            a_order
                .cmp(&b_order)
                .then(a.index.cmp(&b.index))
                .then(a.id.cmp(&b.id))
        });
    } else {
        result.sort_by(|a, b| a.index.cmp(&b.index).then(a.id.cmp(&b.id)));
    }

    result
}

#[allow(clippy::too_many_arguments)]
fn workspace_button<'a>(
    theme: &AshellTheme,
    name: String,
    icons: Vec<XdgIcon>,
    font_size: f32,
    empty: bool,
    urgent: bool,
    active: bool,
    color: Option<Option<AppearanceColor>>,
    width: Length,
    padding: f32,
    height: f32,
    on_press: Message,
) -> Element<'a, Message> {
    let inner: Element<'a, Message> = if icons.is_empty() {
        text(name).size(font_size).into()
    } else {
        let icon_size = font_size + 4.0;
        let children: Vec<Element<'a, Message>> =
            std::iter::once(text(name).size(font_size).into())
                .chain(icons.into_iter().map(|i| {
                    match i {
                        XdgIcon::Svg { handle, .. } => Svg::new(handle)
                            .height(Length::Fixed(icon_size))
                            .width(Length::Shrink)
                            .into(),
                        XdgIcon::Image(handle) => Image::new(handle)
                            .height(Length::Fixed(icon_size))
                            .width(Length::Shrink)
                            .into(),
                        XdgIcon::NerdFont(si) => icon(si).size(icon_size).into(),
                    }
                }))
                .collect();
        Row::with_children(children)
            .spacing(theme.space.xxs)
            .align_y(alignment::Vertical::Center)
            .into()
    };

    button(
        container(inner)
            .align_x(alignment::Horizontal::Center)
            .align_y(alignment::Vertical::Center),
    )
    .style(theme.workspace_button_style(empty, urgent, active, color, height))
    .padding([0.0, padding])
    .on_press(on_press)
    .width(width)
    .height(height)
    .into()
}

impl Workspaces {
    pub fn new(config: WorkspacesModuleConfig) -> Self {
        set_collect_window_classes(
            config.indicator_format == WorkspaceIndicatorFormat::NameAndIcons,
        );
        Self {
            config,
            service: None,
            ui_workspaces: Vec::new(),
            scroll_accumulator: 0.,
        }
    }

    pub fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::ServiceEvent(event) => {
                match *event {
                    ServiceEvent::Init(s) => {
                        self.service = Some(s);
                        self.recalculate_ui_workspaces();
                    }
                    ServiceEvent::Update(e) => {
                        if let Some(s) = &mut self.service {
                            s.update(e);
                            self.recalculate_ui_workspaces();
                        }
                    }
                    _ => {}
                }
                iced::Task::none()
            }
            Message::ChangeWorkspace(id) => {
                if let Some(service) = &mut self.service {
                    let already_active = self
                        .ui_workspaces
                        .iter()
                        .any(|w| w.displayed == Displayed::Active && w.id == id);

                    if !already_active {
                        if self.config.enable_virtual_desktops {
                            return service
                                .command(CompositorCommand::CustomDispatch(
                                    "vdesk".to_string(),
                                    id.to_string(),
                                ))
                                .map(|event| Message::ServiceEvent(Box::new(event)));
                        }
                        return service
                            .command(CompositorCommand::FocusWorkspace(id))
                            .map(|event| Message::ServiceEvent(Box::new(event)));
                    }
                }
                iced::Task::none()
            }
            Message::FocusNamedWorkspace(name) => {
                let already_active = self
                    .ui_workspaces
                    .iter()
                    .any(|w| w.displayed == Displayed::Active && w.name == name);

                if let Some(service) = &mut self.service
                    && !already_active
                {
                    return service
                        .command(CompositorCommand::FocusNamedWorkspace(name))
                        .map(|event| Message::ServiceEvent(Box::new(event)));
                }
                iced::Task::none()
            }
            Message::ToggleSpecialWorkspace(name) => {
                if let Some(service) = &mut self.service {
                    return service
                        .command(CompositorCommand::ToggleSpecialWorkspace(name))
                        .map(|event| Message::ServiceEvent(Box::new(event)));
                }
                iced::Task::none()
            }
            Message::Scroll(direction, monitor) => {
                self.scroll_accumulator = 0.;

                match self.scroll_target(direction, monitor.as_deref()) {
                    Some(next) => {
                        let message = next.press_message();
                        self.update(message)
                    }
                    None => iced::Task::none(),
                }
            }
            Message::ConfigReloaded(cfg) => {
                let icons_enabled = cfg.indicator_format == WorkspaceIndicatorFormat::NameAndIcons;
                set_collect_window_classes(icons_enabled);
                self.config = cfg;
                if icons_enabled {
                    // Refresh only once the indexes are warm, so resolution
                    // reads cached data instead of scanning on this thread.
                    iced::Task::perform(xdg_icons::warm_cache_async(), |()| {
                        Message::IconCacheWarmed
                    })
                } else {
                    self.recalculate_ui_workspaces();
                    iced::Task::none()
                }
            }
            Message::IconCacheWarmed => {
                self.recalculate_ui_workspaces();
                iced::Task::none()
            }
            Message::ScrollAccumulator(value, monitor) => {
                if value == 0. {
                    return iced::Task::none();
                }
                self.scroll_accumulator += value;

                match scroll_direction(self.scroll_accumulator) {
                    Some(direction) => self.update(Message::Scroll(direction, monitor)),
                    None => iced::Task::none(),
                }
            }
        }
    }

    fn scroll_target(&self, direction: i32, monitor: Option<&str>) -> Option<&UiWorkspace> {
        // Start from the scrolled bar's monitor (Active, else Visible), so
        // each bar scrolls its own monitor; fall back to the global active.
        //
        // Special workspaces are skipped throughout: an open one is Active
        // and sorts to the front of `ui_workspaces`, so it would win this
        // search and anchor navigation on itself instead of the focused
        // workspace.
        let pos = monitor
            .and_then(|name| {
                self.ui_workspaces.iter().position(|w| {
                    !w.is_special
                        && !w.monitor.is_empty()
                        && name == w.monitor.as_str()
                        && matches!(w.displayed, Displayed::Active | Displayed::Visible)
                })
            })
            .or_else(|| {
                self.ui_workspaces
                    .iter()
                    .position(|w| !w.is_special && w.displayed == Displayed::Active)
            })?;

        let current_monitor = self.ui_workspaces[pos].monitor.clone();
        let current_monitor_id = self.ui_workspaces[pos].monitor_id;

        let restrict_to_monitor = matches!(
            self.config.visibility_mode,
            WorkspaceVisibilityMode::MonitorSpecific
                | WorkspaceVisibilityMode::MonitorSpecificExclusive
        );

        let in_current_group = |w: &&UiWorkspace| -> bool {
            // Special workspaces are toggled, not focused, so scrolling
            // must never land on one and dispatch `ChangeWorkspace`.
            if w.is_special {
                return false;
            }

            if !restrict_to_monitor {
                return true;
            }

            if let Some(w_monitor_id) = w.monitor_id
                && let Some(active_monitor_id) = current_monitor_id
            {
                return w_monitor_id == active_monitor_id;
            }

            if !w.monitor.is_empty() && !current_monitor.is_empty() {
                return w.monitor == current_monitor;
            }

            // monitor doesn't seem to contain any useful info, so assume it's part of the group
            true
        };

        // Navigate by position in the already-sorted ui_workspaces
        // vector, which represents exact visual order regardless of
        // group_by_monitor or visibility_mode configuration.
        if direction > 0 {
            self.ui_workspaces[..pos]
                .iter()
                .rev()
                .find(|w| in_current_group(w))
        } else {
            self.ui_workspaces[pos + 1..]
                .iter()
                .find(|w| in_current_group(w))
        }
    }

    fn recalculate_ui_workspaces(&mut self) {
        if let Some(service) = &self.service {
            self.ui_workspaces = calculate_ui_workspaces(&self.config, service);
        }
    }

    pub fn view<'a>(&'a self, id: SurfaceId, outputs: &Outputs) -> Element<'a, Message> {
        let monitor_name = outputs.get_monitor_name(id);

        let row = use_theme(|theme| {
            let font_size = theme.module_font_size(&ModuleName::Workspaces, theme.font_size.xs);
            let height = workspace_button_height(&theme.space, &theme.font_size, font_size);
            let grow = height - theme.space.md;
            Row::with_children(
                self.ui_workspaces
                    .iter()
                    .filter_map(|w| {
                        // Compare canonical compositor names by equality, not
                        // substring containment. Both `monitor_name` (the
                        // bar's surface output) and `w.monitor` (the workspace's
                        // home output) come from the compositor as canonical
                        // names, so equality is the correct relation. Using
                        // `.contains()` falsely matches any pair where one
                        // name is a substring of the other — most commonly
                        // `eDP-1` vs `DP-1`, causing the laptop bar to leak
                        // the external monitor's workspaces in and stop
                        // tracking its own focused workspace.
                        let monitor_matches = monitor_name.is_none_or(|n| n == w.monitor.as_str());
                        let show = match self.config.visibility_mode {
                            WorkspaceVisibilityMode::All => true,
                            WorkspaceVisibilityMode::MonitorSpecific => {
                                monitor_matches || !outputs.has_name(&w.monitor)
                            }
                            WorkspaceVisibilityMode::MonitorSpecificExclusive => monitor_matches,
                        };

                        if show {
                            let empty = w.windows == 0;
                            let urgent = w.has_urgent;
                            let active = w.displayed == Displayed::Active;
                            let color_index = if self.config.enable_virtual_desktops {
                                Some(w.id as i128)
                            } else {
                                w.monitor_id
                            };

                            let color = color_index.map(|i| {
                                let colors = if w.is_special {
                                    theme
                                        .special_workspace_colors
                                        .as_ref()
                                        .unwrap_or(&theme.workspace_colors)
                                } else {
                                    &theme.workspace_colors
                                };
                                colors.get(i as usize).copied()
                            });

                            {
                                let name = w.name.clone();
                                let icons = w.icons.clone().unwrap_or_default();
                                let has_icons = !icons.is_empty();
                                let on_press = w.press_message();

                                // Numbered workspaces animate to a fixed width; icon
                                // and named workspaces size to their content instead.
                                let numbered = w.id > 0
                                    && !has_icons
                                    && !w.name.is_empty()
                                    && w.name.chars().all(|c| c.is_ascii_digit());

                                Some(if numbered {
                                    let target_width = grow
                                        + match (&w.displayed, urgent) {
                                            (Displayed::Active, _) => theme.space.xl,
                                            (Displayed::Visible, _) | (Displayed::Hidden, true) => {
                                                theme.space.lg
                                            }
                                            (Displayed::Hidden, false) => theme.space.md,
                                        };

                                    if theme.animations_enabled {
                                        AnimationBuilder::new(target_width, move |width| {
                                            let name = name.clone();
                                            let icons = icons.clone();
                                            let on_press = on_press.clone();
                                            use_theme(move |theme| {
                                                workspace_button(
                                                    theme,
                                                    name.clone(),
                                                    icons.clone(),
                                                    font_size,
                                                    empty,
                                                    urgent,
                                                    active,
                                                    color,
                                                    Length::Fixed(width),
                                                    0.0,
                                                    height,
                                                    on_press.clone(),
                                                )
                                            })
                                        })
                                        .animates_layout(true)
                                        .animation(Easing::EASE.very_quick())
                                        .into()
                                    } else {
                                        workspace_button(
                                            theme,
                                            name,
                                            icons,
                                            font_size,
                                            empty,
                                            urgent,
                                            active,
                                            color,
                                            Length::Fixed(target_width),
                                            0.0,
                                            height,
                                            on_press,
                                        )
                                    }
                                } else {
                                    let target_padding = match (&w.displayed, urgent) {
                                        (Displayed::Active, _) => theme.space.md,
                                        (Displayed::Visible, _) | (Displayed::Hidden, true) => {
                                            theme.space.sm
                                        }
                                        (Displayed::Hidden, false) => theme.space.xs,
                                    };

                                    if theme.animations_enabled {
                                        AnimationBuilder::new(target_padding, move |padding| {
                                            let name = name.clone();
                                            let icons = icons.clone();
                                            let on_press = on_press.clone();
                                            use_theme(move |theme| {
                                                workspace_button(
                                                    theme,
                                                    name.clone(),
                                                    icons.clone(),
                                                    font_size,
                                                    empty,
                                                    urgent,
                                                    active,
                                                    color,
                                                    Length::Shrink,
                                                    padding,
                                                    height,
                                                    on_press.clone(),
                                                )
                                            })
                                        })
                                        .animates_layout(true)
                                        .animation(Easing::EASE.very_quick())
                                        .into()
                                    } else {
                                        workspace_button(
                                            theme,
                                            name,
                                            icons,
                                            font_size,
                                            empty,
                                            urgent,
                                            active,
                                            color,
                                            Length::Shrink,
                                            target_padding,
                                            height,
                                            on_press,
                                        )
                                    }
                                })
                            }
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>(),
            )
            .spacing(theme.module_spacing(&ModuleName::Workspaces, theme.space.xxs))
        });

        let scroll_monitor = monitor_name.map(str::to_owned);

        MouseArea::new(row)
            .on_scroll(move |direction| {
                // Always accumulate here; `update` decides once the threshold
                // is crossed. The view's captured accumulator is stale by a
                // frame, so it must not make the decision.
                let (y, invert) = match direction {
                    iced::mouse::ScrollDelta::Lines { y: 0.0, .. } => {
                        return Message::ScrollAccumulator(0., scroll_monitor.clone());
                    }
                    iced::mouse::ScrollDelta::Lines { y, .. } => (
                        y,
                        matches!(
                            self.config.invert_scroll_direction,
                            Some(InvertScrollDirection::All | InvertScrollDirection::Mouse)
                        ),
                    ),
                    iced::mouse::ScrollDelta::Pixels { y: 0.0, .. } => {
                        return Message::ScrollAccumulator(0., scroll_monitor.clone());
                    }
                    iced::mouse::ScrollDelta::Pixels { y, .. } => (
                        y,
                        matches!(
                            self.config.invert_scroll_direction,
                            Some(InvertScrollDirection::All | InvertScrollDirection::Trackpad)
                        ),
                    ),
                };
                Message::ScrollAccumulator(if invert { -y } else { y }, scroll_monitor.clone())
            })
            .into()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        CompositorService::subscribe().map(|event| Message::ServiceEvent(Box::new(event)))
    }
}

#[cfg(test)]
mod tests {
    use super::{SCROLL_SENSIBILITY, scroll_direction};

    #[test]
    fn scroll_direction_fires_only_at_the_threshold() {
        assert_eq!(scroll_direction(0.0), None);
        assert_eq!(scroll_direction(SCROLL_SENSIBILITY - 0.1), None);
        assert_eq!(scroll_direction(SCROLL_SENSIBILITY), Some(1));
        assert_eq!(scroll_direction(SCROLL_SENSIBILITY + 10.0), Some(1));
        assert_eq!(scroll_direction(-(SCROLL_SENSIBILITY - 0.1)), None);
        assert_eq!(scroll_direction(-SCROLL_SENSIBILITY), Some(-1));
    }
}
