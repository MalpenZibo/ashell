use crate::{
    components::{ButtonUIRef, Centerbox, menu::MenuType},
    config::{self, BarSurface, Config, ModuleName, Modules, Surface, WorkspaceIndicatorFormat},
    get_log_spec,
    ipc::{IpcCommand, IpcEvent},
    modules::{
        self,
        custom_module::Custom,
        keyboard_layout::KeyboardLayout,
        keyboard_locks::KeyboardLocks,
        keyboard_submap::KeyboardSubmap,
        media_player::MediaPlayer,
        minimap::Minimap,
        notifications::Notifications,
        privacy::Privacy,
        settings::{self, PasswordDialog, Settings},
        system_info::SystemInfo,
        tempo::Tempo,
        tray::TrayModule,
        updates::Updates,
        window_title::WindowTitle,
        workspaces::Workspaces,
    },
    osd::{self, Osd},
    outputs::{HasOutput, Outputs},
    services::{ReadOnlyService, network::PasswordRequestId, xdg_icons},
    theme::{AshellTheme, BarLayout, Paint, backdrop_color, darken_color, init_theme, use_theme},
};
use ashell_i18n::{Localizer, init_localizer};
use flexi_logger::LoggerHandle;
use iced::futures::StreamExt;
use iced::{
    Alignment, Element, Length, OutputEvent, Subscription, SurfaceId, Task, Theme,
    event::listen_with,
    keyboard,
    widget::{Row, blur_container, container, mouse_area},
};
use log::{debug, info, warn};
use std::{collections::HashMap, path::PathBuf};

const OSD_WIDTH: u32 = 250;
const OSD_HEIGHT: u32 = 64;

/// Where the settings button likely is, before it was ever pressed: the menu
/// opens at the left edge for a module on the left, the right edge otherwise.
fn settings_button_guess(modules: &Modules) -> ButtonUIRef {
    let left = modules
        .left
        .iter()
        .any(|module| module.contains(&ModuleName::Settings));

    ButtonUIRef {
        position: iced::Point::new(if left { 0.0 } else { f32::MAX }, 0.0),
        viewport: (0.0, 0.0),
    }
}

fn resolve_localizer(config: &Config) -> Localizer {
    Localizer::resolve(
        config.language.as_deref(),
        config.region.as_deref(),
        crate::i18n::CATALOGS,
    )
}

pub struct GeneralConfig {
    outputs: config::Outputs,
    pub modules: Modules,
    pub layer: config::Layer,
    enable_esc_key: bool,
}

pub struct App {
    config_path: PathBuf,
    logger: LoggerHandle,
    pub general_config: GeneralConfig,
    pub outputs: Outputs,
    pub custom: HashMap<String, Custom>,
    pub updates: Option<Updates>,
    pub workspaces: Workspaces,
    pub window_title: WindowTitle,
    pub minimap: Minimap,
    pub system_info: SystemInfo,
    pub keyboard_layout: KeyboardLayout,
    pub keyboard_submap: KeyboardSubmap,
    pub keyboard_locks: KeyboardLocks,
    pub tray: TrayModule,
    pub tempo: Tempo,
    pub privacy: Privacy,
    pub settings: Settings,
    pub media_player: MediaPlayer,
    pub notifications: Notifications,
    pub osd: Osd,
    /// Where the settings menu was last opened from, to show a password
    /// request there.
    settings_menu_anchor: Option<(SurfaceId, ButtonUIRef)>,
    /// The open settings menu was opened for a password request: it closes
    /// once the request ends.
    settings_menu_for_request: bool,
    /// That menu has neither the keyboard nor the focus until it is pressed.
    settings_menu_awaits_press: bool,
}

mod message;
mod osd_info;

pub use message::Message;

impl App {
    pub fn new(
        (logger, config, config_path): (LoggerHandle, Config, PathBuf),
    ) -> impl FnOnce() -> (Self, Task<Message>) {
        move || {
            let mut outputs = Outputs::new(
                BarLayout::from_appearance(&config.appearance, &config.modules),
                config.position,
                config.layer,
                config.appearance.scale_factor,
            );
            outputs.set_animations_enabled(config.animations.enabled);

            let custom = config
                .custom_modules
                .clone()
                .into_iter()
                .map(|o| (o.name.clone(), Custom::new(o)))
                .collect();

            init_theme(AshellTheme::new(
                config.position,
                &config.appearance,
                &config.modules,
                &config.animations,
            ));
            init_localizer(resolve_localizer(&config));

            let notifications = Notifications::new(config.notifications, config.animations.enabled);

            let needs_icons = config.modules.contains(&ModuleName::Tray)
                || config.workspaces.indicator_format == WorkspaceIndicatorFormat::NameAndIcons;
            let warm_icons = if needs_icons {
                Task::perform(xdg_icons::warm_cache_async(), |()| ()).discard()
            } else {
                Task::none()
            };

            (
                App {
                    config_path,
                    logger,
                    general_config: GeneralConfig {
                        outputs: config.outputs,
                        modules: config.modules,
                        layer: config.layer,
                        enable_esc_key: config.enable_esc_key,
                    },
                    outputs,
                    custom,
                    updates: config.updates.map(Updates::new),
                    workspaces: Workspaces::new(config.workspaces),
                    window_title: WindowTitle::new(config.window_title),
                    minimap: Minimap::new(),
                    system_info: SystemInfo::new(config.system_info),
                    keyboard_layout: KeyboardLayout::new(config.keyboard_layout),
                    keyboard_submap: KeyboardSubmap::default(),
                    keyboard_locks: KeyboardLocks::new(config.keyboard_locks),
                    tray: TrayModule::new(config.tray),
                    tempo: Tempo::new(config.tempo),
                    privacy: Privacy::default(),
                    settings: Settings::new(config.settings),
                    notifications,
                    media_player: MediaPlayer::new(config.media_player),
                    osd: Osd::new(config.osd),
                    settings_menu_anchor: None,
                    settings_menu_for_request: false,
                    settings_menu_awaits_press: false,
                },
                warm_icons,
            )
        }
    }

    fn refresh_config(&mut self, config: Box<Config>) -> Task<Message> {
        init_theme(AshellTheme::new(
            config.position,
            &config.appearance,
            &config.modules,
            &config.animations,
        ));
        init_localizer(resolve_localizer(&config));
        self.general_config = GeneralConfig {
            outputs: config.outputs,
            modules: config.modules,
            layer: config.layer,
            enable_esc_key: config.enable_esc_key,
        };
        // A reload can drop a module or reset its listen data, removing the
        // hover target of an open tooltip: no unhover would ever close it.
        let close_custom_tooltips = Task::batch(
            self.custom
                .keys()
                .map(|name| {
                    self.outputs.close_all_menu_if(
                        MenuType::CustomTooltip(name.clone()),
                        self.general_config.enable_esc_key,
                    )
                })
                .collect::<Vec<_>>(),
        );
        let mut previous = std::mem::take(&mut self.custom);
        self.custom = config
            .custom_modules
            .into_iter()
            .map(|o| {
                let prev = previous.remove(&o.name);
                (o.name.clone(), Custom::reconfigure(prev, o))
            })
            .collect();
        let existing_updates = self.updates.take();
        self.updates = config.updates.map(|updates_config| {
            let mut updates =
                existing_updates.unwrap_or_else(|| Updates::new(updates_config.clone()));
            updates.update(modules::updates::Message::ConfigReloaded(updates_config));
            updates
        });

        let workspaces_task = self
            .workspaces
            .update(modules::workspaces::Message::ConfigReloaded(
                config.workspaces,
            ))
            .map(Message::Workspaces);

        self.window_title
            .update(modules::window_title::Message::ConfigReloaded(
                config.window_title,
            ));

        self.minimap
            .update(modules::minimap::Message::ConfigReloaded);

        self.system_info
            .update(modules::system_info::Message::ConfigReloaded(
                config.system_info,
            ));

        let _ = self
            .keyboard_layout
            .update(modules::keyboard_layout::Message::ConfigReloaded(
                config.keyboard_layout,
            ))
            .map(Message::KeyboardLayout);

        self.keyboard_locks
            .update(modules::keyboard_locks::Message::ConfigReloaded(
                config.keyboard_locks,
            ));

        self.tempo
            .update(modules::tempo::Message::ConfigReloaded(config.tempo));
        self.settings
            .update(modules::settings::Message::ConfigReloaded(Box::new(
                config.settings,
            )));
        let password_task = self.sync_password_request(false);
        self.media_player
            .update(modules::media_player::Message::ConfigReloaded(
                config.media_player,
            ));
        self.outputs
            .set_animations_enabled(config.animations.enabled);
        self.notifications
            .set_animations_enabled(config.animations.enabled);
        let notifications_task = self.update(Message::Notifications(
            modules::notifications::Message::ConfigReloaded(config.notifications),
        ));
        self.tray
            .update(modules::tray::Message::ConfigReloaded(config.tray));
        self.osd.update(osd::Message::ConfigReloaded(config.osd));

        Task::batch([
            close_custom_tooltips,
            workspaces_task,
            notifications_task,
            password_task,
        ])
    }

    /// Shows the password request the settings module has now, or ends the
    /// password dialog: the one of a request no longer pending, or the one the
    /// user just closed when `dialog_closed`.
    fn sync_password_request(&mut self, dialog_closed: bool) -> Task<Message> {
        let menu = self.outputs.open_menu_of_type(&MenuType::Settings);
        match self.settings.sync_password_request(menu.is_some()) {
            PasswordDialog::Shown => match menu {
                Some(menu) => self.focus_password_request(menu),
                None => self.open_settings_for_password_request(),
            },
            PasswordDialog::Closed => self.password_dialog_closed(menu),
            PasswordDialog::Unchanged if dialog_closed => self.password_dialog_closed(menu),
            PasswordDialog::Unchanged => Task::none(),
        }
    }

    /// Gives the settings menu `menu` the keyboard and focuses the password
    /// input. The focus waits for the next update: widget operations run
    /// before the surfaces requested in the same update exist.
    fn focus_password_request(&self, menu: SurfaceId) -> Task<Message> {
        Task::batch(vec![
            self.outputs.request_keyboard(menu),
            Task::perform(tokio::task::yield_now(), |()| {
                Message::Settings(modules::settings::Message::FocusPasswordInput)
            }),
        ])
    }

    /// Closes the settings menu `menu` if it was opened for the request that
    /// ended. Otherwise releases its keyboard, unless Escape needs it.
    fn password_dialog_closed(&mut self, menu: Option<SurfaceId>) -> Task<Message> {
        let for_request = std::mem::take(&mut self.settings_menu_for_request);
        self.settings_menu_awaits_press = false;
        let enable_esc_key = self.general_config.enable_esc_key;
        match menu {
            Some(menu) if for_request => self.outputs.close_menu(menu, None, enable_esc_key),
            Some(menu) if !enable_esc_key => self.outputs.release_keyboard(menu),
            _ => Task::none(),
        }
    }

    /// Opens the settings menu on the password dialog: where it was last
    /// opened, or else on the first bar. With the bar hidden or no bar at all,
    /// the requests are left to other agents.
    fn open_settings_for_password_request(&mut self) -> Task<Message> {
        if !self.outputs.bar_is_shown() {
            info!("The bar is hidden, leaving the Wi-Fi password requests to other agents");
            self.settings.decline_password_requests();
            return Task::none();
        }

        let anchor = self
            .settings_menu_anchor
            .filter(|(id, _)| matches!(self.outputs.has(*id), Some(HasOutput::Main)))
            .or_else(|| {
                self.outputs
                    .first_bar()
                    .map(|id| (id, settings_button_guess(&self.general_config.modules)))
            });
        let Some((id, button_ui_ref)) = anchor else {
            warn!("No bar to ask for a Wi-Fi password on, leaving it to other agents");
            self.settings.decline_password_requests();
            return Task::none();
        };

        self.toggle_settings_menu(id, button_ui_ref, true)
    }

    /// Toggles the settings menu of the bar `id`. One opened `for_request`
    /// takes neither the keyboard nor the focus, since the user may be typing
    /// in another app and their text and Enter would become the passphrase:
    /// it takes them once pressed.
    fn toggle_settings_menu(
        &mut self,
        id: SurfaceId,
        button_ui_ref: ButtonUIRef,
        for_request: bool,
    ) -> Task<Message> {
        self.settings_menu_anchor = Some((id, button_ui_ref));
        self.settings_menu_for_request = for_request;
        self.settings_menu_awaits_press = false;

        let opened = match self.settings.update(modules::settings::Message::MenuOpened) {
            modules::settings::Action::Command(task) => task.map(Message::Settings),
            _ => Task::none(),
        };
        let toggle = self.outputs.toggle_menu(
            id,
            MenuType::Settings,
            button_ui_ref,
            self.general_config.enable_esc_key && !for_request,
        );
        let keyboard = match self.outputs.open_menu_of_type(&MenuType::Settings) {
            Some(menu) if self.settings.shows_password_request() && for_request => {
                self.settings_menu_awaits_press = true;
                // A surface reused from a menu still closing, or of another
                // type, may have the keyboard already
                self.outputs.release_keyboard(menu)
            }
            Some(menu) if self.settings.shows_password_request() => {
                self.focus_password_request(menu)
            }
            _ => Task::none(),
        };

        Task::batch(vec![opened, toggle, keyboard])
    }

    pub fn theme(&self, id: SurfaceId) -> Theme {
        let surface = self
            .outputs
            .has(id)
            .map_or(Surface::Bar, |output| output.surface());

        use_theme(|t| t.surface(surface).iced_theme.clone())
    }

    pub fn scale_factor(&self, _id: SurfaceId) -> f32 {
        use_theme(|t| t.scale_factor) as f32
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let password_menu = self.password_menu();
        let task = self.handle(message);

        match password_menu {
            Some(password_menu) => Task::batch(vec![task, self.password_menu_left(password_menu)]),
            None => task,
        }
    }

    /// The password request shown in an open settings menu, and the bar of
    /// that menu.
    fn password_menu(&self) -> Option<(PasswordRequestId, SurfaceId)> {
        let request = self.settings.shown_password_request()?;
        let menu = self.outputs.open_menu_of_type(&MenuType::Settings)?;
        Some((request, self.outputs.bar_of(menu)?))
    }

    /// Ends the dialog of `request` when no open settings menu shows it
    /// anymore. A menu closed while its bar is still there was closed by the
    /// user, which cancels the request. A menu lost with its bar (an output
    /// removed, surfaces recreated by a reload) was not: the request shows
    /// again on a bar there is. Either way the next request shows as a new one.
    fn password_menu_left(
        &mut self,
        (request, bar): (PasswordRequestId, SurfaceId),
    ) -> Task<Message> {
        if self.settings.shown_password_request() != Some(request)
            || self
                .outputs
                .open_menu_of_type(&MenuType::Settings)
                .is_some()
        {
            return Task::none();
        }

        let closed_by_user = matches!(self.outputs.has(bar), Some(HasOutput::Main));
        self.settings.close_password_request(closed_by_user);
        self.settings_menu_for_request = false;
        self.settings_menu_awaits_press = false;
        self.sync_password_request(false)
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ConfigChanged(config) => {
                info!("New config: {config:?}");
                let mut tasks = Vec::new();
                info!(
                    "Current outputs: {:?}, new outputs: {:?}",
                    self.general_config.outputs, config.outputs
                );
                let (bar_position, bar_layout, scale_factor) =
                    use_theme(|t| (t.bar_position, t.bar_layout, t.scale_factor));
                let new_layout = BarLayout::from_appearance(&config.appearance, &config.modules);
                if self.general_config.outputs != config.outputs
                    || bar_position != config.position
                    || bar_layout != new_layout
                    || scale_factor != config.appearance.scale_factor
                    || self.general_config.layer != config.layer
                {
                    warn!("Outputs changed, syncing");
                    tasks.push(self.outputs.sync(
                        new_layout,
                        &config.outputs,
                        config.position,
                        config.layer,
                        config.appearance.scale_factor,
                    ));
                }

                self.logger
                    .set_new_spec(get_log_spec(&config.logging.level));
                tasks.push(self.refresh_config(config));

                Task::batch(tasks)
            }
            Message::ToggleMenu(MenuType::Settings, id, button_ui_ref) => {
                self.toggle_settings_menu(id, button_ui_ref, false)
            }
            Message::PasswordMenuPressed(surface) => {
                match self.outputs.open_menu_of_type(&MenuType::Settings) {
                    Some(menu)
                        if self.settings_menu_awaits_press
                            && iced::window::Id::from(menu) == surface =>
                    {
                        self.settings_menu_awaits_press = false;
                        self.focus_password_request(menu)
                    }
                    _ => Task::none(),
                }
            }
            Message::ToggleMenu(menu_type, id, button_ui_ref) => {
                let mut cmd = vec![];
                match &menu_type {
                    MenuType::Updates => {
                        if let Some(updates) = self.updates.as_mut() {
                            updates.update(modules::updates::Message::MenuOpened);
                        }
                    }
                    MenuType::Tray(name) => {
                        self.tray
                            .update(modules::tray::Message::MenuOpened(name.clone()));
                    }
                    MenuType::MediaPlayer
                        if !self.outputs.menu_of_type_is_open(&MenuType::MediaPlayer) =>
                    {
                        self.media_player
                            .update(modules::media_player::Message::MenuOpened);
                    }
                    _ => {}
                }
                cmd.push(self.outputs.toggle_menu(
                    id,
                    menu_type,
                    button_ui_ref,
                    self.general_config.enable_esc_key,
                ));

                Task::batch(cmd)
            }
            Message::CloseMenu(id) => {
                self.outputs
                    .close_menu(id, None, self.general_config.enable_esc_key)
            }
            Message::FinishCloseMenu(id) => self.outputs.finish_close_menu(id),
            Message::Custom(name, msg) => {
                let Some(custom) = self.custom.get_mut(&name) else {
                    return Task::none();
                };
                match custom.update(msg) {
                    modules::custom_module::Action::None => Task::none(),
                    modules::custom_module::Action::OpenTooltipMenu(id, ui_ref) => self
                        .outputs
                        .toggle_menu(id, MenuType::CustomTooltip(name), ui_ref, false),
                    modules::custom_module::Action::CloseTooltipMenu(id) => {
                        self.outputs.close_menu(
                            id,
                            Some(MenuType::CustomTooltip(name)),
                            self.general_config.enable_esc_key,
                        )
                    }
                    modules::custom_module::Action::CloseAllTooltipMenus => {
                        self.outputs.close_all_menu_if(
                            MenuType::CustomTooltip(name),
                            self.general_config.enable_esc_key,
                        )
                    }
                }
            }
            Message::Updates(msg) => {
                if let Some(updates) = self.updates.as_mut() {
                    match updates.update(msg) {
                        modules::updates::Action::None => Task::none(),
                        modules::updates::Action::CheckForUpdates(task) => {
                            task.map(Message::Updates)
                        }
                        modules::updates::Action::CloseMenu(id, task) => Task::batch(vec![
                            task.map(Message::Updates),
                            self.outputs.close_menu(
                                id,
                                Some(MenuType::Updates),
                                self.general_config.enable_esc_key,
                            ),
                        ]),
                    }
                } else {
                    Task::none()
                }
            }
            Message::Workspaces(msg) => self.workspaces.update(msg).map(Message::Workspaces),
            Message::WindowTitle(msg) => {
                self.window_title.update(msg);
                Task::none()
            }
            Message::Minimap(msg) => {
                self.minimap.update(msg);
                Task::none()
            }
            Message::SystemInfo(msg) => {
                self.system_info.update(msg);
                Task::none()
            }
            Message::KeyboardLayout(message) => self
                .keyboard_layout
                .update(message)
                .map(Message::KeyboardLayout),
            Message::KeyboardSubmap(message) => {
                self.keyboard_submap.update(message);
                Task::none()
            }
            Message::KeyboardLocks(message) => {
                self.keyboard_locks.update(message);
                Task::none()
            }
            Message::Tray(msg) => match self.tray.update(msg) {
                modules::tray::Action::None => Task::none(),
                modules::tray::Action::ToggleMenu(name, id, button_ui_ref) => {
                    self.outputs.toggle_menu(
                        id,
                        MenuType::Tray(name),
                        button_ui_ref,
                        self.general_config.enable_esc_key,
                    )
                }
                modules::tray::Action::TrayMenuCommand(task) => Task::batch(vec![
                    self.outputs
                        .close_all_menus(self.general_config.enable_esc_key),
                    task.map(Message::Tray),
                ]),
                modules::tray::Action::TrayMenuCommandKeepOpen(task) => task.map(Message::Tray),
                modules::tray::Action::CloseTrayMenus(names) => Task::batch(
                    names
                        .into_iter()
                        .map(|name| {
                            self.outputs.close_all_menu_if(
                                MenuType::Tray(name),
                                self.general_config.enable_esc_key,
                            )
                        })
                        .collect::<Vec<_>>(),
                ),
            },
            Message::Tempo(message) => match self.tempo.update(message) {
                modules::tempo::Action::None => Task::none(),
            },
            Message::Privacy(msg) => {
                self.privacy.update(msg);
                Task::none()
            }
            Message::Settings(message) => match self.settings.update(message) {
                modules::settings::Action::None => Task::none(),
                modules::settings::Action::Command(task) => task.map(Message::Settings),
                modules::settings::Action::CloseMenu(id) => {
                    self.outputs
                        .close_menu(id, None, self.general_config.enable_esc_key)
                }
                modules::settings::Action::RequestKeyboardWithCommand(id, task) => {
                    Task::batch(vec![
                        task.map(Message::Settings),
                        self.outputs.request_keyboard(id),
                    ])
                }
                modules::settings::Action::SyncPasswordRequest => self.sync_password_request(false),
                modules::settings::Action::PasswordDialogClosed(task) => Task::batch(vec![
                    task.map(Message::Settings),
                    self.sync_password_request(true),
                ]),
                modules::settings::Action::OpenTooltipMenu(id, menu_type, ui_ref) => {
                    self.outputs.toggle_menu(id, menu_type, ui_ref, false)
                }
                modules::settings::Action::CloseTooltipMenu(id, menu_type) => self
                    .outputs
                    .close_menu(id, Some(menu_type), self.general_config.enable_esc_key),
                modules::settings::Action::ToggleDnd => {
                    self.notifications.toggle_dnd();
                    Task::none()
                }
            },
            Message::OutputEvent(event) => match event {
                OutputEvent::Added(info) => {
                    info!("Output created: {info:?}");
                    // Keep canonical workspace identity separate from description-based
                    // target matching, which may include monitor serial numbers.
                    let name = info.name.as_str();
                    // Preserve existing targets even when the compositor uses different separators.
                    let description = match info.description {
                        Some(d) => format!("{} {} {} {d}", info.name, info.make, info.model),
                        None => format!("{} {} {}", info.name, info.make, info.model),
                    };

                    let (bar_layout, bar_position, scale_factor) =
                        use_theme(|t| (t.bar_layout, t.bar_position, t.scale_factor));
                    let task = self.outputs.add(
                        bar_layout,
                        &self.general_config.outputs,
                        bar_position,
                        self.general_config.layer,
                        name,
                        &description,
                        info.id,
                        scale_factor,
                    );

                    // After add(), so the output's entry exists to attach the height to.
                    if let Some((_, h)) = info.logical_size {
                        self.outputs.set_output_logical_height(info.id, h as u32);
                    }

                    task
                }
                OutputEvent::Removed(output_id) => {
                    info!("Output destroyed");
                    let (bar_layout, bar_position, scale_factor) =
                        use_theme(|t| (t.bar_layout, t.bar_position, t.scale_factor));
                    self.outputs.remove(
                        bar_layout,
                        bar_position,
                        self.general_config.layer,
                        output_id,
                        scale_factor,
                    )
                }
                OutputEvent::InfoChanged(_) => Task::none(),
                OutputEvent::SurfaceEnteredOutput { surface, output } => {
                    self.outputs.surface_entered_output(surface, output)
                }
                OutputEvent::SurfaceLeftOutput { surface, output } => {
                    self.outputs.surface_left_output(surface, output);
                    Task::none()
                }
            },
            Message::MediaPlayer(msg) => match self.media_player.update(msg) {
                modules::media_player::Action::None => Task::none(),
                modules::media_player::Action::Command(task) => task.map(Message::MediaPlayer),
                modules::media_player::Action::CommandAndCloseMenu(task) => Task::batch(vec![
                    self.outputs
                        .close_all_menus(self.general_config.enable_esc_key),
                    task.map(Message::MediaPlayer),
                ]),
            },
            Message::CloseAllMenus => {
                if self.outputs.menu_is_open() {
                    self.outputs
                        .close_all_menus(self.general_config.enable_esc_key)
                } else {
                    Task::none()
                }
            }
            Message::ResumeFromSleep => {
                let (bar_layout, bar_position, scale_factor) =
                    use_theme(|t| (t.bar_layout, t.bar_position, t.scale_factor));
                self.outputs.sync(
                    bar_layout,
                    &self.general_config.outputs,
                    bar_position,
                    self.general_config.layer,
                    scale_factor,
                )
            }
            Message::Notifications(message) => match self.notifications.update(message) {
                modules::notifications::Action::None => Task::none(),
                modules::notifications::Action::Task(task) => task.map(Message::Notifications),
                modules::notifications::Action::TaskAndCloseMenu(task) => Task::batch(vec![
                    self.outputs
                        .close_all_menus(self.general_config.enable_esc_key),
                    task.map(Message::Notifications),
                ]),
                modules::notifications::Action::Show(task) => {
                    let position = self.notifications.toast_position();
                    // Double width gives the card a runway to fully exit on slide-out.
                    let card_width = crate::components::MenuSize::Medium.size() as u32;
                    let width = card_width * 2;
                    Task::batch(vec![
                        task.map(Message::Notifications),
                        self.outputs.show_toast_layer(width, position),
                    ])
                }
                modules::notifications::Action::Hide(task) => Task::batch(vec![
                    task.map(Message::Notifications),
                    self.outputs.hide_toast_layer(),
                ]),
                modules::notifications::Action::UpdateToastInputRegion(content_size) => {
                    let position = self.notifications.toast_position();
                    self.outputs
                        .update_toast_input_region(content_size, position)
                }
            },
            Message::IpcOsdCommand(cmd) => {
                let mut tasks = vec![];

                // Execute the action via Settings.
                let action = match &cmd {
                    IpcCommand::VolumeUp { .. } => self.settings.volume_adjust(true),
                    IpcCommand::VolumeDown { .. } => self.settings.volume_adjust(false),
                    IpcCommand::VolumeToggleMute { .. } => self.settings.toggle_mute(),
                    IpcCommand::VolumeSetMute { state, .. } => self.settings.set_mute(*state),
                    IpcCommand::MicrophoneUp { .. } => self.settings.microphone_adjust(true),
                    IpcCommand::MicrophoneDown { .. } => self.settings.microphone_adjust(false),
                    IpcCommand::MicrophoneToggleMute { .. } => {
                        self.settings.microphone_toggle_mute()
                    }
                    IpcCommand::MicrophoneSetMute { state, .. } => {
                        self.settings.set_microphone_mute(*state)
                    }
                    IpcCommand::BrightnessUp { .. } => self.settings.brightness_adjust(true),
                    IpcCommand::BrightnessDown { .. } => self.settings.brightness_adjust(false),
                    IpcCommand::ToggleAirplaneMode { .. } => self.settings.toggle_airplane(),
                    IpcCommand::SetAirplaneMode { state, .. } => self.settings.set_airplane(*state),
                    IpcCommand::ToggleIdleInhibitor { .. } => self.settings.toggle_idle_inhibitor(),
                    IpcCommand::SetIdleInhibitor { state, .. } => {
                        self.settings.set_idle_inhibitor(*state)
                    }
                    IpcCommand::ToggleVisibility | IpcCommand::SetVisibility { .. } => {
                        warn!(
                            "visibility IPC command reached IpcOsdCommand handler; use Message::ToggleVisibility or Message::SetVisibility instead"
                        );
                        modules::settings::Action::None
                    }
                    IpcCommand::LoadConfig { .. }
                    | IpcCommand::NotificationsClear { .. }
                    | IpcCommand::NotificationsInvoke { .. }
                    | IpcCommand::NotificationsList => {
                        warn!("Non-OSD command reached IpcOsdCommand handler");
                        modules::settings::Action::None
                    }
                };
                if let settings::Action::Command(task) = action {
                    tasks.push(task.map(Message::Settings));
                }

                // Show OSD overlay if enabled.
                if self.osd.config().enabled && !cmd.no_osd() {
                    let osd_info = osd_info::osd_info_for(self, &cmd);

                    if let Some((kind, value, scale, muted)) = osd_info
                        && let osd::Action::Show(timer) = self.osd.update(osd::Message::Show {
                            kind,
                            value,
                            scale,
                            muted,
                        })
                    {
                        tasks.push(timer.map(Message::Osd));
                        tasks.push(self.outputs.show_osd_layer(OSD_WIDTH, OSD_HEIGHT));
                    }
                }

                Task::batch(tasks)
            }
            Message::Osd(msg) => match self.osd.update(msg) {
                osd::Action::Hide => self.outputs.hide_osd_layer(),
                _ => Task::none(),
            },
            Message::None => Task::none(),
            Message::ToggleVisibility => self.set_bar_visibility(!self.outputs.bar_is_shown()),
            Message::SetVisibility(shown) => self.set_bar_visibility(shown),
            Message::IpcQuery(cmd, reply) => {
                let response = match cmd {
                    IpcCommand::NotificationsList => {
                        if self
                            .general_config
                            .modules
                            .contains(&ModuleName::Notifications)
                        {
                            self.notifications
                                .list_json()
                                .unwrap_or_else(|e| format!("error {e}"))
                        } else {
                            "error Notifications module is disabled".to_string()
                        }
                    }
                    other => format!("error {other} is not a query"),
                };
                Task::perform(reply.send(response), |_| Message::None)
            }
            Message::LoadConfig(config_file) => match config::read_config(&config_file) {
                Ok(config) => {
                    self.config_path = config_file;
                    self.update(Message::ConfigChanged(Box::new(config)))
                }
                Err(e) => {
                    warn!("Invalid config {}: {e}", config_file.display());
                    Task::none()
                }
            },
        }
    }

    /// Show or hide the bar, closing open menus when it goes away. A menu
    /// surface spans the whole output and keeps accepting input there, so
    /// hiding the bar has to close it instead of leaving it floating over the
    /// desktop.
    fn set_bar_visibility(&mut self, shown: bool) -> Task<Message> {
        if self.outputs.bar_is_shown() == shown {
            return Task::none();
        }

        let task = self.outputs.set_visibility(shown);

        if shown {
            task
        } else {
            Task::batch(vec![
                task,
                self.outputs
                    .close_all_menus(self.general_config.enable_esc_key),
            ])
        }
    }

    pub fn view(&'_ self, id: SurfaceId) -> Element<'_, Message> {
        match self.outputs.has(id) {
            Some(HasOutput::Main) => {
                if !self.outputs.bar_is_shown() {
                    return Row::new().into();
                }

                let [left, center, right] = self.modules_section(id);

                let (
                    space,
                    bar_surface,
                    menu,
                    animations_enabled,
                    bar_radius,
                    bar_border,
                    blur,
                    bar_layout,
                ) = use_theme(|t| {
                    (
                        t.space,
                        t.bar_layout.surface,
                        t.menu,
                        t.animations_enabled,
                        t.bar_border_radius(),
                        t.bar_border,
                        t.surface(Surface::Bar).blur,
                        t.bar_layout,
                    )
                });
                let centerbox = Centerbox::new([left, center, right])
                    .animated(animations_enabled)
                    .spacing(space.xxs)
                    .width(Length::Fill)
                    .align_items(Alignment::Center)
                    .height(bar_layout.height() as f32)
                    .padding(bar_layout.padding());

                let menu_is_open = self.outputs.menu_is_open();
                let bar_style = move |t: &Theme| container::Style {
                    background: match bar_surface {
                        BarSurface::Solid => Some({
                            let bg = t.palette().background;
                            if menu_is_open {
                                darken_color(bg, menu.backdrop)
                            } else {
                                bg
                            }
                            .into()
                        }),
                        BarSurface::Transparent => {
                            if menu_is_open {
                                Some(backdrop_color(menu.backdrop).into())
                            } else {
                                None
                            }
                        }
                    },
                    border: iced::Border {
                        radius: bar_radius,
                        width: bar_border.width,
                        color: Paint::surface(t, bar_border.color.color(t)).color(),
                    },
                    ..Default::default()
                };
                // In Transparent the individual module groups carry the blur.
                let status_bar: Element<'_, Message> = if blur && bar_surface == BarSurface::Solid {
                    blur_container(centerbox).style(bar_style).into()
                } else {
                    container(centerbox).style(bar_style).into()
                };

                if self.outputs.menu_is_open() {
                    mouse_area(status_bar)
                        .on_release(Message::CloseMenu(id))
                        .into()
                } else {
                    status_bar
                }
            }
            Some(HasOutput::Menu(Some(open_menu))) => {
                let ui_ref = open_menu.button_ui_ref;
                match &open_menu.menu_type {
                    MenuType::Updates => {
                        if let Some(updates) = self.updates.as_ref() {
                            self.menu_wrapper(
                                id,
                                updates.menu_view(id).map(Message::Updates),
                                ui_ref,
                            )
                        } else {
                            Row::new().into()
                        }
                    }
                    MenuType::Tray(name) => {
                        self.menu_wrapper(id, self.tray.menu_view(name).map(Message::Tray), ui_ref)
                    }
                    MenuType::Notifications => self.menu_wrapper(
                        id,
                        self.notifications.menu_view().map(Message::Notifications),
                        ui_ref,
                    ),
                    MenuType::Settings => {
                        let dnd = self
                            .general_config
                            .modules
                            .contains(&ModuleName::Notifications)
                            .then(|| self.notifications.dnd());
                        self.menu_wrapper(
                            id,
                            self.settings
                                .menu_view(id, use_theme(|t| t.bar_position), dnd)
                                .map(Message::Settings),
                            ui_ref,
                        )
                    }
                    MenuType::MediaPlayer => self.menu_wrapper(
                        id,
                        self.media_player
                            .menu_view(self.outputs.menu_is_closing(id))
                            .map(Message::MediaPlayer),
                        ui_ref,
                    ),
                    MenuType::SystemInfo => self.menu_wrapper(
                        id,
                        self.system_info.menu_view().map(Message::SystemInfo),
                        ui_ref,
                    ),
                    MenuType::Tempo => {
                        self.menu_wrapper(id, self.tempo.menu_view().map(Message::Tempo), ui_ref)
                    }
                    MenuType::AudioTooltip
                    | MenuType::BluetoothTooltip
                    | MenuType::WifiTooltip
                    | MenuType::VpnTooltip
                    | MenuType::BatteryTooltip
                    | MenuType::PeripheralBatteryTooltip(_) => self.menu_wrapper(
                        id,
                        self.settings
                            .tooltip_view(&open_menu.menu_type)
                            .map(Message::Settings),
                        ui_ref,
                    ),
                    MenuType::CustomTooltip(name) => self.menu_wrapper(
                        id,
                        self.custom
                            .get(name)
                            .map(|custom| {
                                custom
                                    .tooltip_view()
                                    .map(|msg| Message::Custom(name.clone(), msg))
                            })
                            .unwrap_or_else(|| Row::new().into()),
                        ui_ref,
                    ),
                }
            }
            Some(HasOutput::Menu(None)) | None => Row::new().into(),
            Some(HasOutput::Toast) => self.notifications.toast_view().map(Message::Notifications),
            Some(HasOutput::Osd) => self.osd.view().map(Message::Osd),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch(vec![
            Subscription::batch(self.modules_subscriptions(&self.general_config.modules.left)),
            Subscription::batch(self.modules_subscriptions(&self.general_config.modules.center)),
            Subscription::batch(self.modules_subscriptions(&self.general_config.modules.right)),
            config::subscription(&self.config_path),
            crate::services::logind::LogindService::subscribe().map(|event| match event {
                crate::services::ServiceEvent::Update(_) => Message::ResumeFromSleep,
                _ => Message::None,
            }),
            iced::output_events().map(Message::OutputEvent),
            if self.settings_menu_awaits_press {
                listen_with(|evt, _, surface| match evt {
                    iced::event::Event::Mouse(iced::mouse::Event::ButtonPressed(_))
                    | iced::event::Event::Touch(iced::touch::Event::FingerPressed { .. }) => {
                        Some(Message::PasswordMenuPressed(surface))
                    }
                    _ => None,
                })
            } else {
                Subscription::none()
            },
            // Only listen while Escape can close a menu; an idle listener
            // subscription still receives every interaction event and would
            // overflow iced's fixed-size event channel for nothing.
            if self.general_config.enable_esc_key && self.outputs.menu_is_open() {
                listen_with(|evt, _, _| match evt {
                    iced::event::Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                        debug!("Keyboard event received: {key:?}");
                        if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
                            debug!("ESC key pressed, closing all menus");
                            Some(Message::CloseAllMenus)
                        } else {
                            None
                        }
                    }
                    _ => None,
                })
            } else {
                Subscription::none()
            },
            Subscription::run(|| match signal_hook_tokio::Signals::new([libc::SIGUSR1]) {
                Ok(signals) => signals
                    .filter_map(|sig| {
                        if sig == libc::SIGUSR1 {
                            iced::futures::future::ready(Some(Message::ToggleVisibility))
                        } else {
                            iced::futures::future::ready(None)
                        }
                    })
                    .boxed(),
                Err(e) => {
                    log::error!("Failed to create signal stream: {e}");
                    iced::futures::stream::empty().boxed()
                }
            }),
            // Always subscribe to audio/brightness services so OSD works
            // even when the Settings module isn't in the module list.
            self.settings
                .subscription(self.general_config.modules.contains(&ModuleName::Settings))
                .map(Message::Settings),
            crate::ipc::subscription().map(|event| match event {
                IpcEvent::Query(cmd, reply) => Message::IpcQuery(cmd, reply),
                IpcEvent::Command(cmd) => match cmd {
                    IpcCommand::ToggleVisibility => Message::ToggleVisibility,
                    IpcCommand::SetVisibility { state } => Message::SetVisibility(state),
                    IpcCommand::LoadConfig { file } => Message::LoadConfig(file),
                    IpcCommand::NotificationsClear { id } => Message::Notifications(match id {
                        Some(id) => modules::notifications::Message::CloseNotificationById(id),
                        None => modules::notifications::Message::ClearNotifications,
                    }),
                    IpcCommand::NotificationsInvoke { id, action } => {
                        Message::Notifications(modules::notifications::Message::InvokeIpc {
                            id,
                            action,
                        })
                    }
                    other => Message::IpcOsdCommand(other),
                },
            }),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::custom_module::{CustomListenData, Message as CustomMessage};

    fn test_config(listen_cmd: &str) -> Config {
        #[derive(serde::Serialize)]
        struct CustomModuleStub {
            name: &'static str,
            listen_cmd: String,
            #[serde(rename = "type")]
            module_type: &'static str,
        }
        #[derive(serde::Serialize)]
        struct ConfigStub {
            #[serde(rename = "CustomModule")]
            custom_module: Vec<CustomModuleStub>,
        }

        let stub = ConfigStub {
            custom_module: vec![CustomModuleStub {
                name: "probe",
                listen_cmd: listen_cmd.to_owned(),
                module_type: "Text",
            }],
        };
        let toml = toml::to_string(&stub).expect("test config should serialize");
        toml::from_str(&toml).expect("test config should deserialize")
    }

    fn test_app() -> App {
        let (_log, logger) = flexi_logger::Logger::with(
            flexi_logger::LogSpecBuilder::new()
                .default(log::LevelFilter::Off)
                .build(),
        )
        .log_to_stderr()
        .build()
        .expect("logger should build");
        let (app, _task) = App::new((logger, Config::default(), PathBuf::from("/nonexistent")))();
        app
    }

    /// A config save that leaves `name`/`listen_cmd` untouched must not wipe
    /// the last `listen_cmd` payload: the subscription is keyed on that pair,
    /// so iced keeps the already-running process alive and it will not reprint.
    #[test]
    fn reload_keeps_listen_cmd_data_when_subscription_is_unchanged() {
        let config = test_config("swaync-client -swb");
        let mut app = test_app();
        app.update(Message::ConfigChanged(Box::new(config.clone())));

        app.update(Message::Custom(
            "probe".to_string(),
            CustomMessage::Update(CustomListenData {
                alt: "critical".to_string(),
                text: Some("3 urgent".to_string()),
                tooltip: None,
            }),
        ));

        app.update(Message::ConfigChanged(Box::new(test_config(
            "swaync-client -swb",
        ))));

        let data = app.custom.get("probe").expect("module kept").data();
        assert_eq!(data.text.as_deref(), Some("3 urgent"));
        assert_eq!(data.alt, "critical");
    }

    /// Changing `listen_cmd` restarts the subscription, so stale output from
    /// the previous command must not leak into the new one.
    #[test]
    fn reload_drops_listen_cmd_data_when_listen_cmd_changes() {
        let mut app = test_app();
        app.update(Message::ConfigChanged(Box::new(test_config("cmd-a"))));

        app.update(Message::Custom(
            "probe".to_string(),
            CustomMessage::Update(CustomListenData {
                alt: "critical".to_string(),
                text: Some("stale".to_string()),
                tooltip: None,
            }),
        ));

        app.update(Message::ConfigChanged(Box::new(test_config("cmd-b"))));

        let data = app.custom.get("probe").expect("module kept").data();
        assert!(data.text.is_none(), "stale text survived: {:?}", data.text);
        assert!(data.alt.is_empty(), "stale alt survived: {:?}", data.alt);
    }
}
