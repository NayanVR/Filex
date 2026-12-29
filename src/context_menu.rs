//! Right-click menu model: which rows a context menu shows, and how the
//! keyboard and the pointer move through them.
//!
//! Pure on purpose: the GPUI view (`workspace::render_menus`) draws these
//! rows and maps each [`Command`] onto a `Workspace` method, so the menu's
//! contents and its navigation are unit-tested without a window.
//!
//! The layout follows Windows 11 File Explorer's menu (an icon bar for the
//! clipboard/rename/share/delete verbs, then labelled rows, submenus marked
//! with a chevron), which also reads naturally on macOS and Linux. Items a
//! platform can't back are left out by the caller through [`Capabilities`],
//! never shown disabled.

use std::borrow::Cow;
use std::time::Duration;

use crate::settings::{FolderIcon, GroupBy, SortBy, SortSettings, ViewMode};

/// How long the pointer must rest on a submenu row before the submenu
/// opens, and on another row before an open one closes. Windows' default
/// `MenuShowDelay` is 400 ms; slightly shorter keeps diagonal travel into
/// the submenu forgiving without feeling sluggish.
pub const SUBMENU_HOVER_DELAY: Duration = Duration::from_millis(300);

/// What activating a menu row does. The view owns the mapping to actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Cut,
    Copy,
    Rename,
    Share,
    /// The OS's own network-sharing settings for a folder (FIL-43).
    ShareOnNetwork,
    Delete,
    Open,
    OpenInNewTab,
    QuickLook,
    EditTags,
    Reveal,
    AddToFavorites,
    RemoveFromFavorites,
    AddToShelf,
    CompressToZip,
    CopyAsPath,
    IndexFolder,
    FolderIcon,
    Properties,
    Paste,
    OpenInTerminal,
    NewFolder,
    SetView(ViewMode),
    /// Grid icons a step larger (`1`) or smaller (`-1`).
    Zoom(i8),
    SetSort(SortBy),
    SetAscending(bool),
    /// Split listings into sections.
    SetGroup(GroupBy),
    /// Launch the target in the `n`th app of the Open With list.
    OpenInApp(usize),
    /// The OS's own application chooser.
    ChooseOtherApp,
    /// Sidebar favorites: move one place up (`-1`) or down (`1`).
    MoveFavorite(isize),
    /// Set a folder's icon; `None` is Automatic.
    SetFolderIcon(Option<FolderIcon>),
    /// File into the `n`th folder of the "Move to" list ([`filing_menu`]).
    MoveTo(usize),
    /// File into a folder browsed to.
    MoveToOther,
    /// Leave a new file where it is and take it off the Just in page.
    KeepHere,
    /// Unmount a network drive (FIL-60).
    Disconnect,
    /// A row that only opens its submenu (see [`Item::submenu`]).
    OpenSubmenu,
}

impl Command {
    /// A stable id for the command, without the value it carries (an app
    /// index, an icon). Used as an analytics label.
    pub fn id(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Copy => "copy",
            Self::Rename => "rename",
            Self::Share => "share",
            Self::ShareOnNetwork => "share_network",
            Self::Delete => "delete",
            Self::Open => "open",
            Self::OpenInNewTab => "open_in_new_tab",
            Self::QuickLook => "quick_look",
            Self::EditTags => "edit_tags",
            Self::Reveal => "reveal",
            Self::AddToFavorites => "add_favorite",
            Self::RemoveFromFavorites => "remove_favorite",
            Self::AddToShelf => "add_to_shelf",
            Self::CompressToZip => "compress",
            Self::CopyAsPath => "copy_as_path",
            Self::IndexFolder => "index_folder",
            Self::FolderIcon => "folder_icon_menu",
            Self::Properties => "properties",
            Self::Paste => "paste",
            Self::OpenInTerminal => "open_in_terminal",
            Self::NewFolder => "new_folder",
            Self::SetView(_) => "set_view",
            Self::Zoom(_) => "zoom",
            Self::SetSort(_) => "set_sort",
            Self::SetAscending(_) => "set_ascending",
            Self::SetGroup(_) => "set_group",
            Self::OpenInApp(_) => "open_in_app",
            Self::ChooseOtherApp => "choose_other_app",
            Self::MoveFavorite(_) => "move_favorite",
            Self::SetFolderIcon(_) => "set_folder_icon",
            Self::MoveTo(_) => "move_to",
            Self::MoveToOther => "move_to_other",
            Self::KeepHere => "keep_here",
            Self::Disconnect => "disconnect",
            Self::OpenSubmenu => "open_submenu",
        }
    }
}

/// The submenus a row can open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submenu {
    /// Apps that can open the file; listed off the UI thread.
    OpenWith,
    View,
    SortBy,
    GroupBy,
}

/// One activatable row (or one button of the icon bar).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub command: Command,
    pub label: Cow<'static, str>,
    /// `icons/<name>.svg`, drawn in the leading icon column.
    pub icon: Option<&'static str>,
    /// Shortcut-catalog id whose live key binding is shown on the right.
    pub shortcut: Option<&'static str>,
    /// Radio/check mark for the current choice in View and Sort by.
    pub checked: bool,
    /// Destructive (warn colour).
    pub danger: bool,
    /// Shown but inert (Paste with nothing to paste): a command whose
    /// availability changes stays put, so the menu keeps its shape.
    pub disabled: bool,
    pub submenu: Option<Submenu>,
}

impl Item {
    fn new(command: Command, label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            command,
            label: label.into(),
            icon: None,
            shortcut: None,
            checked: false,
            danger: false,
            disabled: false,
            submenu: None,
        }
    }

    fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    fn shortcut(mut self, id: &'static str) -> Self {
        self.shortcut = Some(id);
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    fn disabled_if(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn submenu(command_label: impl Into<Cow<'static, str>>, submenu: Submenu) -> Self {
        let mut item = Self::new(Command::OpenSubmenu, command_label);
        item.submenu = Some(submenu);
        item
    }
}

/// One line of a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Dim, non-interactive (the name the menu is about).
    Heading(String),
    Separator,
    /// A horizontal strip of icon-only buttons (Windows 11's top bar).
    Icons(Vec<Item>),
    Item(Item),
}

/// What the running platform can back. Rows for anything `false` are
/// omitted rather than shown disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// A system share sheet (Windows 10+, macOS).
    pub share: bool,
    /// The OS has a place to share a folder on the network. Linux desktops
    /// have no common one.
    pub share_network: bool,
    /// A terminal can be launched in a folder.
    pub terminal: bool,
    /// Cut/Copy/Rename/Delete as Explorer's icon strip. A Mac menu names
    /// every command, with its key, so there they are rows instead.
    pub icon_strip: bool,
}

impl Capabilities {
    /// The running platform's capabilities.
    pub fn current() -> Self {
        Self {
            share: cfg!(any(windows, target_os = "macos")),
            share_network: cfg!(any(windows, target_os = "macos")),
            terminal: true,
            icon_strip: !cfg!(target_os = "macos"),
        }
    }
}

/// The trash verb in the platform's own words: Windows says Delete (to the
/// Recycle Bin), macOS and Linux desktops say Move to Trash.
pub const DELETE_LABEL: &str = if cfg!(windows) {
    "Delete"
} else {
    "Move to Trash"
};

/// The inspector command in the platform's own words.
pub const PROPERTIES_LABEL: &str = if cfg!(target_os = "macos") {
    "Get Info"
} else {
    "Properties"
};

/// Facts about a file/folder row the menu was opened on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryFacts {
    /// Heading text (the item's name, or "N items").
    pub heading: String,
    /// Selected items the menu acts on (at least 1).
    pub count: usize,
    pub is_dir: bool,
    /// A search result rather than a row of the folder on screen.
    pub from_search: bool,
    /// The folder is already pinned to the sidebar's Favorites.
    pub favorite: bool,
}

/// The menu for one or more selected files/folders.
pub fn entry_menu(facts: &EntryFacts, caps: Capabilities) -> Vec<Row> {
    let single = facts.count <= 1;
    let mut rows = vec![Row::Heading(facts.heading.clone())];

    let mut icons = vec![
        Item::new(Command::Cut, "Cut")
            .icon("icons/scissors.svg")
            .shortcut("cut"),
        Item::new(Command::Copy, "Copy")
            .icon("icons/copy.svg")
            .shortcut("copy"),
    ];
    // Renaming edits a row of the folder on screen; search results reveal
    // instead.
    if single && !facts.from_search {
        let rename = Item::new(Command::Rename, "Rename").icon("icons/pencil.svg");
        // F2 is Explorer's key; on a Mac keyboard it needs fn, so the menu
        // doesn't advertise it there.
        icons.push(if cfg!(target_os = "macos") {
            rename
        } else {
            rename.shortcut("rename")
        });
    }
    // Share sheets take files, not folders (Explorer greys it out too).
    if caps.share && !facts.is_dir {
        icons.push(Item::new(Command::Share, "Share").icon("icons/share.svg"));
    }
    icons.push(
        Item::new(Command::Delete, DELETE_LABEL)
            .icon("icons/trash-2.svg")
            .shortcut("trash")
            .danger(),
    );
    let strip = caps.icon_strip;
    if !strip {
        return named_menu(rows, icons, facts, caps);
    }
    rows.push(Row::Icons(icons));

    if single {
        rows.push(Row::Item(
            Item::new(Command::Open, "Open")
                .icon("icons/external-link.svg")
                .shortcut("open"),
        ));
        if facts.is_dir {
            rows.push(Row::Item(
                Item::new(Command::OpenInNewTab, "Open in New Tab").icon("icons/app-window.svg"),
            ));
        } else {
            rows.push(Row::Item(
                Item::submenu("Open With", Submenu::OpenWith).icon("icons/app-window.svg"),
            ));
        }
        if facts.from_search {
            rows.push(Row::Item(
                Item::new(Command::Reveal, "Reveal in Folder").icon("icons/folder.svg"),
            ));
        }
        rows.push(Row::Separator);
    }
    if single && facts.is_dir {
        rows.push(Row::Item(if facts.favorite {
            Item::new(Command::RemoveFromFavorites, "Remove from Sidebar").icon("icons/star.svg")
        } else {
            Item::new(Command::AddToFavorites, "Add to Sidebar").icon("icons/star.svg")
        }));
    }
    rows.push(Row::Item(
        Item::new(Command::AddToShelf, "Add to Shelf")
            .icon("icons/stack.svg")
            .shortcut("shelf"),
    ));
    rows.push(Row::Item(
        Item::new(Command::CompressToZip, "Compress to ZIP").icon("icons/archive.svg"),
    ));
    rows.push(Row::Item(
        Item::new(Command::CopyAsPath, "Copy as Path")
            .icon("icons/link.svg")
            .shortcut("copy_path"),
    ));
    if single && facts.is_dir {
        // Folder tools, apart from the file actions above.
        rows.push(Row::Separator);
        rows.push(Row::Item(
            Item::new(Command::IndexFolder, "Include in Search").icon("icons/folder-search.svg"),
        ));
        rows.push(Row::Item(
            Item::new(Command::FolderIcon, "Change Icon…").icon("icons/palette.svg"),
        ));
        rows.extend(share_on_network(caps));
    }
    if single && facts.is_dir && caps.terminal && !facts.from_search {
        rows.push(Row::Item(
            Item::new(Command::OpenInTerminal, "Open in Terminal").icon("icons/terminal.svg"),
        ));
    }
    rows.push(Row::Separator);
    rows.push(Row::Item(
        Item::new(Command::Properties, PROPERTIES_LABEL)
            .icon("icons/info.svg")
            .shortcut("properties"),
    ));
    rows
}

/// A folder's network-sharing row, where the OS has such settings.
fn share_on_network(caps: Capabilities) -> Option<Row> {
    caps.share_network.then(|| {
        Row::Item(Item::new(Command::ShareOnNetwork, "Share on Network…").icon("icons/server.svg"))
    })
}

/// The entry menu with every command named (macOS): grouped as Finder
/// groups them — open, then the clipboard and the item itself, then
/// organising, then the item's appearance and info.
fn named_menu(
    mut rows: Vec<Row>,
    file_actions: Vec<Item>,
    facts: &EntryFacts,
    caps: Capabilities,
) -> Vec<Row> {
    let single = facts.count <= 1;
    let folder = single && facts.is_dir;
    if single {
        rows.push(Row::Item(
            Item::new(Command::Open, "Open")
                .icon("icons/external-link.svg")
                .shortcut("open"),
        ));
        rows.push(Row::Item(if facts.is_dir {
            Item::new(Command::OpenInNewTab, "Open in New Tab").icon("icons/app-window.svg")
        } else {
            Item::submenu("Open With", Submenu::OpenWith).icon("icons/app-window.svg")
        }));
        if folder && caps.terminal && !facts.from_search {
            rows.push(Row::Item(
                Item::new(Command::OpenInTerminal, "Open in Terminal").icon("icons/terminal.svg"),
            ));
        }
        rows.push(Row::Item(
            Item::new(Command::QuickLook, "Quick Look")
                .icon("icons/image.svg")
                .shortcut("quick_look"),
        ));
        if facts.from_search {
            rows.push(Row::Item(
                Item::new(Command::Reveal, "Reveal in Folder").icon("icons/folder.svg"),
            ));
        }
        rows.push(Row::Separator);
    }
    // Cut, Copy, Copy as Path, then the rest (Rename, Share, Trash).
    for item in file_actions {
        let after_copy = item.command == Command::Copy;
        rows.push(Row::Item(item));
        if after_copy {
            rows.push(Row::Item(
                Item::new(Command::CopyAsPath, "Copy as Path")
                    .icon("icons/link.svg")
                    .shortcut("copy_path"),
            ));
        }
    }
    rows.push(Row::Separator);
    if folder {
        rows.push(Row::Item(if facts.favorite {
            Item::new(Command::RemoveFromFavorites, "Remove from Sidebar").icon("icons/star.svg")
        } else {
            Item::new(Command::AddToFavorites, "Add to Sidebar").icon("icons/star.svg")
        }));
    }
    rows.push(Row::Item(
        Item::new(Command::AddToShelf, "Add to Shelf")
            .icon("icons/stack.svg")
            .shortcut("shelf"),
    ));
    rows.push(Row::Item(
        Item::new(Command::CompressToZip, "Compress to ZIP").icon("icons/archive.svg"),
    ));
    if single {
        rows.push(Row::Item(
            Item::new(Command::EditTags, "Tags…").icon("icons/tag.svg"),
        ));
    }
    if folder {
        rows.push(Row::Item(
            Item::new(Command::IndexFolder, "Include in Search").icon("icons/folder-search.svg"),
        ));
    }
    rows.push(Row::Separator);
    if folder {
        rows.push(Row::Item(
            Item::new(Command::FolderIcon, "Change Icon…").icon("icons/palette.svg"),
        ));
        rows.extend(share_on_network(caps));
    }
    rows.push(Row::Item(
        Item::new(Command::Properties, PROPERTIES_LABEL)
            .icon("icons/info.svg")
            .shortcut("properties"),
    ));
    rows
}

/// Facts about the folder whose empty space was right-clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackgroundFacts {
    /// Something is on Filex's file clipboard.
    pub can_paste: bool,
}

/// The menu for a folder's empty background.
pub fn background_menu(facts: BackgroundFacts, caps: Capabilities) -> Vec<Row> {
    let mut rows = vec![
        Row::Item(Item::submenu("View", Submenu::View).icon("icons/layout-grid.svg")),
        Row::Item(Item::submenu("Sort By", Submenu::SortBy).icon("icons/arrow-up-down.svg")),
        Row::Item(Item::submenu("Group By", Submenu::GroupBy).icon("icons/list.svg")),
        Row::Separator,
        // The submenu held one item; a row of its own is one click less.
        Row::Item(
            Item::new(Command::NewFolder, "New Folder")
                .icon("icons/plus.svg")
                .shortcut("new_folder"),
        ),
    ];
    // Always listed, greyed while there's nothing to paste.
    rows.push(Row::Item(
        Item::new(Command::Paste, "Paste")
            .icon("icons/clipboard.svg")
            .shortcut("paste")
            .disabled_if(!facts.can_paste),
    ));
    rows.push(Row::Separator);
    if caps.terminal {
        rows.push(Row::Item(
            Item::new(Command::OpenInTerminal, "Open in Terminal").icon("icons/terminal.svg"),
        ));
    }
    rows.push(Row::Item(
        Item::new(Command::Properties, PROPERTIES_LABEL)
            .icon("icons/info.svg")
            .shortcut("properties"),
    ));
    rows
}

/// `rows` for something on an SFTP or FTP server: without what needs a file
/// on this computer, and calling a delete what it is there. "Disconnect" is
/// signing out, on every system.
pub fn on_server(rows: Vec<Row>) -> Vec<Row> {
    let works = |item: &Item| {
        !matches!(
            item.command,
            Command::Share
                | Command::ShareOnNetwork
                | Command::CompressToZip
                | Command::IndexFolder
                | Command::EditTags
                | Command::OpenInTerminal
        ) && item.submenu != Some(Submenu::OpenWith)
    };
    let reword = |mut item: Item| {
        match item.command {
            Command::Delete => item.label = "Delete…".into(),
            Command::Disconnect => item.label = "Disconnect".into(),
            _ => {}
        }
        item
    };
    let mut kept: Vec<Row> = Vec::new();
    for row in rows {
        match row {
            Row::Item(item) if works(&item) => kept.push(Row::Item(reword(item))),
            Row::Icons(items) => kept.push(Row::Icons(
                items.into_iter().filter(works).map(reword).collect(),
            )),
            Row::Item(_) => {}
            // Separators whose section went away go with it.
            Row::Separator if matches!(kept.last(), None | Some(Row::Separator)) => {}
            row => kept.push(row),
        }
    }
    if let Some(Row::Separator) = kept.last() {
        kept.pop();
    }
    kept
}

/// The menu for a folder pinned in the sidebar's Favorites.
pub fn favorite_menu(heading: String) -> Vec<Row> {
    vec![
        Row::Heading(heading),
        Row::Item(Item::new(Command::MoveFavorite(-1), "Move Up")),
        Row::Item(Item::new(Command::MoveFavorite(1), "Move Down")),
        Row::Separator,
        Row::Item(Item::new(Command::FolderIcon, "Change Icon…")),
        Row::Item(
            Item::new(Command::RemoveFromFavorites, "Remove from Sidebar")
                .icon("icons/star.svg")
                .danger(),
        ),
    ]
}

/// The menu for a drive in the sidebar or on This PC: open it, plus
/// disconnecting a network drive (FIL-60) or ejecting a removable one.
/// macOS calls both "Eject", like Finder. Windows has no eject for
/// removable drives yet, so they get only the open rows there.
pub fn drive_menu(heading: String, kind: crate::drives::DriveKind) -> Vec<Row> {
    use crate::drives::DriveKind;
    let mut rows = vec![
        Row::Heading(heading),
        Row::Item(Item::new(Command::Open, "Open").icon("icons/folder.svg")),
        Row::Item(Item::new(Command::OpenInNewTab, "Open in New Tab")),
    ];
    let remove = match kind {
        DriveKind::Network if cfg!(target_os = "macos") => Some(("Eject", "icons/server.svg")),
        DriveKind::Network => Some(("Disconnect", "icons/server.svg")),
        DriveKind::Removable if !cfg!(windows) => Some(("Eject", "icons/hard-drive.svg")),
        _ => None,
    };
    if let Some((label, icon)) = remove {
        rows.push(Row::Separator);
        rows.push(Row::Item(
            Item::new(Command::Disconnect, label).icon(icon).danger(),
        ));
    }
    rows
}

/// Where to put `count` files from the Just in page: `folders` by label,
/// likeliest first, then any other folder, or right where they are.
pub fn filing_menu(count: usize, folders: Vec<String>) -> Vec<Row> {
    let heading = match count {
        1 => "Move to".to_owned(),
        n => format!("Move {n} files to"),
    };
    let mut rows = vec![Row::Heading(heading)];
    rows.extend(folders.into_iter().enumerate().map(|(ix, label)| {
        Row::Item(Item::new(Command::MoveTo(ix), label).icon("icons/folder.svg"))
    }));
    rows.push(Row::Item(
        Item::new(Command::MoveToOther, "Other Folder…").icon("icons/folder-search.svg"),
    ));
    rows.push(Row::Separator);
    rows.push(Row::Item(
        Item::new(Command::KeepHere, "Keep Here").icon("icons/check.svg"),
    ));
    rows
}

/// The icon choices for one folder, the current one checked.
pub fn folder_icon_menu(current: Option<FolderIcon>) -> Vec<Row> {
    let choices = [
        (None, "Automatic"),
        (Some(FolderIcon::Plain), "Plain"),
        (Some(FolderIcon::Pictures), "Pictures"),
        (Some(FolderIcon::Music), "Music"),
        (Some(FolderIcon::Videos), "Videos"),
        (Some(FolderIcon::Documents), "Documents"),
        (Some(FolderIcon::Downloads), "Downloads"),
        (Some(FolderIcon::Code), "Code"),
        (Some(FolderIcon::Archives), "Archives"),
        (Some(FolderIcon::Desktop), "Desktop"),
    ];
    std::iter::once(Row::Heading("Folder Icon".into()))
        .chain(choices.into_iter().map(|(choice, label)| {
            Row::Item(Item::new(Command::SetFolderIcon(choice), label).checked(current == choice))
        }))
        .collect()
}

/// Rows of a submenu whose contents don't need a lookup.
/// [`Submenu::OpenWith`] is built by [`open_with_rows`] instead.
pub fn static_submenu(submenu: Submenu, view: ViewMode, sort: SortSettings) -> Vec<Row> {
    match submenu {
        Submenu::View => vec![
            Row::Item(
                Item::new(Command::SetView(ViewMode::List), "List")
                    .icon("icons/list.svg")
                    .checked(view == ViewMode::List),
            ),
            Row::Item(
                Item::new(Command::SetView(ViewMode::Grid), "Grid")
                    .icon("icons/layout-grid.svg")
                    .checked(view == ViewMode::Grid),
            ),
            Row::Separator,
            Row::Item(Item::new(Command::Zoom(1), "Larger Icons").shortcut("zoom_in")),
            Row::Item(Item::new(Command::Zoom(-1), "Smaller Icons").shortcut("zoom_out")),
        ],
        Submenu::SortBy => {
            let by = |key: SortBy, label: &'static str| {
                Row::Item(Item::new(Command::SetSort(key), label).checked(sort.by == key))
            };
            vec![
                by(SortBy::Name, "Name"),
                by(SortBy::Modified, "Date Modified"),
                by(SortBy::Kind, "Type"),
                by(SortBy::Size, "Size"),
                Row::Separator,
                Row::Item(
                    Item::new(Command::SetAscending(true), "Ascending").checked(sort.ascending),
                ),
                Row::Item(
                    Item::new(Command::SetAscending(false), "Descending").checked(!sort.ascending),
                ),
            ]
        }
        Submenu::GroupBy => {
            let by = |key: GroupBy, label: &'static str| {
                Row::Item(Item::new(Command::SetGroup(key), label).checked(sort.group == key))
            };
            vec![
                by(GroupBy::None, "None"),
                Row::Separator,
                by(GroupBy::Name, "Name"),
                by(GroupBy::Modified, "Date Modified"),
                by(GroupBy::Kind, "Type"),
                by(GroupBy::Size, "Size"),
            ]
        }
        Submenu::OpenWith => Vec::new(),
    }
}

/// The Open With submenu: one row per app name, then the OS chooser when
/// the platform has one (`other`). `None` apps means the lookup couldn't
/// list anything for the type, so only the chooser is offered.
pub fn open_with_rows(apps: Option<&[String]>, other: Option<&'static str>) -> Vec<Row> {
    let mut rows: Vec<Row> = apps
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(ix, name)| Row::Item(Item::new(Command::OpenInApp(ix), name.clone())))
        .collect();
    if let Some(label) = other {
        if !rows.is_empty() {
            rows.push(Row::Separator);
        }
        rows.push(Row::Item(Item::new(Command::ChooseOtherApp, label)));
    }
    if rows.is_empty() {
        rows.push(Row::Heading("No apps found".into()));
    }
    rows
}

/// A position in a menu: `row`, and the button within an icon bar (`col`,
/// 0 for ordinary rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    pub row: usize,
    pub col: usize,
}

impl Focus {
    pub fn row(row: usize) -> Self {
        Self { row, col: 0 }
    }
}

/// The item at `focus`, if it names one.
pub fn item_at(rows: &[Row], focus: Focus) -> Option<&Item> {
    match rows.get(focus.row)? {
        Row::Item(item) if focus.col == 0 => Some(item),
        Row::Icons(items) => items.get(focus.col),
        _ => None,
    }
}

fn focusable(row: &Row) -> bool {
    match row {
        Row::Item(item) => !item.disabled,
        Row::Icons(items) => !items.is_empty(),
        Row::Heading(_) | Row::Separator => false,
    }
}

/// The next focusable row after (`delta` > 0) or before `from`, wrapping
/// around like Windows menus. With nothing focused, Down starts at the
/// first row and Up at the last. Landing on an icon bar focuses its first
/// button.
pub fn step(rows: &[Row], from: Option<Focus>, delta: isize) -> Option<Focus> {
    let len = rows.len();
    if len == 0 {
        return None;
    }
    let mut row = match from {
        Some(focus) => focus.row,
        None if delta >= 0 => len - 1,
        None => 0,
    };
    for _ in 0..len {
        row = (row as isize + delta.signum()).rem_euclid(len as isize) as usize;
        if focusable(&rows[row]) {
            return Some(Focus::row(row));
        }
    }
    None
}

/// Left/Right within an icon bar; `None` at either end or off an icon bar.
pub fn step_in_row(rows: &[Row], focus: Focus, delta: isize) -> Option<Focus> {
    let Some(Row::Icons(items)) = rows.get(focus.row) else {
        return None;
    };
    let col = focus.col.checked_add_signed(delta)?;
    (col < items.len()).then_some(Focus {
        row: focus.row,
        col,
    })
}

/// Pointer-rest tracking for submenu rows: a submenu opens (or an open one
/// closes) only once the pointer has stayed on a row for
/// [`SUBMENU_HOVER_DELAY`], so sweeping across the menu doesn't flash
/// submenus open. The view schedules a timer per ticket from [`hover`] and
/// applies the result of [`fire`] only if that ticket is still current.
///
/// [`hover`]: HoverIntent::hover
/// [`fire`]: HoverIntent::fire
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HoverIntent {
    generation: u64,
    /// Row the pointer rests on; `None` for a row without a submenu.
    target: Option<Option<usize>>,
}

impl HoverIntent {
    /// The pointer entered a main-menu row: `submenu_row` is `Some(row)`
    /// when it opens a submenu. Returns a ticket to fire after the delay,
    /// or `None` when the target didn't change (no new timer needed).
    pub fn hover(&mut self, submenu_row: Option<usize>) -> Option<u64> {
        if self.target == Some(submenu_row) {
            return None;
        }
        self.target = Some(submenu_row);
        self.generation += 1;
        Some(self.generation)
    }

    /// The pointer reached the open submenu (or the keyboard took over):
    /// drop whatever was pending, so a close scheduled while crossing other
    /// rows on the way never fires.
    pub fn settle(&mut self) {
        self.target = None;
        self.generation += 1;
    }

    /// A ticket's timer elapsed: `Some(target)` if it's still current —
    /// `Some(Some(row))` opens that row's submenu, `Some(None)` closes the
    /// open one.
    pub fn fire(&mut self, ticket: u64) -> Option<Option<usize>> {
        if ticket != self.generation {
            return None;
        }
        self.target.take()
    }
}

/// Pick the row that opens `submenu` (to place its panel beside it).
pub fn submenu_row(rows: &[Row], submenu: Submenu) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, Row::Item(item) if item.submenu == Some(submenu)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Capabilities = Capabilities {
        share: true,
        share_network: true,
        terminal: true,
        icon_strip: true,
    };

    /// A Mac menu names every file action, with its key, where Explorer
    /// uses an unlabelled icon strip.
    #[test]
    fn without_the_strip_the_file_actions_are_named_rows() {
        let caps = Capabilities {
            icon_strip: false,
            ..ALL
        };
        let rows = entry_menu(&file(1), caps);
        assert!(!rows.iter().any(|row| matches!(row, Row::Icons(_))));
        let named: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(item) if item.command == Command::Delete => Some(item.shortcut),
                _ => None,
            })
            .collect();
        assert_eq!(named, [Some("trash")]);
    }

    fn file(count: usize) -> EntryFacts {
        EntryFacts {
            heading: "a.txt".into(),
            count,
            is_dir: false,
            from_search: false,
            favorite: false,
        }
    }

    /// Every entry-menu row carries a glyph, so labels line up and no
    /// row reads as an indented afterthought next to its neighbours.
    #[test]
    fn every_entry_menu_row_has_an_icon() {
        let variants = [
            file(1),
            file(3),
            EntryFacts {
                is_dir: true,
                ..file(1)
            },
            EntryFacts {
                from_search: true,
                ..file(1)
            },
        ];
        for facts in variants {
            for row in entry_menu(&facts, ALL) {
                if let Row::Item(item) = row {
                    assert!(item.icon.is_some(), "{:?} has no icon", item.label);
                }
            }
        }
    }

    fn commands(rows: &[Row]) -> Vec<Command> {
        rows.iter()
            .flat_map(|row| match row {
                Row::Item(item) => vec![item.command],
                Row::Icons(items) => items.iter().map(|i| i.command).collect(),
                _ => vec![],
            })
            .collect()
    }

    fn icon_bar(rows: &[Row]) -> Vec<Command> {
        rows.iter()
            .find_map(|row| match row {
                Row::Icons(items) => Some(items.iter().map(|i| i.command).collect()),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn file_menu_matches_the_windows_layout() {
        let rows = entry_menu(&file(1), ALL);
        assert_eq!(
            icon_bar(&rows),
            [
                Command::Cut,
                Command::Copy,
                Command::Rename,
                Command::Share,
                Command::Delete
            ]
        );
        assert_eq!(
            commands(&rows)[5..],
            [
                Command::Open,
                Command::OpenSubmenu,
                Command::AddToShelf,
                Command::CompressToZip,
                Command::CopyAsPath,
                Command::Properties,
            ]
        );
        assert_eq!(submenu_row(&rows, Submenu::OpenWith), Some(3));
    }

    #[test]
    fn folder_menu_has_favorites_and_terminal_but_no_open_with_or_share() {
        let facts = EntryFacts {
            is_dir: true,
            ..file(1)
        };
        let cmds = commands(&entry_menu(&facts, ALL));
        assert!(cmds.contains(&Command::AddToFavorites));
        assert!(cmds.contains(&Command::OpenInTerminal));
        assert!(!cmds.contains(&Command::Share));
        assert!(cmds.contains(&Command::ShareOnNetwork));
        assert!(!cmds.contains(&Command::OpenSubmenu));

        let pinned = EntryFacts {
            favorite: true,
            ..facts
        };
        let cmds = commands(&entry_menu(&pinned, ALL));
        assert!(cmds.contains(&Command::RemoveFromFavorites));
        assert!(!cmds.contains(&Command::AddToFavorites));
    }

    #[test]
    fn multi_selection_drops_single_item_actions() {
        let cmds = commands(&entry_menu(&file(3), ALL));
        for single in [Command::Open, Command::Rename, Command::OpenSubmenu] {
            assert!(!cmds.contains(&single), "{single:?} shown for 3 items");
        }
        for multi in [
            Command::Cut,
            Command::Copy,
            Command::Delete,
            Command::CompressToZip,
            Command::CopyAsPath,
            Command::Properties,
        ] {
            assert!(cmds.contains(&multi), "{multi:?} missing for 3 items");
        }
    }

    #[test]
    fn search_results_reveal_instead_of_rename() {
        let facts = EntryFacts {
            from_search: true,
            ..file(1)
        };
        let cmds = commands(&entry_menu(&facts, ALL));
        assert!(cmds.contains(&Command::Reveal));
        assert!(!cmds.contains(&Command::Rename));
    }

    #[test]
    fn unsupported_capabilities_are_left_out() {
        let none = Capabilities {
            share: false,
            share_network: false,
            terminal: false,
            icon_strip: true,
        };
        let cmds = commands(&entry_menu(&file(1), none));
        assert!(!cmds.contains(&Command::Share));
        let folder = EntryFacts {
            is_dir: true,
            ..file(1)
        };
        for icon_strip in [true, false] {
            let caps = Capabilities { icon_strip, ..none };
            assert!(!commands(&entry_menu(&folder, caps)).contains(&Command::ShareOnNetwork));
        }
        let cmds = commands(&background_menu(BackgroundFacts { can_paste: false }, none));
        assert!(!cmds.contains(&Command::OpenInTerminal));
    }

    #[test]
    fn background_menu_has_view_sort_new_and_a_paste_greyed_without_a_clipboard() {
        let rows = background_menu(BackgroundFacts { can_paste: false }, ALL);
        assert!(submenu_row(&rows, Submenu::View).is_some());
        assert!(submenu_row(&rows, Submenu::SortBy).is_some());
        assert!(commands(&rows).contains(&Command::NewFolder));
        // Present but inert, and skipped by the arrow keys.
        let paste = rows
            .iter()
            .position(|row| matches!(row, Row::Item(item) if item.command == Command::Paste))
            .unwrap();
        assert!(matches!(&rows[paste], Row::Item(item) if item.disabled));
        assert!(!focusable(&rows[paste]));
        let rows = background_menu(BackgroundFacts { can_paste: true }, ALL);
        assert!(commands(&rows).contains(&Command::Paste));
        assert!(commands(&rows).contains(&Command::Properties));
    }

    #[test]
    fn a_servers_menu_drops_what_needs_a_local_file() {
        for (is_dir, icon_strip) in [(false, false), (true, false), (false, true), (true, true)] {
            let facts = EntryFacts {
                heading: "a".into(),
                count: 1,
                is_dir,
                from_search: false,
                favorite: false,
            };
            let caps = Capabilities { icon_strip, ..ALL };
            let rows = on_server(entry_menu(&facts, caps));
            let left = commands(&rows);
            for gone in [
                Command::CompressToZip,
                Command::Share,
                Command::OpenInTerminal,
            ] {
                assert!(!left.contains(&gone), "{gone:?}");
            }
            for kept in [
                Command::Copy,
                Command::Rename,
                Command::Delete,
                Command::Open,
            ] {
                assert!(left.contains(&kept), "{kept:?}");
            }
            assert_ne!(rows.last(), Some(&Row::Separator));
            assert!(
                rows.windows(2)
                    .all(|pair| pair != [Row::Separator, Row::Separator])
            );
        }
    }

    #[test]
    fn folder_icon_menu_checks_only_the_current_choice() {
        let rows = folder_icon_menu(Some(FolderIcon::Music));
        let checked: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(item) if item.checked => Some(item.command),
                _ => None,
            })
            .collect();
        assert_eq!(checked, [Command::SetFolderIcon(Some(FolderIcon::Music))]);
        assert_eq!(commands(&folder_icon_menu(None)).len(), 10);
    }

    #[test]
    fn view_and_sort_submenus_check_the_current_choice() {
        let sort = SortSettings {
            by: SortBy::Size,
            ascending: false,
            directories_first: true,
            group: GroupBy::Kind,
        };
        let checked = |rows: Vec<Row>| -> Vec<Command> {
            rows.into_iter()
                .filter_map(|row| match row {
                    Row::Item(item) if item.checked => Some(item.command),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            checked(static_submenu(Submenu::View, ViewMode::Grid, sort)),
            [Command::SetView(ViewMode::Grid)]
        );
        assert_eq!(
            checked(static_submenu(Submenu::SortBy, ViewMode::List, sort)),
            [Command::SetSort(SortBy::Size), Command::SetAscending(false)]
        );
        assert_eq!(
            checked(static_submenu(Submenu::GroupBy, ViewMode::List, sort)),
            [Command::SetGroup(GroupBy::Kind)]
        );
    }

    #[test]
    fn open_with_rows_list_apps_then_the_chooser() {
        let apps = ["Notepad".to_string(), "Code".to_string()];
        let rows = open_with_rows(Some(&apps), Some("Choose another app…"));
        assert_eq!(
            commands(&rows),
            [
                Command::OpenInApp(0),
                Command::OpenInApp(1),
                Command::ChooseOtherApp
            ]
        );
        assert_eq!(rows[2], Row::Separator);
        // Lookup failed: just the chooser, no stray separator.
        assert_eq!(
            commands(&open_with_rows(None, Some("Choose…"))),
            [Command::ChooseOtherApp]
        );
        // Nothing at all (Linux with no handler): a dim placeholder.
        let empty = open_with_rows(Some(&[]), None);
        assert!(matches!(empty.as_slice(), [Row::Heading(_)]));
        assert_eq!(step(&empty, None, 1), None);
    }

    #[test]
    fn step_skips_headings_and_separators_and_wraps() {
        let rows = entry_menu(&file(1), ALL);
        // Heading at 0, icon bar at 1.
        let first = step(&rows, None, 1).unwrap();
        assert_eq!(first, Focus::row(1));
        let open = step(&rows, Some(first), 1).unwrap();
        assert_eq!(item_at(&rows, open).unwrap().command, Command::Open);
        let last = step(&rows, None, -1).unwrap();
        assert_eq!(item_at(&rows, last).unwrap().command, Command::Properties);
        // Wraps past the end (and over the heading) back to the icon bar.
        assert_eq!(step(&rows, Some(last), 1), Some(first));
        assert_eq!(step(&rows, Some(first), -1), Some(last));
    }

    #[test]
    fn left_right_move_within_the_icon_bar_only() {
        let rows = entry_menu(&file(1), ALL);
        let bar = Focus::row(1);
        let copy = step_in_row(&rows, bar, 1).unwrap();
        assert_eq!(item_at(&rows, copy).unwrap().command, Command::Copy);
        assert_eq!(step_in_row(&rows, bar, -1), None);
        let delete = Focus { row: 1, col: 4 };
        assert_eq!(item_at(&rows, delete).unwrap().command, Command::Delete);
        assert_eq!(step_in_row(&rows, delete, 1), None);
        // Ordinary rows don't move sideways (Right opens submenus there).
        assert_eq!(step_in_row(&rows, Focus::row(2), 1), None);
    }

    #[test]
    fn hover_intent_opens_after_rest_and_ignores_stale_timers() {
        let mut hover = HoverIntent::default();
        let open = hover.hover(Some(3)).unwrap();
        // Resting on the same row again schedules nothing new.
        assert_eq!(hover.hover(Some(3)), None);
        assert_eq!(hover.fire(open), Some(Some(3)));
        // Already fired: a duplicate timer is a no-op.
        assert_eq!(hover.fire(open), None);
    }

    #[test]
    fn sweeping_past_a_submenu_row_never_opens_it() {
        let mut hover = HoverIntent::default();
        let stale = hover.hover(Some(3)).unwrap();
        let close = hover.hover(None).unwrap();
        assert_eq!(hover.fire(stale), None);
        assert_eq!(hover.fire(close), Some(None));
    }

    #[test]
    fn reaching_the_submenu_cancels_a_pending_close() {
        let mut hover = HoverIntent::default();
        let open = hover.hover(Some(3)).unwrap();
        assert_eq!(hover.fire(open), Some(Some(3)));
        // Crossing a plain row on the way to the open submenu...
        let close = hover.hover(None).unwrap();
        // ...then arriving in it.
        hover.settle();
        assert_eq!(hover.fire(close), None);
        // Coming back to the parent row from the submenu re-arms normally.
        assert!(hover.hover(Some(3)).is_some());
    }

    #[test]
    fn a_drive_menu_opens_it_and_removes_only_what_can_be_removed() {
        use crate::drives::DriveKind;
        let commands = |kind| -> Vec<_> {
            drive_menu("Media".into(), kind)
                .iter()
                .filter_map(|row| match row {
                    Row::Item(item) => Some((item.command, item.danger)),
                    _ => None,
                })
                .collect()
        };
        let open = [(Command::Open, false), (Command::OpenInNewTab, false)];
        let remove = (Command::Disconnect, true);
        assert_eq!(
            drive_menu("Media".into(), DriveKind::Fixed)[0],
            Row::Heading("Media".into())
        );
        assert_eq!(
            commands(DriveKind::Fixed),
            open,
            "the system disk can't be ejected"
        );
        assert_eq!(commands(DriveKind::Network), [open[0], open[1], remove]);
        let removable = commands(DriveKind::Removable);
        if cfg!(windows) {
            assert_eq!(removable, open);
        } else {
            assert_eq!(removable, [open[0], open[1], remove]);
        }
    }
}
