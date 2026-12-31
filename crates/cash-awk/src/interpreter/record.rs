//
// Copyright (c) 2024-2026 Hemi Labs, Inc.
//
// This file is part of the posixutils-rs project covered under
// the MIT License.  For the full license text, please see the LICENSE
// file in the root directory of this project.
// SPDX-License-Identifier: MIT
//

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::string::AwkString;
use super::value::{AwkRefType, AwkValue, AwkValueRef};
use super::{GlobalEnv, maybe_numeric_string};
use crate::regex::{ContentPattern, Regex};

pub(crate) enum FieldSeparator {
    Default,
    Char(u8),
    Ere(Rc<Regex>),
    Null,
    /// No separator: gawk's FPAT, what each field is
    Content(ContentPattern),
    /// No separator: gawk's FIELDWIDTHS, where each field is
    Widths(Vec<FieldWidth>),
}

/// A field of gawk's FIELDWIDTHS, in characters.
pub(crate) struct FieldWidth {
    /// How many characters before it are no field's.
    skip: usize,
    width: usize,
}

/// The fields `text`, a value of FIELDWIDTHS, describes: widths with blanks between them,
/// each with what to skip before it, `2:5`, and `*` for what is left as the last.
pub(crate) fn parse_field_widths(text: &str) -> Result<Vec<FieldWidth>, String> {
    let blank = [' ', '\t'];
    let mut widths = Vec::new();
    let mut rest = text.trim_start_matches(blank);
    while !rest.is_empty() {
        // gawk names the field, and what is left from the number it cannot take.
        let invalid = |near: &str| {
            format!(
                "invalid FIELDWIDTHS value, for field {}, near `{near}'",
                widths.len() + 1
            )
        };
        let number = |text: &str| -> Option<(usize, usize)> {
            let digits = text.strip_prefix('+').unwrap_or(text);
            let count = digits.bytes().take_while(u8::is_ascii_digit).count();
            let value: u32 = digits.get(..count)?.parse().ok()?;
            let length = text.len() - digits.len() + count;
            (value > 0).then_some((usize::try_from(value).ok()?, length))
        };
        let mut skip = 0;
        if let Some((value, length)) = number(rest)
            && let Some(after) = rest.get(length..).and_then(|rest| rest.strip_prefix(':'))
        {
            skip = value;
            rest = after;
        }
        if let Some(after) = rest.strip_prefix('*') {
            if !after.trim_start_matches(blank).is_empty() {
                return Err("`*' must be the last designator in FIELDWIDTHS".to_string());
            }
            widths.push(FieldWidth {
                skip,
                width: usize::MAX,
            });
            break;
        }
        let (width, length) = number(rest).ok_or_else(|| invalid(rest))?;
        let after = rest.get(length..).unwrap_or_default();
        if !after.is_empty() && !after.starts_with(blank) {
            return Err(invalid(rest));
        }
        widths.push(FieldWidth { skip, width });
        rest = after.trim_start_matches(blank);
    }
    Ok(widths)
}

/// `text` cut after its first `count` characters, or at its end.
fn split_at_char(text: &str, count: usize) -> (&str, &str) {
    let at = text
        .char_indices()
        .nth(count)
        .map_or(text.len(), |(at, _)| at);
    text.split_at(at)
}

/// Escape a character for use in an ERE pattern.
pub(crate) fn ere_escape_char(c: char) -> String {
    if "\\^$.|?*+()[]{}".contains(c) {
        format!("\\{}", c)
    } else {
        c.to_string()
    }
}

/// Build the stored value for field `index` from its text: a possibly numeric string.
/// POSIX 85511 gives a field created from `$0`/FS that "does not contain any
/// characters" the uninitialized value, which compares numerically equal to 0; gawk and
/// BWK awk give it the null string, which compares as one (`$2 == 0` of `a::b` is false),
/// and gawk's nfldstr test holds a field past NF to the same. It was uninitialized.
fn make_field(value: AwkString, index: u32) -> AwkValue {
    AwkValue::field_ref(value, index)
}

/// Splits a record into fields and calls the provided closure for each field.
/// If the record is a numeric string, fields will be numeric strings if appropriate.
pub(crate) fn split_record<S: FnMut(usize, AwkString) -> Result<(), String>>(
    record: AwkString,
    field_separator: &FieldSeparator,
    mut store_result: S,
) -> Result<(), String> {
    let string = |s: &str| -> AwkString { maybe_numeric_string(s) };
    match field_separator {
        // POSIX: default fields are separated by runs of <blank> (space, tab)
        // and <newline>. A CR is data, not a separator, so when CR is ordinary
        // data (CASH_EOL=lf, or a program that mentions CR) the last field of
        // a CRLF record keeps its CR, exactly like awk on Linux.
        FieldSeparator::Default => record
            .split([' ', '\t', '\n'])
            .filter(|s| !s.is_empty())
            .enumerate()
            .try_for_each(|(i, s)| store_result(i, string(s))),
        FieldSeparator::Char(c) => record
            .split(*c as char)
            .enumerate()
            .try_for_each(|(i, s)| store_result(i, string(s))),
        FieldSeparator::Ere(re) => {
            // The regex engine reports matches at character boundaries, so `get`
            // finds each field.
            let mut split_start = 0;
            let mut index = 0;
            // An empty match separates nothing, as in gawk: `split("abc", p, /x*/)` is 1.
            for separator_range in re
                .match_locations(&record)
                .filter(|found| found.end > found.start)
            {
                store_result(
                    index,
                    string(
                        record
                            .get(split_start..separator_range.start)
                            .unwrap_or_default(),
                    ),
                )?;
                split_start = separator_range.end;
                index += 1;
            }
            store_result(index, string(record.get(split_start..).unwrap_or_default()))
        }
        FieldSeparator::Null => record.chars().enumerate().try_for_each(|(i, c)| {
            let mut s = String::new();
            s.push(c);
            store_result(i, string(&s))
        }),
        FieldSeparator::Content(pattern) => {
            split_by_content(&record, pattern, &mut |i, s| store_result(i, string(s)))
        }
        FieldSeparator::Widths(widths) => {
            split_by_widths(&record, widths, &mut |i, s| store_result(i, string(s)))
        }
    }
}

/// What is given each field, with its number from 0.
type StoreField<'a> = &'a mut dyn FnMut(usize, &str) -> Result<(), String>;

// These two stand apart, so that splitting by FS stays the small loop it is.

/// Splits `record` by gawk's FPAT.
#[inline(never)]
fn split_by_content(
    record: &str,
    pattern: &ContentPattern,
    store: StoreField<'_>,
) -> Result<(), String> {
    pattern.fields(record, store)
}

/// Splits `record` by gawk's FIELDWIDTHS.
#[inline(never)]
fn split_by_widths(
    record: &str,
    widths: &[FieldWidth],
    store: StoreField<'_>,
) -> Result<(), String> {
    let mut rest = record;
    for (i, field) in widths.iter().enumerate() {
        // A record that ends before a field has not got it; one that ends in what is
        // skipped before it has it empty, as in gawk.
        if rest.is_empty() {
            break;
        }
        let (_, after) = split_at_char(rest, field.skip);
        let (text, after) = split_at_char(after, field.width);
        store(i, text)?;
        rest = after;
    }
    Ok(())
}

/// The separators `split_record` found between the fields of `record`, by gawk's index
/// for `split`'s fourth argument: `i` is the one after field `i`. With the default field
/// separator, white space before the first field is index 0 and after the last field the
/// field count, each only when there is some.
pub(crate) fn field_separators(
    record: &str,
    field_separator: &FieldSeparator,
) -> Vec<(usize, String)> {
    let mut separators = Vec::new();
    match field_separator {
        FieldSeparator::Default => {
            let blank = |c: char| matches!(c, ' ' | '\t' | '\n');
            let mut index = 0;
            let mut rest = record;
            while !rest.is_empty() {
                let field_start = rest.find(|c: char| !blank(c)).unwrap_or(rest.len());
                let (space, after) = rest.split_at(field_start);
                if !space.is_empty() {
                    separators.push((index, space.to_string()));
                }
                let field_end = after.find(blank).unwrap_or(after.len());
                if field_end > 0 {
                    index += 1;
                }
                rest = after.get(field_end..).unwrap_or_default();
            }
        }
        FieldSeparator::Char(c) => {
            let count = record.split(*c as char).count();
            separators.extend((1..count).map(|index| (index, (*c as char).to_string())));
        }
        FieldSeparator::Ere(re) => {
            let found = re.match_locations(record).filter(|m| m.end > m.start);
            separators.extend(found.enumerate().map(|(index, m)| {
                (
                    index + 1,
                    record.get(m.start..m.end).unwrap_or_default().to_string(),
                )
            }));
        }
        FieldSeparator::Null => {
            let count = record.chars().count();
            separators.extend((1..count).map(|index| (index, String::new())));
        }
        // `split` goes by FS or by a separator of its own, never by these.
        FieldSeparator::Content(_) | FieldSeparator::Widths(_) => {}
    }
    separators
}

impl TryFrom<AwkString> for FieldSeparator {
    type Error = String;

    fn try_from(value: AwkString) -> Result<Self, Self::Error> {
        if value.is_empty() {
            // POSIX leaves a null FS "unspecified"; like gawk we split the
            // record into individual characters (one field per character).
            Ok(FieldSeparator::Null)
        } else if value.as_str() == " " {
            Ok(FieldSeparator::Default)
        } else if let &[byte] = value.as_bytes() {
            Ok(FieldSeparator::Char(byte))
        } else {
            let ere = Regex::dynamic(value.as_str())?;
            Ok(FieldSeparator::Ere(Rc::from(ere)))
        }
    }
}

pub(crate) enum FieldsState {
    RecordChanged,
    FieldChanged { changed_field: usize },
    NfChanged,
    Ok,
}

pub(crate) struct Record {
    pub(crate) record: RefCell<String>,
    /// Field storage, grown on demand. Each field lives in its own `Box`, so a
    /// raw pointer obtained from a cell stays valid even when the outer `Vec` is
    /// reallocated by a later growth — the operand stack holds such pointers
    /// across opcodes. Index 0 is `$0`; index `i` is `$i`. (The boxing is load
    /// bearing for pointer stability, so `clippy::vec_box` does not apply.)
    #[expect(clippy::vec_box)]
    fields: RefCell<Vec<Box<AwkValueRef>>>,
    pub(crate) last_field: RefCell<usize>,
    /// Whether `$0` was ever given a value: in BEGIN it may not have been.
    is_set: Cell<bool>,
}

impl Record {
    /// Ceiling on the field index. Each field up to the highest is a box of its own, so
    /// `$1e9 = x` would take all memory first; gawk has no ceiling and does just that. It
    /// was 65,535, a `u16`, and a long paragraph split into more words stopped the
    /// program with "too many fields".
    pub(crate) const MAX_FIELDS: usize = 1 << 24;

    fn new_field_cell(index: usize) -> Box<AwkValueRef> {
        Box::new(AwkValueRef::new(AwkValue::field_ref("", index as u32)))
    }

    /// Split `record` into `fields` (in place, reusing existing boxes), so the
    /// record has its numbered fields plus `$0`, assigning each from the split
    /// values. Surplus fields from a previous longer record are cleared to the
    /// uninitialized value via [`Self::clear_fields_above`]; the boxed storage
    /// is retained (high-water mark), not dropped, so any stack-held raw field
    /// pointers remain valid. Returns the new last field index (NF).
    #[expect(clippy::vec_box)] // boxed for pointer stability; see `fields`
    fn fill_fields(
        fields: &mut Vec<Box<AwkValueRef>>,
        record: AwkString,
        field_separator: &FieldSeparator,
        previous_last_field: usize,
    ) -> Result<usize, String> {
        let mut last_field = 0;
        split_record(record, field_separator, |i, s| {
            let field_index = i + 1;
            if field_index > Record::MAX_FIELDS {
                return Err("too many fields".to_string());
            }
            while fields.len() <= field_index {
                let next = fields.len();
                fields.push(Record::new_field_cell(next));
            }
            *fields[field_index].get_mut() = make_field(s, field_index as u32);
            last_field = field_index;
            Ok(())
        })?;
        Self::clear_fields_above(fields, last_field, previous_last_field);
        Ok(last_field)
    }

    /// Reset fields `new_last + 1 ..= previous_last` to the null string (the fields a
    /// now-shorter record no longer has). The boxes are kept, not dropped: a pointer to
    /// one may still be live on the operand stack (e.g. `$9 = ($0 = "a b")`), so
    /// dropping it would dangle that pointer; storage therefore grows to a high-water
    /// mark but never shrinks. Only fields up to `previous_last` are touched, since
    /// everything above it is already null.
    fn clear_fields_above(fields: &mut [Box<AwkValueRef>], new_last: usize, previous_last: usize) {
        let upper = previous_last.min(fields.len().saturating_sub(1));
        for (idx, cell) in fields
            .iter_mut()
            .enumerate()
            .take(upper + 1)
            .skip(new_last + 1)
        {
            *cell.get_mut() = AwkValue::field_ref("", idx as u32);
        }
    }

    /// Pointer to field `index`, growing the backing storage with uninitialized
    /// fields if necessary so the slot exists (used for lvalues like `$n = …`).
    /// The returned pointer is stable across later growth (boxed cell).
    pub(crate) fn field_ref_ptr(&self, index: usize) -> *mut AwkValue {
        let mut fields = self.fields.borrow_mut();
        while fields.len() <= index {
            let next = fields.len();
            fields.push(Self::new_field_cell(next));
        }
        fields[index].get()
    }

    /// A clone of field `index` for reading. A reference to a nonexistent field
    /// (beyond the current record) yields the uninitialized value and does NOT
    /// create the field, per POSIX.
    pub(crate) fn read_field(&self, index: usize) -> AwkValue {
        let fields = self.fields.borrow();
        match fields.get(index) {
            // SAFETY: the `RefCell` borrow keeps the storage in place, and a field is
            // only written between instructions, when no reference to it is read.
            Some(cell) => unsafe { (*cell.get()).clone() },
            // A field past NF is the null string, as gawk and BWK awk have it, not the
            // uninitialized value: `$1 == 0` on an empty line compares strings and is
            // false (gawk's nfldstr test); it was true.
            None => AwkValue::from("").into_ref(AwkRefType::Field(index as u32)),
        }
    }

    pub(crate) fn reset(
        &mut self,
        record: String,
        field_separator: &FieldSeparator,
    ) -> Result<(), String> {
        let record = maybe_numeric_string(record);
        let previous_last_field = *self.last_field.get_mut();
        let fields = self.fields.get_mut();
        let last_field =
            Self::fill_fields(fields, record.clone(), field_separator, previous_last_field)?;
        *fields[0].get_mut() = AwkValue::field_ref(record.clone(), 0);
        *self.record.get_mut() = record.into();
        *self.last_field.get_mut() = last_field;
        self.is_set.set(true);
        Ok(())
    }

    /// # Safety
    /// The caller has to ensure that there are no active references to the fields
    pub(crate) unsafe fn recompute_record(
        &self,
        global_env: &GlobalEnv,
        last_field: usize,
        truncate_fields: bool,
    ) -> Result<(), String> {
        if last_field > Self::MAX_FIELDS {
            return Err("too many fields".to_string());
        }
        self.is_set.set(true);
        let previous_last_field = *self.last_field.borrow();
        let last_field = if truncate_fields {
            // NF was assigned: the record now has exactly `last_field` fields.
            last_field
        } else {
            previous_last_field.max(last_field)
        };
        // Ensure the backing storage spans the (possibly grown) field range, and
        // clear any surplus fields when NF shrank the record.
        {
            let mut fields = self.fields.borrow_mut();
            while fields.len() <= last_field {
                let next = fields.len();
                fields.push(Self::new_field_cell(next));
            }
            if truncate_fields {
                Self::clear_fields_above(fields.as_mut_slice(), last_field, previous_last_field);
            }
        }
        if last_field == 0 {
            let record_str = maybe_numeric_string(String::new());
            // SAFETY: no reference to a field is held (`# Safety`).
            unsafe { *self.fields.borrow()[0].get() = AwkValue::field_ref(record_str.clone(), 0) };
            *self.record.borrow_mut() = record_str.into();
            *self.last_field.borrow_mut() = 0;
            return Ok(());
        }
        let mut new_record = String::new();
        {
            let fields = self.fields.borrow();
            for cell in fields.iter().skip(1).take(last_field - 1) {
                // SAFETY: no reference to a field is held (`# Safety`).
                let field_str = unsafe { &*cell.get() }
                    .clone()
                    .scalar_to_string(&global_env.convfmt)?;
                new_record.push_str(&field_str);
                new_record.push_str(&global_env.ofs);
            }
            // SAFETY: no reference to a field is held (`# Safety`).
            let last_field_str = unsafe { &*fields[last_field].get() }
                .clone()
                .scalar_to_string(&global_env.convfmt)?;
            new_record.push_str(&last_field_str);
        }
        // the spec doesn't specify if a recomputed record should be a numeric string.
        // Most other implementations don't really handle this case. Here we just
        // mark it as a numeric string if appropriate
        let record_str = maybe_numeric_string(new_record);
        // SAFETY: no reference to a field is held (`# Safety`).
        unsafe { *self.fields.borrow()[0].get() = AwkValue::field_ref(record_str.clone(), 0) };
        *self.record.borrow_mut() = record_str.into();
        *self.last_field.borrow_mut() = last_field;
        Ok(())
    }

    /// # Safety
    /// The caller has to ensure that there are no active references to the fields
    /// The record is split with the FS in effect, which in paragraph mode
    /// (RS = "") also separates fields at newlines.
    pub(crate) unsafe fn recompute_fields(&self, global_env: &mut GlobalEnv) -> Result<(), String> {
        let record_str = self.read_field(0).scalar_to_string(&global_env.convfmt)?;
        self.is_set.set(true);
        let previous_last_field = *self.last_field.borrow();
        let mut fields = self.fields.borrow_mut();
        let last_field = Self::fill_fields(
            &mut fields,
            record_str.clone(),
            global_env.effective_fs()?,
            previous_last_field,
        )?;
        *fields[0].get_mut() = AwkValue::field_ref(record_str.clone(), 0);
        drop(fields);
        *self.record.borrow_mut() = record_str.into();
        *self.last_field.borrow_mut() = last_field;
        Ok(())
    }

    pub(crate) fn get_last_field(&self) -> usize {
        *self.last_field.borrow()
    }

    /// The type of field `index`, as gawk's `typeof` names it: one the record does not have
    /// is unassigned, where its value alone is the null string.
    pub(crate) fn field_type(&self, index: usize) -> &'static str {
        let exists = if index == 0 {
            self.is_set.get()
        } else {
            index <= self.get_last_field()
        };
        if exists {
            self.read_field(index).type_name()
        } else {
            "unassigned"
        }
    }

    /// Test-only accessor returning a clone of field `index`.
    #[cfg(test)]
    pub(crate) fn field(&self, index: usize) -> AwkValue {
        self.read_field(index)
    }
}

impl Default for Record {
    fn default() -> Self {
        // Only `$0` is allocated up front; numbered fields grow on demand.
        let fields = vec![Record::new_field_cell(0)];
        Self {
            record: String::new().into(),
            fields: RefCell::new(fields),
            last_field: 0.into(),
            is_set: Cell::new(false),
        }
    }
}

/// The field the number `value` names. A negative one is gawk's error; it was taken for
/// `$0`.
pub(crate) fn record_index(value: f64) -> Result<usize, String> {
    let value = value.trunc();
    if value < 0.0 {
        return Err(format!("attempt to access field {value}"));
    }
    let index = value as usize;
    if index > Record::MAX_FIELDS {
        Err("invalid field index".to_string())
    } else {
        Ok(index)
    }
}
