//
// Copyright (c) 2024-2026 Hemi Labs, Inc.
//
// This file is part of the posixutils-rs project covered under
// the MIT License.  For the full license text, please see the LICENSE
// file in the root directory of this project.
// SPDX-License-Identifier: MIT
//

use std::cell::UnsafeCell;
use std::rc::Rc;

use super::array::Array;
use super::format::special_float_text;
use super::stack::{ARRAY_IN_SCALAR_CONTEXT, SCALAR_IN_ARRAY_CONTEXT};
use super::string::AwkString;
use super::{is_integer, sprintf, strtod};
use crate::program::SpecialVar;
use crate::regex::Regex;

#[cfg_attr(test, derive(Debug))]
#[derive(Clone, PartialEq)]
pub(crate) enum AwkValueVariant {
    Number(f64),
    String(AwkString),
    Array(Array),
    /// A regex as itself: gawk's strongly typed `@/re/`, or the operand of `~` and of a
    /// builtin taking one. A bare `/re/` elsewhere is a number.
    Regex(Rc<Regex>),
    Uninitialized,
    UninitializedScalar,
}

#[cfg_attr(test, derive(Debug))]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AwkRefType {
    None,
    Field(u32),
    SpecialGlobalVar(SpecialVar),
}

#[cfg_attr(test, derive(Debug))]
#[derive(Clone, PartialEq)]
pub(crate) struct AwkValue {
    pub(crate) value: AwkValueVariant,
    pub(crate) ref_type: AwkRefType,
}

pub(crate) type AwkValueRef = UnsafeCell<AwkValue>;

// Reading an array as a number or a truth value cannot happen: the values read so come
// off the stack through `pop_scalar_value` or `ensure_value_is_scalar`, which make an
// array there an error.
impl AwkValue {
    pub(crate) fn scalar_as_f64(&self) -> f64 {
        match &self.value {
            AwkValueVariant::Number(x) => *x,
            AwkValueVariant::String(s) => strtod(s.as_str()),
            // A value not yet used as either scalar or array reads as the empty scalar.
            AwkValueVariant::UninitializedScalar | AwkValueVariant::Uninitialized => 0.0,
            // gawk's: `@/12/ + 1` is 1.
            AwkValueVariant::Regex(_) => 0.0,
            #[expect(
                clippy::panic,
                reason = "callers read only values checked to be scalars"
            )]
            AwkValueVariant::Array(_) => panic!("not a scalar"),
        }
    }

    pub(crate) fn scalar_as_bool(&self) -> bool {
        match &self.value {
            AwkValueVariant::Number(x) => *x != 0.0,
            AwkValueVariant::String(s) => {
                if s.is_numeric {
                    self.scalar_as_f64() != 0.0
                } else {
                    !s.is_empty()
                }
            }
            AwkValueVariant::Regex(ere) => !ere.text().is_empty(),
            AwkValueVariant::UninitializedScalar | AwkValueVariant::Uninitialized => false,
            #[expect(
                clippy::panic,
                reason = "callers read only values checked to be scalars"
            )]
            AwkValueVariant::Array(_) => panic!("not a scalar"),
        }
    }

    pub(crate) fn scalar_to_string(self, num_fmt: &str) -> Result<AwkString, String> {
        match self.value {
            AwkValueVariant::Number(num) => {
                if !num.is_finite() {
                    Ok(special_float_text(num).into())
                } else if is_integer(num) {
                    // All of an integer's digits, also beyond what an `i64` holds: `print
                    // 2^64` printed 9223372036854775807 (`REVIEW_REPORT.md` TXT-02).
                    Ok(if num.abs() < 9_223_372_036_854_775_808.0 {
                        (num as i64).to_string()
                    } else {
                        format!("{num:.0}")
                    }
                    .into())
                } else {
                    // A `%s` in the format converts the number with `%.6g`, the default:
                    // converted with the format itself it recursed until the stack
                    // overflowed (`CONVFMT = "%s"`).
                    sprintf(num_fmt, &mut [num.into()], "%.6g")
                }
            }
            AwkValueVariant::String(s) => Ok(s),
            AwkValueVariant::Regex(ere) => Ok(ere.text().into()),
            AwkValueVariant::UninitializedScalar | AwkValueVariant::Uninitialized => {
                Ok(AwkString::default())
            }
            AwkValueVariant::Array(_) => Err(ARRAY_IN_SCALAR_CONTEXT.into()),
        }
    }

    pub(crate) fn ensure_value_is_scalar(&mut self) -> Result<(), String> {
        match &self.value {
            AwkValueVariant::Uninitialized => self.value = AwkValueVariant::UninitializedScalar,
            AwkValueVariant::Array(_) => return Err(ARRAY_IN_SCALAR_CONTEXT.into()),
            _ => {
                //already a scalar
            }
        }
        Ok(())
    }

    /// The name gawk's `typeof` gives the value's type.
    pub(crate) fn type_name(&self) -> &'static str {
        match &self.value {
            AwkValueVariant::Number(_) => "number",
            AwkValueVariant::String(text) if text.is_numeric => "strnum",
            AwkValueVariant::String(_) => "string",
            AwkValueVariant::Array(_) => "array",
            AwkValueVariant::Regex(_) => "regexp",
            AwkValueVariant::Uninitialized => "untyped",
            AwkValueVariant::UninitializedScalar => "unassigned",
        }
    }

    /// Whether the value is an array or may become one, not yet used.
    pub(crate) fn can_be_array(&self) -> bool {
        matches!(
            self.value,
            AwkValueVariant::Array(_) | AwkValueVariant::Uninitialized
        )
    }

    pub(crate) fn as_array(&mut self) -> Result<&mut Array, String> {
        // A value not used yet becomes an array by being used as one.
        if matches!(self.value, AwkValueVariant::Uninitialized) {
            self.value = AwkValueVariant::Array(Array::default());
        }
        match &mut self.value {
            AwkValueVariant::Array(array) => Ok(array),
            _ => Err(SCALAR_IN_ARRAY_CONTEXT.to_string()),
        }
    }

    pub(crate) fn assign<V: Into<Self>>(
        &mut self,
        rhs: V,
        global_env: &mut super::GlobalEnv,
    ) -> Result<super::FieldsState, String> {
        let rhs = rhs.into();
        self.value = rhs.value;
        match self.ref_type {
            AwkRefType::SpecialGlobalVar(special_var) => {
                global_env.set(special_var, self)?;
                if special_var == SpecialVar::Nf {
                    return Ok(super::FieldsState::NfChanged);
                }
            }
            AwkRefType::Field(index) => {
                return if index == 0 {
                    Ok(super::FieldsState::RecordChanged)
                } else {
                    Ok(super::FieldsState::FieldChanged {
                        changed_field: index as usize,
                    })
                };
            }
            AwkRefType::None => {}
        }
        Ok(super::FieldsState::Ok)
    }

    pub(crate) fn into_ref(self, ref_type: AwkRefType) -> Self {
        Self { ref_type, ..self }
    }

    /// The value as a regex: a regex literal's, or the text of a scalar, a number's as
    /// CONVFMT (`num_fmt`) gives it, as in gawk; a number was an error.
    pub(crate) fn into_ere(self, num_fmt: &str) -> Result<Rc<Regex>, String> {
        match self.value {
            AwkValueVariant::Regex(ere) => Ok(ere),
            AwkValueVariant::String(s) => cached_dynamic_ere(s),
            AwkValueVariant::Number(_) => cached_dynamic_ere(self.scalar_to_string(num_fmt)?),
            AwkValueVariant::UninitializedScalar | AwkValueVariant::Uninitialized => {
                Ok(Rc::new(Regex::new("")?))
            }
            _ => Err("expected extended regular expression".to_string()),
        }
    }

    pub(crate) fn uninitialized() -> Self {
        Self {
            value: AwkValueVariant::Uninitialized,
            ref_type: AwkRefType::None,
        }
    }

    pub(crate) fn uninitialized_scalar() -> Self {
        Self {
            value: AwkValueVariant::UninitializedScalar,
            ref_type: AwkRefType::None,
        }
    }

    /// The ERE `ere` as a value of its own, not its match against $0: `@/re/`, or the
    /// operand of `~` or of a builtin taking an ERE (posixutils 294e99a7).
    pub(crate) fn ere_operand(ere: Rc<Regex>) -> Self {
        Self {
            value: AwkValueVariant::Regex(ere),
            ref_type: AwkRefType::None,
        }
    }

    pub(crate) fn field_ref<V: Into<AwkValue>>(value: V, field_index: u32) -> Self {
        let value = value.into();
        value.into_ref(AwkRefType::Field(field_index))
    }
}

impl Default for AwkValue {
    fn default() -> Self {
        Self::uninitialized()
    }
}

impl From<f64> for AwkValue {
    fn from(value: f64) -> Self {
        Self {
            value: AwkValueVariant::Number(value),
            ref_type: AwkRefType::None,
        }
    }
}

impl From<AwkString> for AwkValue {
    fn from(value: AwkString) -> Self {
        Self {
            value: AwkValueVariant::String(value),
            ref_type: AwkRefType::None,
        }
    }
}

impl From<String> for AwkValue {
    fn from(value: String) -> Self {
        AwkString::from(value).into()
    }
}

impl From<&str> for AwkValue {
    fn from(value: &str) -> Self {
        AwkString::from(value).into()
    }
}

impl From<Array> for AwkValue {
    fn from(value: Array) -> Self {
        Self {
            value: AwkValueVariant::Array(value),
            ref_type: AwkRefType::None,
        }
    }
}

/// The most dynamic regular expressions a program keeps compiled at once.
const DYNAMIC_ERE_CACHE_SIZE: usize = 64;

thread_local! {
    /// Dynamic regular expressions (a string used as one, `$0 ~ pattern`), by their text.
    static DYNAMIC_ERES: std::cell::RefCell<std::collections::HashMap<String, Rc<Regex>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// The compiled form of `pattern`, compiled once rather than for every record it is
/// matched against: `$0 ~ pattern` over half a million lines spent most of its time
/// compiling (`REVIEW_REPORT.md` TXT-16). The cache is emptied when it is full, so a
/// program that builds a new pattern for every record does not grow it without bound.
fn cached_dynamic_ere(pattern: AwkString) -> Result<Rc<Regex>, String> {
    let key = pattern.as_str().to_owned();
    if let Some(ere) = DYNAMIC_ERES.with_borrow(|cache| cache.get(&key).cloned()) {
        return Ok(ere);
    }
    let ere = Rc::new(Regex::dynamic(pattern.as_str())?);
    DYNAMIC_ERES.with_borrow_mut(|cache| {
        if cache.len() >= DYNAMIC_ERE_CACHE_SIZE {
            cache.clear();
        }
        cache.insert(key, ere.clone());
    });
    Ok(ere)
}
