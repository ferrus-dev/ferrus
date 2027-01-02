//! The images inside the program: the logo, and the icons of the interface.

use gpui::{AssetSource, Result, SharedString};
use gpui_kit_assets::Assets as ComponentIcons;
use std::borrow::Cow;

pub const LOGO: &str = "ferrus/logo.svg";

gpui_kit_assets::icon_assets!(
    Icons,
    [
        Archive,
        ArrowUp,
        Bot,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        CircleAlert,
        Ellipsis,
        Files,
        FileText,
        FolderPlus,
        GitBranch,
        Info,
        ListChecks,
        ListTodo,
        MessageSquare,
        PanelLeft,
        Pencil,
        ScrollText,
        SearchCheck,
        Plus,
        Play,
        RefreshCw,
        Settings,
        Square,
        SquarePen,
        Wrench,
        X,
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == LOGO {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/logo.svg"))));
        }
        match Icons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => ComponentIcons.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut found = ComponentIcons.list(path)?;
        found.extend(Icons.list(path)?);
        Ok(found)
    }
}
