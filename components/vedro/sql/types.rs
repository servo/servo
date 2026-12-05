/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use crate::{Error, Result};

/// A borrowed value: a statement parameter, or a column value of a result row.
/// Text is borrowed, so passing it in either direction doesn't need a copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ValueRef<'a> {
    Null,
    Integer(i64),
    Text(&'a str),
}

/// An owned value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Text(String),
}

impl Value {
    pub fn as_ref(&self) -> ValueRef<'_> {
        match self {
            Value::Null => ValueRef::Null,
            Value::Integer(value) => ValueRef::Integer(*value),
            Value::Text(value) => ValueRef::Text(value),
        }
    }
}

impl From<ValueRef<'_>> for Value {
    fn from(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(value) => Value::Integer(value),
            ValueRef::Text(value) => Value::Text(value.to_owned()),
        }
    }
}

/// A type that can be a statement parameter.
pub trait ToSql {
    fn to_sql(&self) -> Result<ValueRef<'_>>;
}

/// A type that a column value can be converted to. Converting borrows the
/// value, so only types that own text, such as [`String`], copy it.
pub trait FromSql: Sized {
    fn from_sql(value: ValueRef<'_>) -> Result<Self>;
}

/// A column index for [`crate::Row::get`].
pub trait RowIndex {
    fn index(&self) -> usize;
}

impl RowIndex for usize {
    fn index(&self) -> usize {
        *self
    }
}

/// The parameters of a statement: `[]`, an array, or a tuple.
pub trait Params {
    /// Calls `f` with the parameters, without copying text.
    fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R>;
}

// Only one array type of length zero has `Params`, so `[]` works without type
// annotations.
impl Params for [&dyn ToSql; 0] {
    fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R> {
        f(&[])
    }
}

impl Params for () {
    fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R> {
        f(&[])
    }
}

impl Params for &[&dyn ToSql] {
    fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R> {
        let params = self
            .iter()
            .map(|value| value.to_sql())
            .collect::<Result<Vec<_>>>()?;
        f(&params)
    }
}

macro_rules! impl_params_for_arrays {
    ($($length:literal)*) => {$(
        impl<T: ToSql> Params for [T; $length] {
            fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R> {
                let mut params = [ValueRef::Null; $length];
                for (param, value) in params.iter_mut().zip(self) {
                    *param = value.to_sql()?;
                }
                f(&params)
            }
        }
    )*};
}

impl_params_for_arrays!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);

macro_rules! impl_params_for_tuples {
    ($(($($name:ident $index:tt),+))*) => {$(
        impl<$($name: ToSql),+> Params for ($($name,)+) {
            fn bind<R>(&self, f: impl FnOnce(&[ValueRef<'_>]) -> Result<R>) -> Result<R> {
                f(&[$(self.$index.to_sql()?),+])
            }
        }
    )*};
}

impl_params_for_tuples! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
}

impl<T: ToSql + ?Sized> ToSql for &T {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        (**self).to_sql()
    }
}

impl<T: ToSql> ToSql for Option<T> {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        match self {
            Some(value) => value.to_sql(),
            None => Ok(ValueRef::Null),
        }
    }
}

impl ToSql for ValueRef<'_> {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(*self)
    }
}

impl ToSql for Value {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(self.as_ref())
    }
}

impl ToSql for str {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(ValueRef::Text(self))
    }
}

impl ToSql for String {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(ValueRef::Text(self))
    }
}

impl ToSql for bool {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(ValueRef::Integer(*self as i64))
    }
}

macro_rules! impl_sql_for_integers {
    ($($integer:ty)*) => {$(
        impl ToSql for $integer {
            fn to_sql(&self) -> Result<ValueRef<'_>> {
                i64::try_from(*self).map(ValueRef::Integer).map_err(Error::new)
            }
        }

        impl FromSql for $integer {
            fn from_sql(value: ValueRef<'_>) -> Result<Self> {
                Self::try_from(i64::from_sql(value)?).map_err(Error::new)
            }
        }
    )*};
}

impl_sql_for_integers!(i8 i16 i32 u8 u16 u32 u64 usize);

impl ToSql for i64 {
    fn to_sql(&self) -> Result<ValueRef<'_>> {
        Ok(ValueRef::Integer(*self))
    }
}

impl FromSql for i64 {
    fn from_sql(value: ValueRef<'_>) -> Result<Self> {
        match value {
            ValueRef::Integer(value) => Ok(value),
            other => Err(Error::new(format!("Expected an integer, got {other:?}"))),
        }
    }
}

impl FromSql for bool {
    fn from_sql(value: ValueRef<'_>) -> Result<Self> {
        Ok(i64::from_sql(value)? != 0)
    }
}

impl FromSql for String {
    fn from_sql(value: ValueRef<'_>) -> Result<Self> {
        match value {
            ValueRef::Text(value) => Ok(value.to_owned()),
            other => Err(Error::new(format!("Expected text, got {other:?}"))),
        }
    }
}

impl<T: FromSql> FromSql for Option<T> {
    fn from_sql(value: ValueRef<'_>) -> Result<Self> {
        match value {
            ValueRef::Null => Ok(None),
            value => T::from_sql(value).map(Some),
        }
    }
}

impl FromSql for Value {
    fn from_sql(value: ValueRef<'_>) -> Result<Self> {
        Ok(value.into())
    }
}
