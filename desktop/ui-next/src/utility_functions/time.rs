use chrono::{DateTime, Datelike, Local};

pub(crate) fn localize_timestamp(utc: &str) -> (String, String) {
	let Ok(date) = DateTime::parse_from_rfc3339(utc) else {
		return (utc.to_string(), Local::now().year().to_string());
	};
	let date = date.with_timezone(&Local);
	(date.format("%Y-%m-%d %H:%M %:z").to_string(), date.year().to_string())
}
