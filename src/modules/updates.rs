use crate::{
    components::divider,
    components::icons::{StaticIcon, icon},
    components::scrollable,
    components::spinning_icon::spinning_icon,
    components::{IconPosition, MenuSize, styled_button},
    config::{ModuleName, UpdatesModuleConfig},
    theme::use_theme,
};
use ashell_i18n::t;
use ashell_services::updates::{
    self as service, Status, Update, UpdatesCommand, UpdatesConfig, UpdatesData,
};
use iced::{
    Alignment, Element, Length, Padding, Subscription, SurfaceId,
    alignment::Horizontal,
    futures::{SinkExt, StreamExt},
    stream::channel,
    widget::{Column, column, container, row, text},
};
use log::warn;
use std::{pin::pin, time::Duration};

const MAX_VERSION_CHARS: usize = 18;

#[derive(Debug, Clone)]
pub enum Message {
    Started(service::Updates),
    Changed(UpdatesData),
    MenuOpened,
    ToggleUpdatesList,
    CheckNow,
    Update(SurfaceId),
    ConfigReloaded(UpdatesModuleConfig),
}

pub enum Action {
    None,
    CloseMenu(SurfaceId),
}

#[derive(Debug, Clone)]
pub struct Updates {
    config: UpdatesModuleConfig,
    handle: Option<service::Updates>,
    data: UpdatesData,
    is_updates_list_open: bool,
}

impl Updates {
    pub fn new(config: UpdatesModuleConfig) -> Self {
        Self {
            config,
            handle: None,
            data: UpdatesData::default(),
            is_updates_list_open: false,
        }
    }

    fn execute(&self, command: UpdatesCommand) {
        if let Some(Err(err)) = self.handle.as_ref().map(|handle| handle.execute(command)) {
            warn!("Updates command {command:?} failed: {err}");
        }
    }

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Started(handle) => {
                self.handle = Some(handle);

                Action::None
            }
            Message::Changed(data) => {
                self.data = data;

                Action::None
            }
            Message::MenuOpened => {
                self.is_updates_list_open = false;

                Action::None
            }
            Message::ToggleUpdatesList => {
                self.is_updates_list_open = !self.is_updates_list_open;

                Action::None
            }
            Message::CheckNow => {
                self.execute(UpdatesCommand::Check);

                Action::None
            }
            Message::ConfigReloaded(config) => {
                self.config = config;

                Action::None
            }
            Message::Update(id) => {
                self.execute(UpdatesCommand::Update);

                Action::CloseMenu(id)
            }
        }
    }

    pub fn view(&'_ self) -> Element<'_, Message> {
        let (spacing, size, spinner_ratio, animated) = use_theme(|theme| {
            (
                theme.module_spacing(&ModuleName::Updates, theme.space.xxs),
                theme.module_font_size(&ModuleName::Updates, theme.font_size.md),
                theme.font_size.sm / theme.font_size.md,
                theme.animations_enabled,
            )
        });
        // The spinner fills its box while a glyph leaves room around it, so
        // at this ratio it looks as large as the icon it stands in for.
        let spinner_size = size * spinner_ratio;
        let is_checking = self.data.status == Status::Checking;
        let icon_element: Element<'_, Message> = if is_checking {
            spinning_icon(spinner_size, animated)
        } else {
            container(
                icon(if matches!(self.data.status, Status::Failed(_)) {
                    StaticIcon::UpdatesCheckFailed
                } else if self.data.updates.is_empty() {
                    StaticIcon::NoUpdatesAvailable
                } else {
                    StaticIcon::UpdatesAvailable
                })
                .size(size),
            )
            .into()
        };

        let mut content = row!(icon_element)
            .align_y(Alignment::Center)
            .spacing(spacing);

        if !self.data.updates.is_empty() {
            content = content.push(text(self.data.updates.len()).size(size));
        }

        content.into()
    }

    pub fn menu_view<'a>(&'a self, id: SurfaceId) -> Element<'a, Message> {
        let (space, font_size) = use_theme(|theme| (theme.space, theme.font_size));
        column!(
            if let Status::Failed(error) = &self.data.status {
                container(
                    column!(text(t!("updates-check-failed")))
                        .push(error.as_ref().map(|error| text(error).size(font_size.xs))),
                )
                .padding(space.xs)
                .into()
            } else if self.data.updates.is_empty() {
                Element::from(container(text(t!("updates-up-to-date"))).padding(space.xs))
            } else {
                let mut elements = column!(
                    styled_button(t!("updates-available", count = self.data.updates.len()))
                        .icon(
                            if self.is_updates_list_open {
                                StaticIcon::MenuClosed
                            } else {
                                StaticIcon::MenuOpen
                            },
                            IconPosition::After,
                        )
                        .on_press(Message::ToggleUpdatesList)
                        .width(Length::Fill),
                )
                .spacing(space.xs);

                if self.is_updates_list_open {
                    elements = elements.push(
                        container(
                            scrollable(
                                Column::with_children(
                                    self.data
                                        .updates
                                        .iter()
                                        .map(|update| {
                                            column!(
                                                text(update.package.clone())
                                                    .size(font_size.xs)
                                                    .width(Length::Fill),
                                                text(versions(update))
                                                    .width(Length::Fill)
                                                    .align_x(Horizontal::Right)
                                                    .size(font_size.xs)
                                            )
                                            .into()
                                        })
                                        .collect::<Vec<Element<'_, _>>>(),
                                )
                                .spacing(space.xs)
                                .padding(Padding::default().left(space.md)),
                            )
                            .spacing(space.xs),
                        )
                        .max_height(300),
                    );
                }
                elements.into()
            },
            divider(),
            self.update_buttons(id),
        )
        .width(MenuSize::Small)
        .spacing(space.xs)
        .into()
    }

    fn update_buttons<'a>(&'a self, id: SurfaceId) -> Element<'a, Message> {
        let space = use_theme(|theme| theme.space);
        let mut buttons = column!().spacing(space.xs);

        if !self.data.updates.is_empty() {
            buttons = buttons.push(
                styled_button(t!("updates-button-update"))
                    .on_press(Message::Update(id))
                    .width(Length::Fill),
            );
        }

        buttons
            .push(
                styled_button(t!("updates-button-check-now"))
                    .on_press(Message::CheckNow)
                    .width(Length::Fill),
            )
            .spacing(space.xs)
            .width(MenuSize::Small)
            .into()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let config = UpdatesConfig {
            check_cmd: self.config.check_cmd.clone(),
            update_cmd: self.config.update_cmd.clone(),
            interval: Duration::from_secs(self.config.interval),
            format: self.config.format,
        };

        Subscription::run_with(config, |config| {
            let config = config.clone();

            channel(10, async move |mut output| {
                let handle = service::Updates::start(config);
                let _ = output.send(Message::Started(handle.clone())).await;

                let mut updates = pin!(handle.updates());
                while let Some(data) = updates.next().await {
                    let _ = output.send(Message::Changed(data)).await;
                }
            })
        })
    }
}

fn versions(update: &Update) -> String {
    let short = |version: &Option<String>| {
        version
            .as_deref()
            .map(|version| version.chars().take(MAX_VERSION_CHARS).collect::<String>())
    };

    match (short(&update.from), short(&update.to)) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        (from, to) => from.or(to).unwrap_or_default(),
    }
}
