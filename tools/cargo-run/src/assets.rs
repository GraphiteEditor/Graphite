use crate::{Error, archives};

pub fn setup() -> Result<(), Error> {
	archives::setup("desktop/ui-egui/.assets", "desktop/ui-egui/assets")
}
