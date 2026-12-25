use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub struct Assets;

const WORDMARKS: &[(&str, &[u8])] = &[
    (
        "icons/desegnos-wordmark-light.svg",
        include_bytes!("../assets/icons/desegnos-wordmark-light.svg"),
    ),
    (
        "icons/desegnos-wordmark-dark.svg",
        include_bytes!("../assets/icons/desegnos-wordmark-dark.svg"),
    ),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = WORDMARKS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        if let Some(slug)=path.strip_prefix("ui-icons/").and_then(|name|name.strip_suffix(".svg")){
            return Ok(desegnos_core::lucide_icon(slug).map(|entry|Cow::Owned(entry.preview_svg().into_bytes())));
        }
        if path.starts_with("icons/") {
            return Ok(crate::icons::ICONS
                .iter()
                .find(|(name, _)| path == format!("icons/{name}.svg"))
                .map(|(_, bytes)| Cow::Borrowed(*bytes)));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_component_assets::Assets.list(path)?;
        names.extend(
            crate::icons::ICONS
                .iter()
                .map(|(name, _)| SharedString::from(format!("icons/{name}.svg")))
                .chain(
                    WORDMARKS
                        .iter()
                        .map(|(name, _)| SharedString::from(*name)),
                )
                .filter(|name| name.starts_with(path)),
        );
        if path.starts_with("ui-icons/"){
            names.extend(desegnos_core::lucide_icons().iter().map(|icon|SharedString::from(format!("ui-icons/{}.svg",icon.slug))).filter(|name|name.starts_with(path)));
        }
        Ok(names)
    }
}
