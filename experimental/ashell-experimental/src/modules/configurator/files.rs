//! What the config window writes: the config, from a layout of the site's
//! examples, and the look, in the file its `[appearance]` imports.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use ashell_i18n::t;
use styletto::theme::config::UiConfig;
use toml_edit::{DocumentMut, Item, Table};

use crate::config::{LAYOUT_KEYS, Position, folder, import};

pub struct Layout {
    pub name: fn() -> String,
    pub about: fn() -> String,
    example: &'static str,
}

pub const LAYOUTS: [Layout; 4] = [
    Layout {
        name: || t!("config-layout-ashell"),
        about: || t!("config-layout-ashell-about"),
        example: include_str!("../../../docs/examples/ashell.toml"),
    },
    Layout {
        name: || t!("config-layout-solid"),
        about: || t!("config-layout-solid-about"),
        example: include_str!("../../../docs/examples/solid.toml"),
    },
    Layout {
        name: || t!("config-layout-floating"),
        about: || t!("config-layout-floating-about"),
        example: include_str!("../../../docs/examples/floating.toml"),
    },
    Layout {
        name: || t!("config-layout-morph"),
        about: || t!("config-layout-morph-about"),
        example: include_str!("../../../docs/examples/morph.toml"),
    },
];

impl Layout {
    /// Its example, on the edge at `position`. The window opens again from
    /// the settings panel, which every example's `status` zone opens.
    fn doc(&self, position: Position) -> DocumentMut {
        let mut doc: DocumentMut = self.example.parse().expect("an example is valid TOML");
        set_position(&mut doc, position).expect("an example has a [bar.main]");

        doc
    }

    fn text(&self, position: Position) -> String {
        self.doc(position).to_string()
    }
}

const CUSTOM_HEADER: &str =
    "# The bar written by hand, kept by the config window of ashell-experimental
# when a layout replaced it, and brought back by its Custom tile.

";

/// Where the look goes when the config imports none: beside it.
const LOOK: &str = "appearance.toml";

const LOOK_HEADER: &str = "# The look chosen in the config window of ashell-experimental, written\n\
# again on each change there.\n\n";

/// What the config is, its look aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// No file yet.
    Missing,
    /// One of [`LAYOUTS`]: as the config window wrote it, or the first when
    /// the config has no bar, which reads as the default.
    Layout(usize),
    /// A bar written by hand: a layout chosen keeps it aside, as custom.
    Own,
}

/// What the config is, the edge of its main bar, and whether a bar written
/// by hand is kept aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub start: Start,
    /// The top while there is no config; `None` when it cannot be read or
    /// has a bar but no `[bar.main]` to set it in.
    pub position: Option<Position>,
    /// A bar written by hand was replaced by a layout, and can come back.
    pub custom: bool,
}

pub fn status(config: &Path) -> Status {
    let (start, position) = match std::fs::read_to_string(config) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            (Start::Missing, Some(Position::Top))
        }
        Err(_) => (Start::Own, None),
        Ok(text) => match text.parse::<DocumentMut>() {
            Err(_) => (Start::Own, None),
            Ok(doc) if !has_layout(&doc) => (Start::Layout(0), Some(Position::default())),
            Ok(doc) => (start_of(&doc), edge(&doc)),
        },
    };

    Status {
        start,
        position,
        custom: custom_file(config).exists(),
    }
}

/// What `doc` is: with no bar, the first of [`LAYOUTS`], which it reads as.
fn start_of(doc: &DocumentMut) -> Start {
    if !has_layout(doc) {
        return Start::Layout(0);
    }
    let Some(written) = layout_of(&doc.to_string()) else {
        return Start::Own;
    };

    WRITTEN
        .iter()
        .position(|layout| layout.as_ref() == Some(&written))
        .map_or(Start::Own, Start::Layout)
}

fn has_layout(doc: &DocumentMut) -> bool {
    LAYOUT_KEYS.iter().any(|key| doc.contains_key(key))
}

/// Where a bar written by hand is kept when a layout replaces it: beside the
/// config, `ashell-experimental.custom.toml` for `ashell-experimental.toml`.
fn custom_file(config: &Path) -> PathBuf {
    config.with_extension("custom.toml")
}

/// Each of [`LAYOUTS`] as a config written from it reads in [`status`],
/// worked out once.
static WRITTEN: LazyLock<Vec<Option<toml::Table>>> = LazyLock::new(|| {
    LAYOUTS
        .iter()
        .map(|layout| layout_of(&layout.text(Position::Top)))
        .collect()
});

/// The config's layout without the main bar's edge, which the config window
/// sets apart from it.
fn layout_of(text: &str) -> Option<toml::Table> {
    let mut table: toml::Table = toml::from_str(text).ok()?;
    table.retain(|key, _| LAYOUT_KEYS.contains(&key));
    if let Some(main) = table
        .get_mut("bar")
        .and_then(|bar| bar.get_mut("main"))
        .and_then(toml::Value::as_table_mut)
    {
        main.remove("position");
    }

    Some(table)
}

/// The edge of the main bar, `None` when there is no `[bar.main]`. As the
/// config reads it: a value it can't read is the default.
fn edge(doc: &DocumentMut) -> Option<Position> {
    let main = doc.get("bar")?.get("main")?;

    Some(
        main.get("position")
            .and_then(Item::as_str)
            .and_then(|name| toml::Value::from(name).try_into().ok())
            .unwrap_or_default(),
    )
}

/// Moves the main bar to the edge at `position`; a config with no bar, or
/// none at all, gets the first of [`LAYOUTS`] there, which it read as.
pub fn save_position(config: &Path, position: Position, look: &UiConfig) -> Result<(), String> {
    let mut doc = read(config)?.unwrap_or_default();
    if !has_layout(&doc) {
        return write_layout(config, doc, LAYOUTS[0].doc(position), look);
    }
    set_position(&mut doc, position).ok_or_else(|| t!("config-no-main-bar"))?;

    write(config, &doc.to_string())
}

/// `position` in the main bar's table, as the config reads it, the
/// default as no key;
/// `None` when there is no `[bar.main]`.
fn set_position(doc: &mut DocumentMut, position: Position) -> Option<()> {
    let main = doc.get_mut("bar")?.get_mut("main")?.as_table_like_mut()?;
    if position == Position::default() {
        main.remove("position");
    } else {
        let name = toml::Value::try_from(position).expect("a position is written as its name");
        main.insert("position", toml_edit::value(name.as_str()?));
    }

    Some(())
}

/// Writes `layout` in the config, on the main bar's edge, in place of its
/// bar: the rest is kept. A bar written by hand is kept aside first.
pub fn choose(config: &Path, layout: &Layout, look: &UiConfig) -> Result<(), String> {
    let doc = read(config)?.unwrap_or_default();
    let position = edge(&doc).unwrap_or_default();
    keep_aside(config, &doc)?;

    write_layout(config, doc, layout.doc(position), look)
}

/// Keeps the bar of `doc`, the config, aside when it is written by hand.
fn keep_aside(config: &Path, doc: &DocumentMut) -> Result<(), String> {
    if start_of(doc) != Start::Own {
        return Ok(());
    }
    let mut custom = doc.clone();
    custom.retain(|key, _| LAYOUT_KEYS.contains(&key));
    let custom = custom.to_string();
    let file = custom_file(config);
    back_up(&file, &custom)?;

    write(&file, &format!("{CUSTOM_HEADER}{}", custom.trim_start()))
}

/// Moves the bar kept in `file` aside when `custom` is another, so none is
/// lost: beside it, under the time it was replaced at,
/// `ashell-experimental.custom.2026-12-02T10-41-05.toml`.
fn back_up(file: &Path, custom: &str) -> Result<(), String> {
    let kept = match std::fs::read_to_string(file) {
        Ok(kept) => kept,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("{}: {err}", file.display())),
    };
    if toml::from_str::<toml::Table>(&kept).ok() == toml::from_str::<toml::Table>(custom).ok() {
        return Ok(());
    }
    let stamp = chrono::Local::now().format("%Y-%m-%dT%H-%M-%S").to_string();
    let mut to = file.with_extension(format!("{stamp}.toml"));
    for again in 1.. {
        if !to.exists() {
            break;
        }
        to = file.with_extension(format!("{stamp}-{again}.toml"));
    }

    std::fs::rename(file, &to).map_err(|err| format!("{}: {err}", file.display()))
}

/// Brings back the bar written by hand that a layout replaced.
pub fn restore(config: &Path, look: &UiConfig) -> Result<(), String> {
    let file = custom_file(config);
    let text =
        std::fs::read_to_string(&file).map_err(|err| format!("{}: {err}", file.display()))?;
    let mut custom: DocumentMut = text
        .strip_prefix(CUSTOM_HEADER)
        .unwrap_or(&text)
        .parse()
        .map_err(|err| format!("{}: {err}", file.display()))?;
    custom.retain(|key, _| LAYOUT_KEYS.contains(&key));
    let doc = read(config)?.unwrap_or_default();
    keep_aside(config, &doc)?;

    write_layout(config, doc, custom, look)
}

/// Writes `layout`, a layout's tables, in place of the bar of `doc`, the
/// config. A config without an `[appearance]` gets one importing `look`,
/// saved beside it unless a file is there already, which it then imports
/// as it is.
fn write_layout(
    config: &Path,
    mut doc: DocumentMut,
    layout: DocumentMut,
    look: &UiConfig,
) -> Result<(), String> {
    for key in LAYOUT_KEYS {
        doc.remove(key);
    }
    append(&mut doc, layout);

    if !doc.contains_key("appearance") {
        let file = folder(config).join(LOOK);
        if !file.exists() {
            write(&file, &look_text(look)?)?;
        }
        import_look(&mut doc);
    }

    write(config, &doc.to_string())
}

/// `layout`'s tables after those of `doc`, a blank line apart, and its keys
/// beside `doc`'s own: merged as TOML, so no key changes table.
fn append(doc: &mut DocumentMut, mut layout: DocumentMut) {
    let mut last = 0;
    tables(doc.as_table_mut(), &mut |table| {
        last = last.max(table.position().unwrap_or(0));
    });
    tables(layout.as_table_mut(), &mut |table| {
        if let Some(position) = table.position() {
            table.set_position(position + last + 1);
        }
    });
    if !doc.as_table().is_empty() {
        blank_before_first(layout.as_table_mut(), last);
    }

    for (key, item) in layout.iter() {
        doc.insert(key, item.clone());
    }
}

/// Calls `visit` on `table` and on every table inside it.
fn tables(table: &mut Table, visit: &mut dyn FnMut(&mut Table)) {
    visit(table);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(table) => tables(table, visit),
            Item::ArrayOfTables(array) => {
                for table in array.iter_mut() {
                    tables(table, visit);
                }
            }
            _ => {}
        }
    }
}

/// Saves `look` in the file the config's `[appearance]` imports. A config
/// whose look is written in it is made to import it from `appearance.toml`
/// beside it, unless a file is there already; a missing one is written as
/// [`choose`] writes the first of [`LAYOUTS`], and `look` then saved in the
/// file it imports. Keys written beside an import win over it.
pub fn save_look(config: &Path, look: &UiConfig) -> Result<(), String> {
    let Some(mut doc) = read(config)? else {
        choose(config, &LAYOUTS[0], look)?;
        return write(&folder(config).join(LOOK), &look_text(look)?);
    };

    if let Some(file) = imported(&doc, config) {
        return write(&file, &look_text(look)?);
    }

    let file = folder(config).join(LOOK);
    if file.exists() {
        return Err(format!(
            "{}: {}",
            file.display(),
            t!("config-look-not-imported")
        ));
    }
    write(&file, &look_text(look)?)?;

    // The table where it was, or first.
    let text = match doc
        .get("appearance")
        .and_then(Item::as_table)
        .and_then(Table::position)
    {
        Some(position) => {
            let mut table = importing(LOOK);
            table.set_position(position);
            doc.insert("appearance", Item::Table(table));
            doc.to_string()
        }
        None => {
            doc.remove("appearance");
            import_look(&mut doc);
            doc.to_string()
        }
    };

    write(config, &text)
}

/// The config, `None` when it is not there yet.
fn read(config: &Path) -> Result<Option<DocumentMut>, String> {
    match std::fs::read_to_string(config) {
        Ok(text) => text
            .parse()
            .map(Some)
            .map_err(|err| format!("{}: {err}", config.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("{}: {err}", config.display())),
    }
}

fn write(file: &Path, text: &str) -> Result<(), String> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    }

    std::fs::write(file, text).map_err(|err| format!("{}: {err}", file.display()))
}

/// The file the `[appearance]` of `doc`, the config at `config`, imports.
fn imported(doc: &DocumentMut, config: &Path) -> Option<PathBuf> {
    let path = doc.get("appearance")?.get("import")?.as_str()?;

    Some(import::resolve(folder(config), path))
}

fn look_text(look: &UiConfig) -> Result<String, String> {
    toml::to_string(look)
        .map(|text| format!("{LOOK_HEADER}{text}"))
        .map_err(|err| err.to_string())
}

fn importing(path: &str) -> Table {
    let mut table = Table::new();
    table.insert("import", toml_edit::value(path));

    table
}

/// `doc` importing its look from `appearance.toml`: an `[appearance]` as its
/// first table, after its own keys.
fn import_look(doc: &mut DocumentMut) {
    let mut table = importing(LOOK);
    table.set_position(0);
    if doc
        .iter()
        .any(|(_, item)| item.is_value() || item.as_table().is_some_and(Table::is_dotted))
    {
        blank_before(&mut table);
    }
    blank_before_first(doc.as_table_mut(), 0);
    doc.insert("appearance", Item::Table(table));
}

/// A blank line before the first table of `root` written after `after`.
fn blank_before_first(root: &mut Table, after: isize) {
    let mut first = None;
    tables(root, &mut |table| {
        if let Some(position) = table.position().filter(|&position| position > after) {
            first = Some(first.map_or(position, |first: isize| first.min(position)));
        }
    });
    tables(root, &mut |table| {
        if first.is_some() && table.position() == first {
            blank_before(table);
        }
    });
}

fn blank_before(table: &mut Table) {
    let prefix = table
        .decor()
        .prefix()
        .and_then(|p| p.as_str())
        .unwrap_or("");
    if !prefix.starts_with('\n') {
        let prefix = format!("\n{prefix}");
        table.decor_mut().set_prefix(prefix);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::testing::Folder;

    /// Where `folder`'s config is.
    fn config_in(folder: &Folder) -> PathBuf {
        folder.join("ashell-experimental.toml")
    }

    /// The file the config imports its look from.
    fn imported_by(config: &Path) -> Option<PathBuf> {
        imported(&read(config).ok()??, config)
    }

    fn start(config: &Path) -> Start {
        status(config).start
    }

    fn position(config: &Path) -> Option<Position> {
        status(config).position
    }

    fn nord() -> UiConfig {
        toml::from_str("theme = \"nord\"").unwrap()
    }

    #[test]
    fn a_first_look_writes_the_first_layout_importing_it() {
        let folder = Folder::new("configurator-first");
        assert_eq!(start(&config_in(&folder)), Start::Missing);

        save_look(&config_in(&folder), &nord()).unwrap();

        assert_eq!(start(&config_in(&folder)), Start::Layout(0));
        assert_eq!(imported_by(&config_in(&folder)), Some(folder.join(LOOK)));
        let look: UiConfig = toml::from_str(&folder.read(LOOK)).unwrap();
        assert_eq!(look, nord());
    }

    #[test]
    fn a_first_look_is_saved_over_a_look_file_already_there() {
        let folder = Folder::new("configurator-first-over");
        std::fs::write(folder.join(LOOK), "theme = \"dracula\"").unwrap();

        save_look(&config_in(&folder), &nord()).unwrap();

        assert_eq!(imported_by(&config_in(&folder)), Some(folder.join(LOOK)));
        let look: UiConfig = toml::from_str(&folder.read(LOOK)).unwrap();
        assert_eq!(look, nord());
    }

    #[test]
    fn a_layout_keeps_the_look_and_a_config_of_ones_own_is_not_one() {
        let folder = Folder::new("configurator-layout");
        choose(&config_in(&folder), &LAYOUTS[0], &nord()).unwrap();
        std::fs::write(folder.join(LOOK), "theme = \"dracula\"").unwrap();

        choose(&config_in(&folder), &LAYOUTS[1], &UiConfig::default()).unwrap();

        assert_eq!(start(&config_in(&folder)), Start::Layout(1));
        assert_eq!(folder.read(LOOK), "theme = \"dracula\"");
        assert!(
            folder
                .read("ashell-experimental.toml")
                .starts_with("[appearance]\nimport = \"appearance.toml\"\n")
        );

        std::fs::write(config_in(&folder), "[bar.main]\nstart = [\"clock\"]\n").unwrap();
        assert_eq!(start(&config_in(&folder)), Start::Own);
    }

    #[test]
    fn an_existing_look_file_is_imported_by_a_new_config_as_it_is() {
        let folder = Folder::new("configurator-existing");
        std::fs::write(folder.join(LOOK), "theme = \"dracula\"").unwrap();

        choose(&config_in(&folder), &LAYOUTS[1], &nord()).unwrap();

        assert_eq!(folder.read(LOOK), "theme = \"dracula\"");
        assert_eq!(imported_by(&config_in(&folder)), Some(folder.join(LOOK)));
    }

    #[test]
    fn a_look_written_in_the_config_moves_to_a_file_it_imports() {
        let folder = Folder::new("configurator-inline");
        std::fs::write(
            config_in(&folder),
            "# My bar.\n[bar.main]\nstart = [\"clock\"]\n\n[appearance]\ntheme = \"nord\"\n\n[tempo]\nformat = \"%H\"\n",
        )
        .unwrap();

        save_look(&config_in(&folder), &nord()).unwrap();

        assert_eq!(
            folder.read("ashell-experimental.toml"),
            "# My bar.\n[bar.main]\nstart = [\"clock\"]\n\n[appearance]\nimport = \"appearance.toml\"\n\n[tempo]\nformat = \"%H\"\n"
        );
        assert_eq!(
            toml::from_str::<UiConfig>(&folder.read(LOOK)).unwrap(),
            nord()
        );

        // Now imported, the file is written again.
        save_look(&config_in(&folder), &UiConfig::default()).unwrap();
        assert_eq!(
            toml::from_str::<UiConfig>(&folder.read(LOOK)).unwrap(),
            UiConfig::default()
        );
    }

    #[test]
    fn a_look_file_not_imported_is_left_alone() {
        let folder = Folder::new("configurator-alone");
        std::fs::write(config_in(&folder), "[appearance]\ntheme = \"nord\"\n").unwrap();
        std::fs::write(folder.join(LOOK), "mine").unwrap();

        assert!(save_look(&config_in(&folder), &UiConfig::default()).is_err());
        assert_eq!(folder.read(LOOK), "mine");
        assert_eq!(
            folder.read("ashell-experimental.toml"),
            "[appearance]\ntheme = \"nord\"\n"
        );
    }

    #[test]
    fn the_edge_is_kept_by_a_layout_and_left_out_of_it() {
        let folder = Folder::new("configurator-edge");
        assert_eq!(position(&config_in(&folder)), Some(Position::Top));

        save_position(&config_in(&folder), Position::Bottom, &nord()).unwrap();
        assert_eq!(start(&config_in(&folder)), Start::Layout(0));
        assert_eq!(position(&config_in(&folder)), Some(Position::Bottom));

        choose(&config_in(&folder), &LAYOUTS[3], &nord()).unwrap();
        assert_eq!(start(&config_in(&folder)), Start::Layout(3));
        assert_eq!(position(&config_in(&folder)), Some(Position::Bottom));

        save_position(&config_in(&folder), Position::Top, &nord()).unwrap();
        assert!(!folder.read("ashell-experimental.toml").contains("position"));

        std::fs::write(config_in(&folder), "[bar.side]\nstart = [\"clock\"]\n").unwrap();
        assert_eq!(position(&config_in(&folder)), None);
        assert!(save_position(&config_in(&folder), Position::Bottom, &nord()).is_err());
    }

    #[test]
    fn a_config_with_no_bar_is_the_first_layout_and_moves_keeping_the_rest() {
        let folder = Folder::new("configurator-no-bar");
        let text = "[appearance]\nimport = \"appearance.toml\"\n\n[settings]\nmax_volume = 130\n";
        std::fs::write(config_in(&folder), text).unwrap();

        assert_eq!(
            crate::config::parse(text).unwrap().config.bars,
            crate::config::parse(&LAYOUTS[0].text(Position::Top))
                .unwrap()
                .config
                .bars
        );
        assert_eq!(start(&config_in(&folder)), Start::Layout(0));
        assert_eq!(position(&config_in(&folder)), Some(Position::Top));

        save_position(&config_in(&folder), Position::Bottom, &nord()).unwrap();

        assert_eq!(start(&config_in(&folder)), Start::Layout(0));
        assert_eq!(position(&config_in(&folder)), Some(Position::Bottom));
        assert!(
            folder
                .read("ashell-experimental.toml")
                .starts_with(text.trim_end())
        );
        assert!(!folder.join(LOOK).exists());
    }

    #[test]
    fn a_layout_keeps_a_bar_written_by_hand_aside_and_custom_brings_it_back() {
        let folder = Folder::new("configurator-custom");
        let own = "[appearance]\nimport = \"appearance.toml\"\n\n# My bar.\n[bar.main]\nstart = [\"clock\"]\n\n[zone.mine]\nitems = [\"clock\"]\n\n[settings]\nmax_volume = 130\n";
        std::fs::write(config_in(&folder), own).unwrap();
        assert!(!status(&config_in(&folder)).custom);

        choose(&config_in(&folder), &LAYOUTS[2], &nord()).unwrap();

        assert_eq!(start(&config_in(&folder)), Start::Layout(2));
        assert!(status(&config_in(&folder)).custom);
        let chosen = folder.read("ashell-experimental.toml");
        assert!(chosen.contains("max_volume = 130"), "{chosen}");
        assert!(!chosen.contains("[zone.mine]"), "{chosen}");

        // Another layout keeps the bar kept.
        choose(&config_in(&folder), &LAYOUTS[1], &nord()).unwrap();
        restore(&config_in(&folder), &nord()).unwrap();

        let restored = folder.read("ashell-experimental.toml");
        assert_eq!(start(&config_in(&folder)), Start::Own);
        assert_eq!(
            toml::from_str::<toml::Table>(&restored).unwrap(),
            toml::from_str::<toml::Table>(own).unwrap()
        );
        assert!(restored.contains("# My bar."), "{restored}");
        assert!(!restored.contains("Custom tile"), "{restored}");
    }

    #[test]
    fn keys_written_at_the_top_stay_in_their_table() {
        let folder = Folder::new("configurator-dotted");
        let own = "settings.max_volume = 130\nbar.main.start = [\"clock\"]\n";
        std::fs::write(config_in(&folder), own).unwrap();
        let read =
            || toml::from_str::<toml::Table>(&folder.read("ashell-experimental.toml")).unwrap();

        choose(&config_in(&folder), &LAYOUTS[1], &nord()).unwrap();

        let chosen = read();
        assert_eq!(chosen["settings"]["max_volume"].as_integer(), Some(130));
        assert_eq!(
            chosen["appearance"].as_table().map(toml::Table::len),
            Some(1)
        );

        restore(&config_in(&folder), &nord()).unwrap();

        let restored = read();
        assert_eq!(restored["settings"]["max_volume"].as_integer(), Some(130));
        assert_eq!(restored["bar"]["main"]["start"][0].as_str(), Some("clock"));
        assert_eq!(start(&config_in(&folder)), Start::Own);
    }

    #[test]
    fn custom_keeps_a_bar_written_by_hand_since_aside() {
        let folder = Folder::new("configurator-custom-swap");
        let first = "[bar.main]\nstart = [\"clock\"]\n";
        std::fs::write(config_in(&folder), first).unwrap();
        choose(&config_in(&folder), &LAYOUTS[1], &nord()).unwrap();
        let second = "[bar.main]\nend = [\"status\"]\n";
        std::fs::write(config_in(&folder), second).unwrap();

        restore(&config_in(&folder), &nord()).unwrap();
        restore(&config_in(&folder), &nord()).unwrap();

        let bar = toml::from_str::<toml::Table>(&folder.read("ashell-experimental.toml")).unwrap();
        assert_eq!(bar["bar"]["main"]["end"][0].as_str(), Some("status"));
    }

    #[test]
    fn a_first_config_has_a_blank_line_after_its_look() {
        let folder = Folder::new("configurator-first-spacing");

        choose(&config_in(&folder), &LAYOUTS[3], &nord()).unwrap();

        let written = folder.read("ashell-experimental.toml");
        assert!(
            written.starts_with("[appearance]\nimport = \"appearance.toml\"\n\n"),
            "{written}"
        );
    }

    #[test]
    fn a_bar_kept_before_is_backed_up_when_another_is_kept() {
        let folder = Folder::new("configurator-custom-backup");
        let config = config_in(&folder);
        let first = "[bar.main]\nstart = [\"clock\"]\n";
        std::fs::write(&config, first).unwrap();
        choose(&config, &LAYOUTS[2], &nord()).unwrap();
        let mut tweaked = folder.read("ashell-experimental.toml");
        tweaked.push_str("hover = true\n");
        std::fs::write(&config, tweaked).unwrap();

        choose(&config, &LAYOUTS[1], &nord()).unwrap();
        // The same bar kept again makes no other copy.
        std::fs::write(&config, first).unwrap();
        choose(&config, &LAYOUTS[1], &nord()).unwrap();
        std::fs::write(&config, first).unwrap();
        choose(&config, &LAYOUTS[1], &nord()).unwrap();

        let backups: Vec<String> = std::fs::read_dir(config.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("ashell-experimental.custom.2"))
            .collect();
        assert_eq!(backups.len(), 2, "{backups:?}");
        let is_first = |name: &str| {
            let kept = toml::from_str::<toml::Table>(&folder.read(name)).unwrap();
            kept["bar"]["main"]["start"][0].as_str() == Some("clock")
        };
        assert_eq!(
            backups.iter().filter(|name| is_first(name)).count(),
            1,
            "{backups:?}"
        );
        assert!(is_first("ashell-experimental.custom.toml"));
    }

    #[test]
    fn a_kept_bar_that_is_not_toml_is_left_out() {
        let folder = Folder::new("configurator-custom-broken");
        choose(&config_in(&folder), &LAYOUTS[1], &nord()).unwrap();
        let chosen = folder.read("ashell-experimental.toml");
        std::fs::write(custom_file(&config_in(&folder)), "[bar.main\n").unwrap();

        assert!(restore(&config_in(&folder), &nord()).is_err());
        assert_eq!(folder.read("ashell-experimental.toml"), chosen);
    }

    #[test]
    fn every_layout_reads_without_a_problem_on_either_edge() {
        for layout in &LAYOUTS {
            for edge in [Position::Top, Position::Bottom] {
                let text = layout.text(edge);
                assert!(
                    text.contains(r#""status""#),
                    "{}: no status zone, whose panel opens the window again",
                    (layout.name)()
                );

                let parsed = crate::config::parse(&text).unwrap();
                assert!(
                    parsed.problems.is_empty(),
                    "{}: {:?}",
                    (layout.name)(),
                    parsed.problems
                );
                assert_eq!(parsed.config.bars[0].position, edge);
            }
        }
    }
}
