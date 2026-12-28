// TODO(Timon): Replace with generalized icon crate

pub struct Icon {
	pub svg: &'static str,
	pub size: Option<u32>,
}

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

pub fn icon(name: &str) -> Option<&'static Icon> {
	let index = SOURCES.binary_search_by_key(&name, |&(name, _)| name).ok()?;
	Some(&SOURCES[index].1)
}

pub fn svg(name: &str) -> Option<&'static str> {
	icon(name).map(|icon| icon.svg)
}
