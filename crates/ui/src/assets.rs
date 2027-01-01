use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub struct Assets;

impl AssetSource for Assets {
  fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
    if let Some(data) = ely_gpui_component::Assets.load(path)? {
      return Ok(Some(data));
    }
    gpui_kit::assets::Assets.load(path)
  }

  fn list(&self, path: &str) -> Result<Vec<SharedString>> {
    let mut names = ely_gpui_component::Assets.list(path)?;
    names.extend(gpui_kit::assets::Assets.list(path)?);
    names.sort();
    names.dedup();
    Ok(names)
  }
}
