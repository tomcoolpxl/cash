//
// Copyright (c) 2024-2026 Hemi Labs, Inc.
//
// This file is part of the posixutils-rs project covered under
// the MIT License.  For the full license text, please see the LICENSE
// file in the root directory of this project.
// SPDX-License-Identifier: MIT
//

use std::{fmt::Write, str::Chars};

const BASE_8_DIGITS: [char; 8] = ['0', '1', '2', '3', '4', '5', '6', '7'];
const BASE_10_DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const BASE_16_DIGITS_LOWER: [char; 16] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
];
const BASE_16_DIGITS_UPPER: [char; 16] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B', 'C', 'D', 'E', 'F',
];

/// Append formatted text to `target`.
fn push_fmt(target: &mut String, args: std::fmt::Arguments<'_>) {
    // Writing to a `String` never fails.
    let _ = target.write_fmt(args);
}

fn integer_hex_prefix_str(integer_format: IntegerFormat, args: &FormatArgs) -> &'static str {
    if args.alternative_form {
        if integer_format == IntegerFormat::HexLower {
            return "0x";
        } else if integer_format == IntegerFormat::HexUpper {
            return "0X";
        }
    }
    ""
}

fn decimal_point() -> char {
    '.'
}

fn copy_buffer_to_target(buffer: &[u8], target: &mut String) {
    for c in buffer.iter() {
        target.push(*c as char);
    }
}
fn pad_target(target: &mut String, padding: usize, byte: u8) {
    for _ in 0..padding {
        target.push(byte as char);
    }
}

fn number_to_digits(buffer: &mut [u8], mut value: u64, base: u64, digits: &[char]) -> usize {
    let mut index = buffer.len();
    while value != 0 {
        index -= 1;
        buffer[index] = digits[(value % base) as usize] as u8;
        value /= base;
    }
    buffer.len() - index
}

fn sign_str(is_negative: bool, args: &FormatArgs) -> &str {
    if is_negative {
        "-"
    } else if args.signed {
        "+"
    } else if args.prefix_space {
        " "
    } else {
        ""
    }
}

fn write_inf_or_nan(target: &mut String, value: f64, lowercase_version: bool, sign: &str) -> bool {
    if value.is_nan() {
        target.push_str(sign);
        target.push_str(if lowercase_version { "nan" } else { "NAN" });
        true
    } else if value.is_infinite() {
        target.push_str(sign);
        target.push_str(if lowercase_version { "inf" } else { "INF" });
        true
    } else {
        false
    }
}

/// Moves the `sign` written at `target[write_starting_index]`, before the spaces the
/// number was padded with, to stand in front of the number: `-  1.5` becomes `  -1.5`.
/// The bytes were swapped in place, under asserts that what was written is ASCII; the
/// text is rebuilt instead, which needs neither.
fn swap_sign_in_front_of_number(target: &mut String, sign: &str, write_starting_index: usize) {
    let Some(number) = target
        .get(write_starting_index..)
        .and_then(|written| written.strip_prefix(sign))
        .filter(|_| !sign.is_empty())
    else {
        return;
    };
    let digits = number.trim_start_matches(' ');
    let padding = number.len() - digits.len();
    let digits = digits.to_owned();
    target.truncate(write_starting_index);
    pad_target(target, padding, b' ');
    target.push_str(sign);
    target.push_str(&digits);
}

/// Removes the exponent part of the number at the end of `target` and writes it to `exponent_buffer`.
/// The exponent character is removed from `target` but is not written to `exponent_buffer`.
fn gather_exponent(target: &mut String) -> ([u8; 5], usize) {
    // there are at most 5 characters after the 'e'. One for the sign and four for the exponent
    // (4 = ceil(log10(2^11)), where 11 is the number of bits in the exponent of an f64)
    let mut exponent_buffer = [0u8; 5];
    let mut exponent_buffer_length = 0;
    // What follows the 'e' is ASCII, so each popped character is the byte looked at.
    while let Some(&c) = target.as_bytes().last().filter(|c| **c != b'e') {
        target.pop();
        exponent_buffer[exponent_buffer_length] = c;
        exponent_buffer_length += 1;
    }
    // pop the 'e' character
    target.pop();
    (exponent_buffer, exponent_buffer_length)
}

fn write_exponent(
    target: &mut String,
    exponent_buffer: &[u8; 5],
    mut exponent_buffer_length: usize,
    lowercase_version: bool,
    should_add_dot_after_number: bool,
) {
    if should_add_dot_after_number {
        target.push(decimal_point());
    }

    // push the exponent character
    if lowercase_version {
        target.push('e');
    } else {
        target.push('E');
    }

    // push the sign character
    if exponent_buffer[exponent_buffer_length - 1] != b'-' {
        target.push('+');
    } else {
        target.push('-');
        exponent_buffer_length -= 1;
    }

    // the exponent value should have at least two digits
    if exponent_buffer_length <= 1 {
        target.push('0');
    }
    // copy the rest of the buffer
    for c in exponent_buffer[0..exponent_buffer_length].iter().rev() {
        target.push(*c as char);
    }
}

fn base_scientific_float_format(
    args: &FormatArgs,
    target: &mut String,
    sign: &str,
    value: f64,
    precision: usize,
    width: usize,
) {
    // left justified
    //   sign integer_part <decimal_point> fractional_part e exponent_sign exponent_value padding
    // right justified zero padded
    //   sign padding integer_part <decimal point> fractional_part e exponent_sign exponent_value
    // right justified space padded
    //  padding sign integer_part <decimal point> fractional_part e exponent_sign exponent_value

    let write_starting_index = target.len();
    target.push_str(sign);
    if args.left_justified {
        push_fmt(target, format_args!("{:.1$e}", value, precision));
    } else if args.zero_padded {
        push_fmt(target, format_args!("{:01$.2$e}", value, width, precision))
    } else {
        push_fmt(target, format_args!("{:1$.2$e}", value, width, precision));
        swap_sign_in_front_of_number(target, sign, write_starting_index);
    }
}

#[derive(Default, Clone)]
pub struct FormatArgs {
    left_justified: bool,
    signed: bool,
    prefix_space: bool,
    alternative_form: bool,
    zero_padded: bool,
    width: usize,
    /// The width was given as `*`; its value must be fetched from the argument
    /// list (see `set_width`).
    width_star: bool,
    precision: Option<usize>,
    /// The precision was given as `.*`; its value must be fetched from the
    /// argument list (see `set_precision`).
    precision_star: bool,
}

impl FormatArgs {
    /// True if the field width was specified as `*` and must be supplied by the
    /// next argument.
    pub fn needs_width_arg(&self) -> bool {
        self.width_star
    }

    /// True if the precision was specified as `.*` and must be supplied by the
    /// next argument.
    pub fn needs_precision_arg(&self) -> bool {
        self.precision_star
    }

    /// Apply a `*` field width fetched from the argument list. Per C/POSIX a
    /// negative width means left-justified with the absolute value.
    pub fn set_width(&mut self, width: i64) {
        if width < 0 {
            self.left_justified = true;
        }
        self.width = usize::try_from(width.unsigned_abs()).unwrap_or(usize::MAX);
    }

    /// Apply a `.*` precision fetched from the argument list. A negative
    /// precision is treated as if the precision were omitted.
    pub fn set_precision(&mut self, precision: i64) {
        self.precision = if precision < 0 {
            None
        } else {
            Some(usize::try_from(precision).unwrap_or(usize::MAX))
        };
    }

    /// An error if the width or precision is past C's (`INT_MAX`), or cannot be
    /// allocated: the conversion's output takes at least that much room. Such a width
    /// was taken as given, and its padding hung awk or aborted it (posixutils f7cbfd89).
    pub fn reserve_room(&self, target: &mut String) -> Result<(), String> {
        const TOO_LARGE: &str = "field width or precision too large";
        let room = self.width.max(self.precision.unwrap_or(0));
        if room > i32::MAX as usize {
            return Err(TOO_LARGE.to_string());
        }
        target.try_reserve(room).map_err(|_| TOO_LARGE.to_string())
    }

    /// True if the width or precision is past what Rust's `format!` takes (65535): it
    /// panics there, so `%f`, `%e` and `%g` go through `fmt_write_wide_float`.
    pub fn is_past_rust_format(&self) -> bool {
        const LIMIT: usize = u16::MAX as usize;
        self.width > LIMIT || self.precision.is_some_and(|precision| precision > LIMIT)
    }
}

/// `%f`, `%e` or `%g` (`specifier`) with a width or precision past what Rust's
/// `format!` takes, as `write` would write it: `printf "%.70000f", 1` panicked. A
/// double has no more digits than this past its point (1074) or significant (767),
/// so the rest are zeros, which `%g` drops without `#`. The padding is added here.
pub fn fmt_write_wide_float(
    target: &mut String,
    specifier: char,
    args: &FormatArgs,
    write: impl FnOnce(&mut String, &FormatArgs),
) {
    const EXACT_DIGITS: usize = 1100;
    let mut narrow = args.clone();
    narrow.width = 0;
    narrow.left_justified = false;
    narrow.zero_padded = false;
    let mut zeros = 0;
    if let Some(precision) = args.precision
        && precision > EXACT_DIGITS
    {
        narrow.precision = Some(EXACT_DIGITS);
        zeros = precision - EXACT_DIGITS;
    }
    let mut body = String::new();
    write(&mut body, &narrow);
    if zeros > 0 && (!matches!(specifier, 'g' | 'G') || args.alternative_form) {
        let at = body.find(['e', 'E']).unwrap_or(body.len());
        body.insert_str(at, &"0".repeat(zeros));
    }
    let padding = args.width.saturating_sub(body.len());
    if args.left_justified {
        target.push_str(&body);
        pad_target(target, padding, b' ');
    } else if args.zero_padded {
        let sign = usize::from(body.starts_with(['-', '+', ' ']));
        let (sign, digits) = body.split_at(sign);
        target.push_str(sign);
        pad_target(target, padding, b'0');
        target.push_str(digits);
    } else {
        pad_target(target, padding, b' ');
        target.push_str(&body);
    }
}

/// Parse the conversion specifier arguments from the format string.
/// # Arguments
/// `iter` - An iterator over the characters of the format string. The iterator should be positioned
/// after the '%' character that starts the conversion specifier.
/// # Returns
/// A tuple containing the conversion specifier character and the parsed arguments.
///
/// The specifier is read as gawk reads it: flags, width and precision in any order, the
/// size modifiers `h`, `l` and `L` and any letter that is no conversion passed over
/// (`%hd` is `%d`), and a second `l` returned as the specifier, which the caller writes
/// out as it is, as it does any other character that ends the specifier and is no
/// conversion. The end of the format before a conversion is an error, for the caller to
/// write the specifier out as it is too. Such a specifier was a fatal error.
pub fn parse_conversion_specifier_args(iter: &mut Chars) -> Result<(char, FormatArgs), String> {
    /// The characters that end a specifier as a conversion.
    const CONVERSIONS: &str = "diouxXcseEfFgGaA";

    let mut result = FormatArgs::default();
    let mut in_precision = false;
    let mut width_digits = false;
    let mut seen_l = false;
    loop {
        let next = iter
            .next()
            .ok_or_else(|| "invalid format string".to_string())?;
        match next {
            '-' => result.left_justified = true,
            '+' => result.signed = true,
            ' ' => result.prefix_space = true,
            '#' => result.alternative_form = true,
            '0' if !in_precision && !width_digits => result.zero_padded = true,
            '0'..='9' => {
                let digit = next.to_digit(10).unwrap_or_default() as usize;
                if in_precision {
                    let precision = result.precision.unwrap_or_default();
                    result.precision = Some(precision.saturating_mul(10).saturating_add(digit));
                } else {
                    width_digits = true;
                    result.width = result.width.saturating_mul(10).saturating_add(digit);
                }
            }
            '.' => {
                in_precision = true;
                result.precision = Some(0);
            }
            '*' if in_precision => {
                // Precision supplied by the next argument; resolved by the caller.
                result.precision_star = true;
                result.precision = None;
            }
            // Width supplied by the next argument; resolved by the caller.
            '*' => result.width_star = true,
            'l' if seen_l => return Ok((next, result)),
            'l' => seen_l = true,
            c if CONVERSIONS.contains(c) => return Ok((c, result)),
            c if c.is_ascii_alphabetic() => {}
            other => return Ok((other, result)),
        }
    }
}

#[cfg_attr(test, derive(Debug))]
#[derive(PartialEq, Eq, Clone, Copy)]
pub enum IntegerFormat {
    Decimal,
    Octal,
    HexLower,
    HexUpper,
}

pub fn fmt_write_unsigned(
    target: &mut String,
    value: u64,
    integer_format: IntegerFormat,
    args: &FormatArgs,
) {
    let base;
    let digits: &[char];
    match integer_format {
        IntegerFormat::Decimal => {
            base = 10;
            digits = &BASE_10_DIGITS;
        }
        IntegerFormat::Octal => {
            base = 8;
            digits = &BASE_8_DIGITS;
        }
        IntegerFormat::HexLower => {
            base = 16;
            digits = &BASE_16_DIGITS_LOWER;
        }
        IntegerFormat::HexUpper => {
            base = 16;
            digits = &BASE_16_DIGITS_UPPER;
        }
    }

    // 22 is the maximum number of digits needed to represent a u64 in base 8 (the lowest base)
    // 22 = ceil(log8(u64::MAX))
    let mut buffer = [0u8; 22];
    let buffer_length = number_to_digits(&mut buffer, value, base, digits);
    let buffer_start = buffer.len() - buffer_length;

    let mut precision = args.precision.unwrap_or(1);

    // regarding the alternative form for octal numbers:
    // > For the o conversion specifier, it shall increase
    // > the precision to force the first digit of the result to be a zero
    // The digits of a number never start with a zero, and those of 0 are none at all, so
    // only zeros of precision put one first: `%#.0o` of 0 is "0", as in gawk (posixutils-rs
    // c6f355f7; it was empty).
    if args.alternative_form && integer_format == IntegerFormat::Octal && precision <= buffer_length
    {
        precision = buffer_length + 1;
    }

    // > For x or X conversion specifiers, a non-zero result shall have 0x
    // > (or 0X) prefixed to it.
    // `%#x` of 0 is "0", as in gawk; it was "0x0".
    let hex_prefix = if value == 0 {
        ""
    } else {
        integer_hex_prefix_str(integer_format, args)
    };

    // left justified:
    //    hex_prefix precision buffer padding
    // right justified zero padded:
    //    hex_prefix padding precision buffer
    // right justified space padded:
    //    padding hex_prefix precision buffer

    let number_length = buffer_length.max(precision) + hex_prefix.len();

    if args.left_justified {
        target.push_str(hex_prefix);
        if precision > buffer_length {
            pad_target(target, precision - buffer_length, b'0');
        }
        copy_buffer_to_target(&buffer[buffer_start..], target);
        pad_target(target, args.width.saturating_sub(number_length), b' ');
    } else if args.precision.is_none() && args.zero_padded {
        // > For d, i, o, u, x, and X conversion specifiers, if a precision
        // > is specified, the '0' flag shall be ignored
        target.push_str(hex_prefix);
        pad_target(target, args.width.saturating_sub(number_length), b'0');
        if precision > buffer_length {
            pad_target(target, precision - buffer_length, b'0');
        }
        copy_buffer_to_target(&buffer[buffer_start..], target);
    } else {
        pad_target(target, args.width.saturating_sub(number_length), b' ');
        target.push_str(hex_prefix);
        if precision > buffer_length {
            pad_target(target, precision - buffer_length, b'0');
        }
        copy_buffer_to_target(&buffer[buffer_start..], target);
    }
}

pub fn fmt_write_signed(target: &mut String, value: i64, args: &FormatArgs) {
    let unsigned_value = value.unsigned_abs();
    // 20 is the maximum number of digits needed to represent a u64 in base 10
    let mut buffer = [0u8; 20];
    let buffer_length = number_to_digits(&mut buffer, unsigned_value, 10, &BASE_10_DIGITS);
    let buffer_start = buffer.len() - buffer_length;
    write_signed_digits(target, value.is_negative(), &buffer[buffer_start..], args);
}

/// `%d` of a number, which may be beyond what an `i64` holds: such a number is written
/// with all of its digits, as gawk writes it (`printf "%d", 2^64` is
/// `18446744073709551616`), where a cast to `i64` saturated (`REVIEW_REPORT.md` TXT-02).
pub fn fmt_write_signed_f64(target: &mut String, value: f64, args: &FormatArgs) {
    if !value.is_finite() || value.abs() < 9_223_372_036_854_775_808.0 {
        fmt_write_signed(target, value as i64, args);
        return;
    }
    let digits = format!("{:.0}", value.trunc().abs());
    write_signed_digits(target, value.is_sign_negative(), digits.as_bytes(), args);
}

/// Writes a sign and the decimal `digits` of an integer, with the width, precision and
/// flags of `args`.
fn write_signed_digits(target: &mut String, negative: bool, digits: &[u8], args: &FormatArgs) {
    let buffer = digits;
    let buffer_length = digits.len();
    let buffer_start = 0;

    let precision = args.precision.unwrap_or(1);
    // Per C standard, precision overrides zero-flag for integer conversions
    let zero_padded = args.zero_padded && args.precision.is_none();

    let sign = sign_str(negative, args);
    let number_length = buffer_length.max(precision) + sign.len();

    // left justified:
    //    sign precision buffer padding
    // right justified zero padded:
    //    sign padding precision buffer
    // right justified space padded:
    //    padding sign precision buffer
    if args.left_justified {
        target.push_str(sign);
        pad_target(target, precision.saturating_sub(buffer_length), b'0');
        copy_buffer_to_target(&buffer[buffer_start..], target);
        pad_target(target, args.width.saturating_sub(number_length), b' ');
    } else if zero_padded {
        target.push_str(sign);
        pad_target(target, args.width.saturating_sub(number_length), b'0');
        pad_target(target, precision.saturating_sub(buffer_length), b'0');
        copy_buffer_to_target(&buffer[buffer_start..], target);
    } else {
        pad_target(target, args.width.saturating_sub(number_length), b' ');
        target.push_str(sign);
        pad_target(target, precision.saturating_sub(buffer_length), b'0');
        copy_buffer_to_target(&buffer[buffer_start..], target);
    }
}

pub fn fmt_write_hex_float(
    target: &mut String,
    value: f64,
    lowercase_version: bool,
    args: &FormatArgs,
) {
    let sign = sign_str(value.is_sign_negative(), args);
    if write_inf_or_nan(target, value, lowercase_version, sign) {
        return;
    }

    let bits = value.to_bits();
    let biased_exponent = ((bits >> 52) & 0x7ff) as i64;
    let raw_fraction = bits & 0x000f_ffff_ffff_ffff;
    let (exponent, mut sig) = if biased_exponent == 0 && raw_fraction == 0 {
        // Zero has exponent 0 (0x0p+0 / -0x0p+0).
        (0, 0u64)
    } else if biased_exponent == 0 {
        // Subnormal number
        (-1022, raw_fraction)
    } else {
        (biased_exponent - 1023, (1u64 << 52) | raw_fraction)
    };

    // Round to nearest even when explicit precision is less than 13 hex digits.
    if let Some(precision) = args.precision {
        if precision < 13 && sig != 0 {
            let shift = (13 - precision) * 4;
            let kept = sig >> shift;
            let rem = sig & ((1u64 << shift) - 1);
            let half = 1u64 << (shift - 1);
            let round_up = rem > half || (rem == half && (kept & 1) != 0);
            sig = (kept + u64::from(round_up)) << shift;
        }
    }

    let first_digit = char::from(b'0' + (sig >> 52) as u8);
    let fraction = sig & 0x000f_ffff_ffff_ffff;

    let exponent_sign = if exponent < 0 { '-' } else { '+' };
    let mut exponent_buffer = [0u8; 4];
    let mut exponent_buffer_length = number_to_digits(
        &mut exponent_buffer,
        exponent.unsigned_abs(),
        10,
        &BASE_10_DIGITS,
    );
    if exponent_buffer_length == 0 {
        exponent_buffer[exponent_buffer.len() - 1] = b'0';
        exponent_buffer_length = 1;
    }
    let exponent_buffer_start = exponent_buffer.len() - exponent_buffer_length;

    // leading 0s are significant in this case
    let mut fraction_buffer = [b'0'; 13];
    let x_char;
    let p_char;
    if lowercase_version {
        x_char = 'x';
        p_char = 'p';
        number_to_digits(&mut fraction_buffer, fraction, 16, &BASE_16_DIGITS_LOWER);
    } else {
        x_char = 'X';
        p_char = 'P';
        number_to_digits(&mut fraction_buffer, fraction, 16, &BASE_16_DIGITS_UPPER);
    };
    // > if the precision is missing and FLT_RADIX is a power of 2, then the
    // > precision shall be sufficient for an exact representation of the value
    let fraction_buffer_length;
    let extra_trailing_zeros;
    if let Some(precision) = args.precision {
        fraction_buffer_length = fraction_buffer.len().min(precision);
        extra_trailing_zeros = precision.saturating_sub(fraction_buffer_length);
    } else {
        fraction_buffer_length = fraction_buffer
            .iter()
            .rposition(|&c| c != b'0')
            .map_or(0, |i| i + 1);
        extra_trailing_zeros = 0;
    };

    let has_radix = fraction_buffer_length != 0 || args.alternative_form;
    let number_length = sign.len()
        + 3
        + usize::from(has_radix)
        + fraction_buffer_length
        + extra_trailing_zeros
        + 2
        + exponent_buffer_length;

    let copy_fraction = |target: &mut String| {
        if fraction_buffer_length != 0 {
            target.push(decimal_point());
            copy_buffer_to_target(&fraction_buffer[..fraction_buffer_length], target);
            pad_target(target, extra_trailing_zeros, b'0');
        } else if args.alternative_form {
            target.push(decimal_point());
        }
    };

    // left justified
    //   sign 0x first_digit <decimal point> fraction p exponent_sign exponent padding
    // right justified zero padded
    //   sign 0x padding first_digit <decimal point> fraction p exponent_sign exponent
    // right justified space padded
    //   padding sign 0x first_digit <decimal point> fraction p exponent_sign exponent
    if args.left_justified {
        target.push_str(sign);
        target.push('0');
        target.push(x_char);
        target.push(first_digit);
        copy_fraction(target);
        target.push(p_char);
        target.push(exponent_sign);
        copy_buffer_to_target(&exponent_buffer[exponent_buffer_start..], target);
        pad_target(target, args.width.saturating_sub(number_length), b' ');
    } else {
        if args.zero_padded {
            target.push_str(sign);
            target.push('0');
            target.push(x_char);
            pad_target(target, args.width.saturating_sub(number_length), b'0');
        } else {
            pad_target(target, args.width.saturating_sub(number_length), b' ');
            target.push_str(sign);
            target.push('0');
            target.push(x_char);
        }
        target.push(first_digit);
        copy_fraction(target);
        target.push(p_char);
        target.push(exponent_sign);
        copy_buffer_to_target(&exponent_buffer[exponent_buffer_start..], target);
    }
}

pub fn fmt_write_decimal_float(
    target: &mut String,
    value: f64,
    lowercase_version: bool,
    args: &FormatArgs,
) {
    let sign = sign_str(value.is_sign_negative(), args);
    if write_inf_or_nan(target, value, lowercase_version, sign) {
        return;
    }

    let value = value.abs();
    let precision = args.precision.unwrap_or(6);
    let write_starting_index = target.len();
    let should_add_dot_after_number = precision == 0 && args.alternative_form;
    let width = args
        .width
        .saturating_sub(sign.len() + should_add_dot_after_number as usize);

    // left justified
    //   sign integer_part <decimal_point> fractional_part padding
    // right justified zero padded
    //   sign padding integer_part <decimal point> fractional_part
    // right justified space padded
    //  padding sign integer_part <decimal point> fractional_part

    if args.left_justified {
        target.push_str(sign);
        push_fmt(target, format_args!("{:.1$}", value, precision));
        if should_add_dot_after_number {
            target.push(decimal_point());
        }
        let number_length = target.len() - write_starting_index;
        pad_target(target, args.width.saturating_sub(number_length), b' ');
    } else {
        if args.zero_padded {
            target.push_str(sign);
            push_fmt(target, format_args!("{:01$.2$}", value, width, precision));
        } else {
            target.push_str(sign);
            push_fmt(target, format_args!("{:1$.2$}", value, width, precision));
            swap_sign_in_front_of_number(target, sign, write_starting_index);
        }
        if should_add_dot_after_number {
            target.push(decimal_point());
        }
    }
}

pub fn fmt_write_scientific_float(
    target: &mut String,
    value: f64,
    lowercase_version: bool,
    args: &FormatArgs,
) {
    let sign = sign_str(value.is_sign_negative(), args);
    if write_inf_or_nan(target, value, lowercase_version, sign) {
        return;
    }

    let value = value.abs();

    // Special-case zero: log10(0) is -inf
    let exponent = if value == 0.0 {
        0.0
    } else {
        value.log10().trunc()
    };
    let mut additional_exponent_length = 0;
    // if the exponent is not negative, we need to add a '+' sign to the exponent part
    if !exponent.is_sign_negative() {
        additional_exponent_length += 1;
    }
    // if the exponent value is only one digit, we need to pad it with a zero
    if exponent.abs() < 10.0 {
        additional_exponent_length += 1;
    }

    let value = value.abs();
    let precision = args.precision.unwrap_or(6);
    let write_starting_index = target.len();
    let should_add_dot_after_number = precision == 0 && args.alternative_form;
    let width = args.width.saturating_sub(
        sign.len() + should_add_dot_after_number as usize + additional_exponent_length,
    );

    base_scientific_float_format(args, target, sign, value, precision, width);

    let (exponent_buffer, exponent_buffer_length) = gather_exponent(target);
    write_exponent(
        target,
        &exponent_buffer,
        exponent_buffer_length,
        lowercase_version,
        should_add_dot_after_number,
    );

    if args.left_justified {
        let number_length = target.len() - write_starting_index;
        pad_target(target, args.width.saturating_sub(number_length), b' ');
    }
}

pub fn fmt_write_float_general(
    target: &mut String,
    value: f64,
    lowercase_version: bool,
    args: &FormatArgs,
) {
    let sign = sign_str(value.is_sign_negative(), args);
    if write_inf_or_nan(target, value, lowercase_version, sign) {
        return;
    }

    // C's `%g` (C17 7.21.6.1): with P the precision (6 when omitted, 1 when 0) and X the
    // exponent `%e` would print with P significant digits, the number is written as `%f`
    // with precision P-1-X when P > X >= -4, and as `%e` with precision P-1 otherwise.
    // Without `#`, the zeros that end a fraction go, and a point with nothing after it.
    // The width is applied last, to what is left.
    //
    // This replaced a version that took X as log10's truncation rather than the exponent
    // printed, stripped zeros from numbers with no fraction, and padded before stripping:
    // `print 100000.4` printed `1` and `printf "%-12g", 1e-7` printed `1      e-07`
    // (`REVIEW_REPORT.md` TXT-01).
    let significant_digits = args.precision.unwrap_or(6).max(1);
    let abs_value = value.abs();
    let scientific = format!("{:.*e}", significant_digits - 1, abs_value);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let digits = i64::try_from(significant_digits).unwrap_or(i64::MAX);

    let body = if exponent < -4 || exponent >= digits {
        let mut mantissa = mantissa.to_owned();
        finish_general_fraction(&mut mantissa, args.alternative_form);
        format!(
            "{mantissa}{}{}{:02}",
            if lowercase_version { 'e' } else { 'E' },
            if exponent < 0 { '-' } else { '+' },
            exponent.unsigned_abs()
        )
    } else {
        let decimals = usize::try_from(digits - 1 - exponent).unwrap_or(0);
        let mut fixed = format!("{abs_value:.decimals$}");
        finish_general_fraction(&mut fixed, args.alternative_form);
        fixed
    };

    let padding = args.width.saturating_sub(sign.len() + body.len());
    if args.left_justified {
        target.push_str(sign);
        target.push_str(&body);
        pad_target(target, padding, b' ');
    } else if args.zero_padded {
        target.push_str(sign);
        pad_target(target, padding, b'0');
        target.push_str(&body);
    } else {
        pad_target(target, padding, b' ');
        target.push_str(sign);
        target.push_str(&body);
    }
}

/// The end of a `%g` number: without `#`, the zeros that end its fraction and a point left
/// with nothing after it are dropped; with `#`, there is always a point.
fn finish_general_fraction(number: &mut String, alternative_form: bool) {
    if alternative_form {
        if !number.contains('.') {
            number.push('.');
        }
    } else if number.contains('.') {
        let kept = number.trim_end_matches('0').trim_end_matches('.').len();
        number.truncate(kept);
    }
}

/// An infinite or NaN number as gawk writes it: always with its sign. On a 64-bit
/// machine NaN from `log(-1)` has its sign bit set, so it is `-nan`.
pub fn special_float_text(value: f64) -> &'static str {
    match (value.is_nan(), value.is_sign_negative()) {
        (true, false) => "+nan",
        (true, true) => "-nan",
        (false, false) => "+inf",
        (false, true) => "-inf",
    }
}

/// An infinite or NaN number under any numeric conversion, as gawk writes it: its text
/// padded with spaces to the width, on the right with `-`; `0`, `+`, a space and the
/// precision do not apply. An upper-case conversion (`%X`, `%E`, …) writes `+INF`.
/// `%d` wrote 9223372036854775807 and `%x` 7fffffffffffffff.
pub fn fmt_write_special_float(
    target: &mut String,
    value: f64,
    upper_case: bool,
    args: &FormatArgs,
) {
    let text = special_float_text(value);
    let padding = args.width.saturating_sub(text.len());
    if !args.left_justified {
        pad_target(target, padding, b' ');
    }
    if upper_case {
        target.push_str(&text.to_ascii_uppercase());
    } else {
        target.push_str(text);
    }
    if args.left_justified {
        pad_target(target, padding, b' ');
    }
}

pub fn fmt_write_string(target: &mut String, value: &str, args: &FormatArgs) {
    let precision = args.precision.unwrap_or(usize::MAX);
    // Width and precision count characters, as `length` and `substr` do and as gawk does
    // in a UTF-8 locale: `%3s` of "é" pads it with two spaces, `%.1s` of "éa" is "é".
    let mut shown_chars = 0;
    let mut shown_len = value.len();
    for (index, _) in value.char_indices() {
        if shown_chars == precision {
            shown_len = index;
            break;
        }
        shown_chars += 1;
    }
    let shown = value.get(..shown_len).unwrap_or_default();
    let padding = args.width.saturating_sub(shown_chars);
    if args.left_justified {
        target.push_str(shown);
        pad_target(target, padding, b' ');
    } else {
        pad_target(target, padding, b' ');
        target.push_str(shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_conversion_specifier_args() {
        let mut iter = "-+ #0123.456d".chars();
        let (specifier, args) = parse_conversion_specifier_args(&mut iter).unwrap();
        assert_eq!(specifier, 'd');
        assert!(args.left_justified);
        assert!(args.signed);
        assert!(args.prefix_space);
        assert!(args.alternative_form);
        assert!(args.zero_padded);
        assert_eq!(args.width, 123);
        assert_eq!(args.precision, Some(456));
    }

    // As gawk reads a specifier: size modifiers and other letters that are no conversion
    // passed over, flags after them read, and a character that ends the specifier
    // returned as it is.
    #[test]
    fn test_parse_conversion_specifier_args_as_gawk_does() {
        for (format, specifier, width) in [
            ("5hd", 'd', 5),
            ("ld", 'd', 0),
            ("Lf", 'f', 0),
            ("lld", 'l', 0),
            ("z %", '%', 0),
            ("5z|", '|', 5),
        ] {
            let mut iter = format.chars();
            let (parsed, args) = parse_conversion_specifier_args(&mut iter).unwrap();
            assert_eq!((parsed, args.width), (specifier, width), "{format}");
        }
        assert!(parse_conversion_specifier_args(&mut "5.".chars()).is_err());
        assert!(parse_conversion_specifier_args(&mut "q".chars()).is_err());
    }

    #[test]
    fn test_write_unsigned_decimal() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs::default(),
        );
        assert_eq!(target, "123");
    }

    #[test]
    fn test_write_unsigned_decimal_with_extra_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "00123");
    }

    #[test]
    fn test_write_unsigned_decimal_with_width() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "  123");
    }

    #[test]
    fn test_write_unsigned_decimal_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                width: 5,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "00123");
    }

    #[test]
    fn test_write_unsigned_decimal_left_justified() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                left_justified: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "123  ");
    }

    #[test]
    fn test_write_unsigned_decimal_left_justified_zero_padded() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                left_justified: true,
                zero_padded: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "123  ");
    }

    #[test]
    fn test_write_unsigned_zero_with_default_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            0,
            IntegerFormat::Decimal,
            &FormatArgs::default(),
        );
        assert_eq!(target, "0");
    }

    #[test]
    fn test_write_unsigned_zero_with_zero_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            0,
            IntegerFormat::Decimal,
            &FormatArgs {
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "");
    }

    #[test]
    fn test_write_unsigned_with_precision_ignores_zero_padding() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Decimal,
            &FormatArgs {
                precision: Some(5),
                width: 10,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "     00123");
    }

    #[test]
    fn test_write_unsigned_octal() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs::default(),
        );
        assert_eq!(target, "173");
    }

    #[test]
    fn test_write_unsigned_octal_alternative_form() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0173");
    }

    #[test]
    fn test_write_unsigned_octal_with_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "00173");
    }

    #[test]
    fn test_write_unsigned_octal_alternative_form_with_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                precision: Some(5),
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "00173");
    }

    #[test]
    fn test_write_unsigned_octal_with_width() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "  173");
    }

    #[test]
    fn test_write_unsigned_octal_alternative_form_with_width() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                width: 5,
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 0173");
    }

    #[test]
    fn test_write_unsigned_octal_left_justified() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                left_justified: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "173  ");
    }

    #[test]
    fn test_write_unsigned_octal_left_justified_zero_padded() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::Octal,
            &FormatArgs {
                left_justified: true,
                zero_padded: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "173  ");
    }

    #[test]
    fn test_write_unsigned_hex_lower() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs::default(),
        );
        assert_eq!(target, "7b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_alternative_form() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x7b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_with_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "0007b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_alternative_form_with_precision() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                precision: Some(5),
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x0007b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_with_width() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "   7b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_alternative_form_with_width() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                width: 5,
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 0x7b");
    }

    #[test]
    fn test_write_unsigned_hex_lower_left_justified() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                left_justified: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "7b   ");
    }

    #[test]
    fn test_write_unsigned_hex_lower_alternative_form_left_justified() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexLower,
            &FormatArgs {
                left_justified: true,
                alternative_form: true,
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x7b ");
    }

    #[test]
    fn test_write_unsigned_hex_upper() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexUpper,
            &FormatArgs::default(),
        );
        assert_eq!(target, "7B");
    }

    #[test]
    fn test_write_unsigned_hex_upper_alternative_form() {
        let mut target = String::new();
        fmt_write_unsigned(
            &mut target,
            123,
            IntegerFormat::HexUpper,
            &FormatArgs {
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0X7B");
    }

    #[test]
    fn test_write_signed_positive() {
        let mut target = String::new();
        fmt_write_signed(&mut target, 123, &FormatArgs::default());
        assert_eq!(target, "123");
    }

    #[test]
    fn test_write_signed_positive_signed() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+123");
    }

    #[test]
    fn test_write_signed_positive_prefix_space() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 123");
    }

    #[test]
    fn test_write_signed_negative() {
        let mut target = String::new();
        fmt_write_signed(&mut target, -123, &FormatArgs::default());
        assert_eq!(target, "-123");
    }

    #[test]
    fn test_write_signed_negative_signed() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            -123,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "-123");
    }

    #[test]
    fn test_write_signed_negative_prefix_space() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            -123,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "-123");
    }

    #[test]
    fn test_write_positive_signed_with_precision() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "00123");
    }

    #[test]
    fn test_write_negative_signed_with_precision() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            -123,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "-00123");
    }

    #[test]
    fn test_write_positive_signed_with_width() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, "  123");
    }

    #[test]
    fn test_write_negative_signed_with_width() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            -123,
            &FormatArgs {
                width: 5,
                ..Default::default()
            },
        );
        assert_eq!(target, " -123");
    }

    #[test]
    fn test_write_positive_signed_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                width: 5,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "00123");
    }

    #[test]
    fn test_write_positive_signed_with_width_with_sign_zero_padded() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                width: 5,
                zero_padded: true,
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+0123");
    }

    #[test]
    fn test_write_positive_signed_with_width_with_space_zero_padded() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            123,
            &FormatArgs {
                width: 5,
                zero_padded: true,
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 0123");
    }

    #[test]
    fn test_write_negative_signed_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_signed(
            &mut target,
            -123,
            &FormatArgs {
                width: 5,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "-0123");
    }

    #[test]
    fn test_write_string() {
        let mut target = String::new();
        fmt_write_string(&mut target, "hello", &FormatArgs::default());
        assert_eq!(target, "hello");
    }

    #[test]
    fn test_write_string_with_precision_less_than_length() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "hel");
    }

    #[test]
    fn test_write_string_with_precision_greater_than_length() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                precision: Some(10),
                ..Default::default()
            },
        );
        assert_eq!(target, "hello");
    }

    #[test]
    fn test_write_string_with_width() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                width: 10,
                ..Default::default()
            },
        );
        assert_eq!(target, "     hello");
    }

    #[test]
    fn test_write_string_left_justified() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                left_justified: true,
                width: 10,
                ..Default::default()
            },
        );
        assert_eq!(target, "hello     ");
    }

    #[test]
    fn test_write_string_left_justified_with_precision() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                left_justified: true,
                width: 10,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "hel       ");
    }

    #[test]
    fn test_write_string_with_width_with_precision() {
        let mut target = String::new();
        fmt_write_string(
            &mut target,
            "hello",
            &FormatArgs {
                width: 10,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "       hel");
    }

    #[test]
    fn test_write_float_hex_lower() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, 123.456, true, &FormatArgs::default());
        assert_eq!(target, "0x1.edd2f1a9fbe77p+6");
    }

    #[test]
    fn test_write_float_hex_lower_integer_number() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, 2.0, true, &FormatArgs::default());
        assert_eq!(target, "0x1p+1");
    }

    #[test]
    fn test_write_float_hex_lower_alternative_form() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            2.0,
            true,
            &FormatArgs {
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.p+1");
    }

    #[test]
    fn test_write_float_hex_lower_with_lower_precision() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                precision: Some(5),
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.edd2fp+6");
    }

    #[test]
    fn test_write_float_hex_lower_with_higher_precision() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.5,
            true,
            &FormatArgs {
                precision: Some(15),
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.ee0000000000000p+6");
    }

    #[test]
    fn test_write_float_hex_lower_with_width() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 22,
                ..Default::default()
            },
        );
        assert_eq!(target, "  0x1.edd2f1a9fbe77p+6");
    }

    #[test]
    fn test_write_float_hex_lower_left_justified() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                left_justified: true,
                width: 22,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.edd2f1a9fbe77p+6  ");
    }

    #[test]
    fn test_write_float_hex_lower_left_justified_zero_padded() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                left_justified: true,
                zero_padded: true,
                width: 22,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.edd2f1a9fbe77p+6  ");
    }

    #[test]
    fn test_write_float_hex_lower_left_justified_space_padded() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                left_justified: true,
                zero_padded: true,
                width: 22,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x1.edd2f1a9fbe77p+6  ");
    }

    #[test]
    fn test_write_float_hex_lower_zero_padded() {
        let mut target = String::new();
        fmt_write_hex_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                zero_padded: true,
                width: 22,
                ..Default::default()
            },
        );
        assert_eq!(target, "0x001.edd2f1a9fbe77p+6");
    }

    #[test]
    fn test_write_float_hex_lower_inf() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, f64::INFINITY, true, &FormatArgs::default());
        assert_eq!(target, "inf");

        target.clear();
        fmt_write_hex_float(&mut target, f64::NEG_INFINITY, true, &FormatArgs::default());
        assert_eq!(target, "-inf");

        target.clear();
        fmt_write_hex_float(
            &mut target,
            f64::INFINITY,
            true,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+inf");

        target.clear();
        fmt_write_hex_float(
            &mut target,
            f64::INFINITY,
            true,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " inf");
    }

    #[test]
    fn test_write_float_hex_lower_nan() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, f64::NAN, true, &FormatArgs::default());
        assert_eq!(target, "nan");

        target.clear();
        fmt_write_hex_float(&mut target, -f64::NAN, true, &FormatArgs::default());
        assert_eq!(target, "-nan");

        target.clear();
        fmt_write_hex_float(
            &mut target,
            f64::NAN,
            true,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+nan");

        target.clear();
        fmt_write_hex_float(
            &mut target,
            f64::NAN,
            true,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " nan");
    }

    #[test]
    fn test_write_float_hex_lower_subnormal() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, 5e-324, true, &FormatArgs::default());
        assert_eq!(target, "0x0.0000000000001p-1022");
    }

    #[test]
    fn test_write_hex_upper_float() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, 123.456, false, &FormatArgs::default());
        assert_eq!(target, "0X1.EDD2F1A9FBE77P+6");
    }

    #[test]
    fn test_write_float_hex_upper_inf() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, f64::INFINITY, false, &FormatArgs::default());
        assert_eq!(target, "INF");
    }

    #[test]
    fn test_write_float_hex_upper_nan() {
        let mut target = String::new();
        fmt_write_hex_float(&mut target, f64::NAN, false, &FormatArgs::default());
        assert_eq!(target, "NAN");
    }

    #[test]
    fn test_write_decimal_float() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, 123.456, true, &FormatArgs::default());
        assert_eq!(target, "123.456000");
    }

    #[test]
    fn test_write_decimal_float_integer_value() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, 123.0, true, &FormatArgs::default());
        assert_eq!(target, "123.000000");
    }

    #[test]
    fn test_write_decimal_float_negative_value() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, -123.456, true, &FormatArgs::default());
        assert_eq!(target, "-123.456000");
    }

    #[test]
    fn test_write_decimal_float_with_sign() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+123.456000");
    }

    #[test]
    fn test_write_decimal_float_with_prefix_space() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 123.456000");
    }

    #[test]
    fn test_write_decimal_float_zero_precision() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "123");
    }

    #[test]
    fn test_write_decimal_float_with_limited_precision() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                precision: Some(2),
                ..Default::default()
            },
        );
        assert_eq!(target, "123.46");
    }

    #[test]
    fn test_write_decimal_float_with_width() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "     123.456000");
    }

    #[test]
    fn test_write_negative_decimal_float_with_width() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "    -123.456000");
    }

    #[test]
    fn test_write_negative_decimal_float_with_width_into_non_empty_string() {
        let mut target = "hello".to_string();
        fmt_write_decimal_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "hello    -123.456000");
    }

    #[test]
    fn test_write_decimal_float_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "00000123.456000");
    }

    #[test]
    fn test_write_negative_decimal_float_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "-0000123.456000");
    }

    #[test]
    fn test_write_decimal_float_with_width_with_precision() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "        123.456");
    }

    #[test]
    fn test_write_decimal_float_with_width_left_justified() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                left_justified: true,
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "123.456000     ");
    }

    #[test]
    fn test_write_decimal_float_alternate_form() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                alternative_form: true,
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "123.");
    }

    #[test]
    fn test_write_decimal_float_alternate_form_with_width() {
        let mut target = String::new();
        fmt_write_decimal_float(
            &mut target,
            123.0,
            true,
            &FormatArgs {
                alternative_form: true,
                width: 5,
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, " 123.");
    }

    #[test]
    fn test_write_decimal_float_lower_inf() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, f64::INFINITY, true, &FormatArgs::default());
        assert_eq!(target, "inf");
    }

    #[test]
    fn test_write_decimal_float_lower_nan() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, f64::NAN, true, &FormatArgs::default());
        assert_eq!(target, "nan");
    }

    #[test]
    fn test_write_decimal_float_upper_inf() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, f64::INFINITY, false, &FormatArgs::default());
        assert_eq!(target, "INF");
    }

    #[test]
    fn test_write_decimal_float_upper_nan() {
        let mut target = String::new();
        fmt_write_decimal_float(&mut target, f64::NAN, false, &FormatArgs::default());
        assert_eq!(target, "NAN");
    }

    #[test]
    fn test_write_scientific_float() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 123.456, true, &FormatArgs::default());
        assert_eq!(target, "1.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_less_than_one() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 0.789, true, &FormatArgs::default());
        assert_eq!(target, "7.890000e-01");
    }

    #[test]
    fn test_write_scientific_float_two_digit_exponent() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 123e20, true, &FormatArgs::default());
        assert_eq!(target, "1.230000e+22");
    }

    #[test]
    fn test_write_scientific_float_three_digit_exponent() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 123e125, true, &FormatArgs::default());
        assert_eq!(target, "1.230000e+127");
    }

    #[test]
    fn test_write_scientific_float_integer_value() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 123.0, true, &FormatArgs::default());
        assert_eq!(target, "1.230000e+02");
    }

    #[test]
    fn test_write_scientific_float_zero_value() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, 0.0, true, &FormatArgs::default());
        assert_eq!(target, "0.000000e+00");
    }

    #[test]
    fn test_write_scientific_float_negative_value() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, -123.456, true, &FormatArgs::default());
        assert_eq!(target, "-1.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_with_sign() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+1.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_with_prefix_space() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                prefix_space: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " 1.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_zero_precision() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "1e+02");
    }

    #[test]
    fn test_write_scientific_float_with_limited_precision() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                precision: Some(2),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.23e+02");
    }

    #[test]
    fn test_write_scientific_float_with_width() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "   1.234560e+02");
    }

    #[test]
    fn test_write_negative_scientific_float_with_width() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "  -1.234560e+02");
    }

    #[test]
    fn test_write_negative_scientific_float_with_width_into_non_empty_string() {
        let mut target = "value: ".to_string();
        fmt_write_scientific_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "value:   -1.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0001.234560e+02");
    }

    #[test]
    fn test_write_negative_scientific_float_with_width_zero_padded() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            -123.456,
            true,
            &FormatArgs {
                width: 15,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "-001.234560e+02");
    }

    #[test]
    fn test_write_scientific_float_with_width_with_precision() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 15,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "      1.235e+02");
    }

    #[test]
    fn test_write_scientific_float_with_width_left_justified() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                left_justified: true,
                width: 15,
                ..Default::default()
            },
        );
        assert_eq!(target, "1.234560e+02   ");
    }

    #[test]
    fn test_write_scientific_float_alternate_form() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                alternative_form: true,
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.e+02");
    }

    #[test]
    fn test_write_scientific_float_alternate_form_with_width() {
        let mut target = String::new();
        fmt_write_scientific_float(
            &mut target,
            123.0,
            true,
            &FormatArgs {
                alternative_form: true,
                width: 5,
                precision: Some(0),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.e+02");
    }

    #[test]
    fn test_write_scientific_float_lower_inf() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, f64::INFINITY, true, &FormatArgs::default());
        assert_eq!(target, "inf");
    }

    #[test]
    fn test_write_scientific_float_lower_nan() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, f64::NAN, true, &FormatArgs::default());
        assert_eq!(target, "nan");
    }

    #[test]
    fn test_write_scientific_float_upper_inf() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, f64::INFINITY, false, &FormatArgs::default());
        assert_eq!(target, "INF");
    }

    #[test]
    fn test_write_scientific_float_upper_nan() {
        let mut target = String::new();
        fmt_write_scientific_float(&mut target, f64::NAN, false, &FormatArgs::default());
        assert_eq!(target, "NAN");
    }

    #[test]
    fn test_write_float_general_as_decimal() {
        let mut target = String::new();
        fmt_write_float_general(&mut target, 123.456, true, &FormatArgs::default());
        assert_eq!(target, "123.456");
    }

    #[test]
    fn test_write_float_general_as_scientific_small() {
        let mut target = String::new();
        fmt_write_float_general(&mut target, 0.00001, true, &FormatArgs::default());
        assert_eq!(target, "1e-05");
    }

    #[test]
    fn test_write_float_general_as_decimal_left_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                ..Default::default()
            },
        );
        assert_eq!(target, "   123.456");
    }

    #[test]
    fn test_write_float_general_as_decimal_left_zero_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "000123.456");
    }

    #[test]
    fn test_write_float_general_as_decimal_left_space_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "       123");
    }

    #[test]
    fn test_write_float_general_as_decimal_left_zero_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "0000000123");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_left_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "  +123.456");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_left_zero_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                zero_padded: true,
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+00123.456");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_left_space_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                signed: true,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "      +123");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_left_zero_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                signed: true,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+000000123");
    }

    #[test]
    fn test_write_float_general_as_scientific_left_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "  1.23e+05");
    }

    #[test]
    fn test_write_signed_float_general_as_scientific_left_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                signed: true,
                ..Default::default()
            },
        );
        assert_eq!(target, " +1.23e+05");
    }

    #[test]
    fn test_write_float_general_as_scientific_left_zero_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "001.23e+05");
    }

    #[test]
    fn test_write_signed_float_general_as_scientific_left_zero_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                signed: true,
                zero_padded: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+01.23e+05");
    }

    #[test]
    fn test_write_float_general_as_decimal_right_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "123.456   ");
    }

    #[test]
    fn test_write_float_general_as_decimal_right_space_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "123       ");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_right_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                signed: true,
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+123.456  ");
    }

    #[test]
    fn test_write_signed_float_general_as_decimal_right_space_padded_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.456,
            true,
            &FormatArgs {
                width: 10,
                signed: true,
                precision: Some(3),
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+123      ");
    }

    #[test]
    fn test_write_float_general_as_scientific_right_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "1.23e+05  ");
    }

    #[test]
    fn test_write_signed_float_general_as_scientific_right_space_padded() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                width: 10,
                precision: Some(3),
                signed: true,
                left_justified: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "+1.23e+05 ");
    }

    #[test]
    fn test_write_float_general_as_scientific_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123456.0,
            true,
            &FormatArgs {
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.23e+05");
    }

    #[test]
    fn test_write_float_general_as_decimal_with_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            123.0,
            true,
            &FormatArgs {
                precision: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(target, "123");
    }

    #[test]
    fn test_write_float_general_as_scientific_alternative_form() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            1000000.0,
            true,
            &FormatArgs {
                alternative_form: true,
                ..Default::default()
            },
        );
        assert_eq!(target, "1.00000e+06");
    }

    #[test]
    fn test_write_float_general_as_scientific_alternative_form_with_one_precision() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            1000000.0,
            true,
            &FormatArgs {
                alternative_form: true,
                precision: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.e+06");
    }

    #[test]
    fn test_write_float_general_as_decimal_alternative_form() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            1.234,
            true,
            &FormatArgs {
                alternative_form: true,
                precision: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(target, "1.");
    }

    #[test]
    fn test_write_float_general_as_decimal_without_integer_digits() {
        let mut target = String::new();
        fmt_write_float_general(
            &mut target,
            0.123456789,
            true,
            &FormatArgs {
                precision: Some(6),
                ..Default::default()
            },
        );
        assert_eq!(target, "0.123457");
    }
}
