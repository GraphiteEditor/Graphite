pub(crate) fn math_round(value: f64) -> f64 {
	if value < 0. && value.fract().abs() == 0.5 { value.ceil() } else { value.round() }
}

pub(crate) fn round_away_float_noise(value: f64) -> f64 {
	if value == 0. {
		return 0.;
	}
	if !value.is_finite() {
		return value;
	}

	let exponent = value.abs().log10().floor();
	for significant_digits in 1..=12 {
		let scale = 10_f64.powf(f64::from(significant_digits) - 1. - exponent);
		let rounded = math_round(value * scale) / scale;
		if ((rounded - value) / value).abs() < 1e-13 {
			return rounded;
		}
	}

	value
}

pub(crate) fn number_to_string(number: f64) -> String {
	if number.is_nan() {
		return "NaN".to_string();
	}
	if number == 0. {
		return "0".to_string();
	}
	if number.is_infinite() {
		return if number < 0. { "-Infinity" } else { "Infinity" }.to_string();
	}

	let sign = if number < 0. { "-" } else { "" };
	let scientific = format!("{:e}", number.abs());
	let (mantissa, exponent) = scientific.split_once('e').expect("Scientific notation has an exponent");
	let digits = mantissa.replace('.', "");
	let count = digits.len() as i32;
	let point = exponent.parse::<i32>().expect("The exponent is an integer") + 1;

	let unsigned = if (count..=21).contains(&point) {
		format!("{digits}{}", "0".repeat((point - count) as usize))
	} else if (1..=21).contains(&point) {
		format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
	} else if (-5..=0).contains(&point) {
		format!("0.{}{digits}", "0".repeat((-point) as usize))
	} else {
		let power = point - 1;
		let power_sign = if power < 0 { "-" } else { "+" };
		let fraction = if count > 1 { format!(".{}", &digits[1..]) } else { String::new() };
		format!("{}{fraction}e{power_sign}{}", &digits[..1], power.abs())
	};
	format!("{sign}{unsigned}")
}

pub(crate) fn to_fixed(number: f64, places: usize) -> String {
	if !number.is_finite() || number.abs() >= 1e21 {
		return number_to_string(number);
	}
	format!("{:.*}", places, if number == 0. { 0. } else { number })
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rounds_like_javascript() {
		assert_eq!(math_round(2.5), 3.);
		assert_eq!(math_round(-2.5), -2.);
		assert_eq!(math_round(-2.6), -3.);
		assert_eq!(math_round(0.49999999999999994), 0.);
	}

	#[test]
	fn removes_float_noise() {
		assert_eq!(round_away_float_noise(0.1 + 0.2), 0.3);
		assert_eq!(round_away_float_noise(1. / 3.), 1. / 3.);
		assert_eq!(round_away_float_noise(-0.), 0.);
	}

	#[test]
	fn writes_numbers_like_javascript() {
		for (number, written) in [
			(0., "0"),
			(-0., "0"),
			(1., "1"),
			(-12.5, "-12.5"),
			(100., "100"),
			(0.1, "0.1"),
			(0.000001, "0.000001"),
			(0.0000001, "1e-7"),
			(1.5e-7, "1.5e-7"),
			(123456789012345680000., "123456789012345680000"),
			(1e21, "1e+21"),
			(1.5e300, "1.5e+300"),
		] {
			assert_eq!(number_to_string(number), written);
		}
		assert_eq!(to_fixed(3.1, 2), "3.10");
		assert_eq!(to_fixed(-0., 2), "0.00");
	}
}
