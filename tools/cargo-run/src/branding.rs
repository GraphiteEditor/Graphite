use crate::{Error, archives};

pub fn setup() -> Result<(), Error> {
	archives::setup(".branding", "branding")
}
