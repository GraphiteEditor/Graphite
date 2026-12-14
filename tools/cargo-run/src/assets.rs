use crate::{Error, archives};

pub fn setup() -> Result<(), Error> {
	archives::setup("desktop/ui-next/.assets", "desktop/ui-next/assets")
}
