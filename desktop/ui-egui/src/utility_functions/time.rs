use chrono::{DateTime, Datelike, Local};

pub(crate) fn localize_timestamp(utc: &str) -> (String, String) {
	let Ok(date) = DateTime::parse_from_rfc3339(utc) else {
		return (utc.to_string(), Local::now().year().to_string());
	};
	let date = date.with_timezone(&Local);
	(date.format("%Y-%m-%d %H:%M %:z").to_string(), date.year().to_string())
}

/// The date in the short format of the system's locale, or month/day/year where the system isn't asked for it.
pub(crate) fn short_date(date: DateTime<Local>) -> String {
	system_short_date(date).unwrap_or_else(|| date.format("%-m/%-d/%Y").to_string())
}

#[cfg(target_os = "windows")]
fn system_short_date(date: DateTime<Local>) -> Option<String> {
	use windows::Win32::Foundation::SYSTEMTIME;
	use windows::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx};
	use windows::core::PCWSTR;

	const BUFFER_LENGTH: usize = 128;

	let system_time = SYSTEMTIME {
		wYear: date.year().try_into().ok()?,
		wMonth: date.month().try_into().ok()?,
		wDay: date.day().try_into().ok()?,
		..Default::default()
	};

	// A null locale name means the user's default locale
	let mut buffer = [0_u16; BUFFER_LENGTH];
	let length_with_terminator = unsafe { GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, Some(&system_time), PCWSTR::null(), Some(&mut buffer), PCWSTR::null()) };

	let length = usize::try_from(length_with_terminator).ok()?.checked_sub(1)?;
	String::from_utf16(buffer.get(..length)?).ok()
}

#[cfg(target_os = "macos")]
fn system_short_date(date: DateTime<Local>) -> Option<String> {
	use objc2::rc::{Retained, autoreleasepool};
	use objc2_foundation::{NSDate, NSDateFormatter, NSString};

	// Kept because making one is slow
	thread_local! {
		static FORMATTER: Retained<NSDateFormatter> = {
			let formatter = NSDateFormatter::new();
			formatter.setLocalizedDateFormatFromTemplate(&NSString::from_str("yMd"));
			formatter
		};
	}

	Some(autoreleasepool(|_| {
		let date = NSDate::dateWithTimeIntervalSince1970(date.timestamp() as f64);
		FORMATTER.with(|formatter| formatter.stringFromDate(&date).to_string())
	}))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn system_short_date(_: DateTime<Local>) -> Option<String> {
	None
}

#[cfg(test)]
mod tests {
	use super::*;
	use chrono::TimeZone;

	#[test]
	fn a_short_date_holds_the_day_and_the_year() {
		let date = Local.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).single().expect("noon is never skipped or repeated");
		let written = short_date(date);
		assert!(written.contains("25") && written.contains("26"), "{written}");
	}

	#[cfg(target_os = "windows")]
	#[test]
	fn windows_formats_the_date() {
		assert!(system_short_date(Local::now()).is_some_and(|date| !date.is_empty()));
	}
}
